//! Browser login against a fake RP, through the real database. Runs only
//! when DATABASE_URL points at a migrated dev database.

use std::sync::{Arc, Mutex};

use liblinkkeys::claims::{sign_claim, ClaimSigner, ClaimSpec};
use liblinkkeys::crypto::{fingerprint, generate_keypair, SigningAlgorithm};
use liblinkkeys::generated::types as lk;
use liblinkkeys::generated::{
    decode_rp_decrypt_request, decode_rp_resolve_domain_keys_request, decode_rp_sign_request,
    decode_rp_user_info_request, decode_rp_verify_request, encode_rp_decrypt_response,
    encode_rp_resolve_domain_keys_response, encode_rp_sign_response, encode_rp_verify_response,
    encode_user_info,
};
use vcsstar_core::linkkeys::RpCaller;
use vcsstar_core::principal::ReqCtx;
use vcsstar_core::services::login;
use vcsstar_core::{App, Config, Error};
use vcsstar_transport::Peer;

const HOME: &str = "todandlorna.com";
const USER: &str = "0193a000-0000-7000-8000-000000000042";

/// The fake home domain's one signing key. Claims are signed with it and
/// `resolve-domain-keys` serves its public half, so the real verification
/// path in `login::complete` runs.
struct HomeKey {
    public: Vec<u8>,
    private: Vec<u8>,
}

impl HomeKey {
    fn new() -> Self {
        let (public, private) = generate_keypair(SigningAlgorithm::MlDsa65);
        Self { public, private }
    }

    fn domain_key(&self) -> lk::DomainPublicKey {
        let now = time::OffsetDateTime::now_utc();
        lk::DomainPublicKey {
            key_id: "k1".into(),
            public_key: self.public.clone(),
            fingerprint: fingerprint(&self.public),
            algorithm: lk::KeyAlgorithm::MlDsa65,
            key_usage: lk::KeyUsage::Sign,
            created_at: now - time::Duration::days(1),
            expires_at: now + time::Duration::days(1),
            revoked_at: None,
            signed_by_key_id: None,
            key_signature: None,
        }
    }

    fn claim(&self, claim_type: &str, value: &str) -> lk::Claim {
        let attested = liblinkkeys::timestamp::now_whole_seconds();
        sign_claim(
            &ClaimSpec {
                claim_id: &format!("c-{claim_type}"),
                claim_type,
                claim_value: value.as_bytes(),
                user_id: USER,
                subject_domain: HOME,
                expires_at: None,
                attested_at: attested,
            },
            &[ClaimSigner {
                domain: HOME,
                key_id: "k1",
                algorithm: SigningAlgorithm::MlDsa65,
                private_key_bytes: &self.private,
            }],
        )
        .expect("sign claim")
    }
}

struct FakeRp {
    nonce: Mutex<Option<String>>,
    verified: bool,
    home: HomeKey,
}

impl RpCaller for FakeRp {
    fn call(&self, op: &str, payload: Vec<u8>) -> Result<Vec<u8>, Error> {
        match op {
            "sign-request" => {
                let req = decode_rp_sign_request(&payload).unwrap();
                assert!(req
                    .requested_claims
                    .as_ref()
                    .unwrap()
                    .required
                    .iter()
                    .any(|c| c.claim_type == "handle"));
                *self.nonce.lock().unwrap() = Some(req.nonce.clone());
                Ok(encode_rp_sign_response(&lk::RpSignResponse {
                    signed_request: format!("signed:{}", req.nonce),
                })
                .unwrap())
            }
            "decrypt-token" => {
                let req = decode_rp_decrypt_request(&payload).unwrap();
                Ok(encode_rp_decrypt_response(&lk::RpDecryptResponse {
                    signed_assertion: format!("assertion-for:{}", req.encrypted_token),
                })
                .unwrap())
            }
            "verify-assertion" => {
                let req = decode_rp_verify_request(&payload).unwrap();
                let now = time::OffsetDateTime::now_utc();
                let assertion = lk::IdentityAssertion {
                    user_id: USER.into(),
                    domain: req.expected_domain.clone(),
                    audience: "catalystsquad.com".into(),
                    application: lk::ApplicationRef {
                        subject_user_id: "rp-account".into(),
                        subject_domain: "catalystsquad.com".into(),
                        application_id: "vcsstar".into(),
                    },
                    nonce: self.nonce.lock().unwrap().clone().unwrap_or_default(),
                    issued_at: now,
                    expires_at: now + time::Duration::minutes(4),
                    authorized_claims: vec!["handle".into()],
                    display_name: Some("Alice".into()),
                };
                Ok(encode_rp_verify_response(&lk::RpVerifyResponse {
                    assertion,
                    verified: self.verified,
                })
                .unwrap())
            }
            "userinfo-fetch" => {
                let req = decode_rp_user_info_request(&payload).unwrap();
                assert_eq!(req.domain, HOME);
                Ok(encode_user_info(&lk::UserInfo {
                    user_id: USER.into(),
                    domain: HOME.into(),
                    display_name: "Alice".into(),
                    claims: vec![
                        self.home.claim("handle", "alice"),
                        self.home.claim("email", "alice@example.com"),
                    ],
                })
                .unwrap())
            }
            "resolve-domain-keys" => {
                let req = decode_rp_resolve_domain_keys_request(&payload).unwrap();
                assert_eq!(req.domain, HOME);
                let now = time::OffsetDateTime::now_utc();
                Ok(
                    encode_rp_resolve_domain_keys_response(&lk::RpResolveDomainKeysResponse {
                        domain: HOME.into(),
                        keys: vec![self.home.domain_key()],
                        revocations: vec![],
                        fetched_at: now,
                        revocations_checked_at: now,
                        cache_status: lk::RpCacheStatus::Fresh,
                    })
                    .unwrap(),
                )
            }
            other => panic!("unexpected rp op {other}"),
        }
    }
}

fn app(verified: bool) -> Option<App> {
    app_with(verified, |_| {})
}

fn app_with(verified: bool, tune: impl FnOnce(&mut Config)) -> Option<App> {
    let url = std::env::var("DATABASE_URL").ok()?;
    std::env::set_var("VCSSTAR__DATABASE_URL", &url);
    std::env::set_var("VCSSTAR__LINKKEYS_RP_DOMAIN", "catalystsquad.com");
    std::env::set_var("VCSSTAR__PUBLIC_URL", "http://test.local");
    let mut config = Config::from_env().ok()?;
    tune(&mut config);
    let db = vcsstar_db::pool(&url, 2).ok()?;
    vcsstar_db::run_migrations(&mut *db.get().ok()?).ok()?;
    Some(App::with_rp(
        config,
        db,
        Arc::new(FakeRp {
            nonce: Mutex::new(None),
            verified,
            home: HomeKey::new(),
        }),
    ))
}

fn ctx() -> ReqCtx {
    ReqCtx {
        request_id: "t".into(),
        principal: None,
        peer: Peer::default(),
    }
}

fn wire_ctx() -> vcsstar_types::Ctx {
    vcsstar_types::Ctx {
        request_id: "t".into(),
        deadline_ms: None,
        contract_version: None,
        contract_digest: None,
    }
}

#[test]
fn browser_login_round_trip() {
    let Some(app) = app(true) else {
        eprintln!("DATABASE_URL unset; skipping");
        return;
    };
    let begun = login::begin(
        &app,
        &ctx(),
        vcsstar_types::BeginLoginRequest {
            ctx: wire_ctx(),
            identity_input: "alice@todandlorna.com".into(),
            return_to: Some("/team/repo?view=files&ref=main#readme".into()),
            device_user_code: None,
            link_local: None,
        },
    )
    .expect("begin");
    assert!(
        begun.redirect_url.starts_with("https://"),
        "{}",
        begun.redirect_url
    );
    assert!(begun
        .redirect_url
        .contains("/auth/authorize?signed_request=signed%3A"));
    assert!(begun.redirect_url.ends_with("&username=alice"));
    let post = begun.post.as_ref().expect("form post");
    assert!(post.action.starts_with("https://") && post.action.ends_with("/auth/authorize"));
    assert!(post.signed_request.starts_with("signed:"));
    assert_eq!(post.username.as_deref(), Some("alice"));

    let retry = login::retry_context(&app, &begun.attempt_token)
        .unwrap()
        .unwrap();
    assert_eq!(
        retry.return_to.as_deref(),
        Some("/team/repo?view=files&ref=main#readme")
    );
    assert!(!retry.link_local);

    let session = login::complete(
        &app,
        &ctx(),
        vcsstar_types::CompleteLoginRequest {
            ctx: wire_ctx(),
            attempt_token: begun.attempt_token.clone(),
            encrypted_token: "enc".into(),
        },
    )
    .expect("complete");
    assert_eq!(session.identity.handle.as_deref(), Some("alice"));
    assert_eq!(session.identity.domain, "todandlorna.com");
    assert_eq!(
        session.return_to.as_deref(),
        Some("/team/repo?view=files&ref=main#readme")
    );
    assert!(session.session_token.starts_with("vss_"));

    // The attempt is single use.
    let again = login::complete(
        &app,
        &ctx(),
        vcsstar_types::CompleteLoginRequest {
            ctx: wire_ctx(),
            attempt_token: begun.attempt_token,
            encrypted_token: "enc".into(),
        },
    );
    assert!(again.is_err());

    // The session resolves to the identity with full scopes.
    let peer = Peer {
        credential: Some(session.session_token),
        ..Peer::default()
    };
    let p = vcsstar_core::principal::resolve(&app, &peer)
        .expect("resolve")
        .expect("principal");
    assert_eq!(p.identity.handle, "alice");
    assert_eq!(p.identity.email.as_deref(), Some("alice@example.com"));
    assert!(p.identity.email_verified);
    assert!(p.has_scope("repo:admin"));

    let approver = ReqCtx {
        principal: Some(p),
        ..ctx()
    };
    for scope in ["*", "repo:read"] {
        let device = login::begin_device(
            &app,
            &ctx(),
            vcsstar_types::BeginDeviceRequest {
                ctx: wire_ctx(),
                client_label: "test CLI".into(),
                scopes: vec![scope.into()],
            },
        )
        .unwrap();
        login::approve_device(
            &app,
            &approver,
            vcsstar_types::DeviceApproveRequest {
                ctx: wire_ctx(),
                user_code: device.user_code,
                approve: true,
            },
        )
        .unwrap();
        let token = login::poll_device(
            &app,
            &ctx(),
            vcsstar_types::DevicePollRequest {
                ctx: wire_ctx(),
                device_code: device.device_code,
            },
        )
        .unwrap()
        .token
        .unwrap();
        let cli = vcsstar_core::principal::resolve(
            &app,
            &Peer {
                credential: token.secret,
                ..Peer::default()
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(cli.scopes, [scope]);
        assert_eq!(cli.has_scope("hooks:manage"), scope == "*");
        assert_eq!(
            cli.identity.id,
            approver.principal.as_ref().unwrap().identity.id
        );
        assert_eq!(
            cli.instance_role,
            approver.principal.as_ref().unwrap().instance_role
        );
    }
}

#[test]
fn unverified_assertion_is_refused() {
    let Some(app) = app(false) else {
        return;
    };
    let begun = login::begin(
        &app,
        &ctx(),
        vcsstar_types::BeginLoginRequest {
            ctx: wire_ctx(),
            identity_input: "alice@todandlorna.com".into(),
            return_to: None,
            device_user_code: None,
            link_local: None,
        },
    )
    .unwrap();
    let err = login::complete(
        &app,
        &ctx(),
        vcsstar_types::CompleteLoginRequest {
            ctx: wire_ctx(),
            attempt_token: begun.attempt_token,
            encrypted_token: "enc".into(),
        },
    )
    .unwrap_err();
    assert_eq!(err.code, vcsstar_core::Code::Unauthenticated);
}

#[test]
fn login_begin_is_rate_limited_per_peer_and_identity() {
    let Some(app) = app_with(true, |c| c.rate_limits.login_per_minute = 2) else {
        return;
    };
    let begin = |identity: &str| {
        login::begin(
            &app,
            &ctx(),
            vcsstar_types::BeginLoginRequest {
                ctx: wire_ctx(),
                identity_input: identity.into(),
                return_to: None,
                device_user_code: None,
                link_local: None,
            },
        )
    };
    begin("alice@todandlorna.com").expect("first");
    begin("alice@todandlorna.com").expect("second");
    let err = begin("alice@todandlorna.com").expect_err("third is over the limit");
    assert_eq!(err.code, vcsstar_core::Code::ResourceExhausted);
    // The peer bucket is spent too, so another identity from the same peer waits.
    let err = begin("bob@todandlorna.com").expect_err("peer bucket");
    assert_eq!(err.code, vcsstar_core::Code::ResourceExhausted);
}
