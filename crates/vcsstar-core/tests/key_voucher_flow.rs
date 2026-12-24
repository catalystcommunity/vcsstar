//! `Auth/register-key` with a voucher: an ML-DSA application key of the
//! caller vouches for an Ed25519 SSH key. The fake RP returns attestations
//! that the real LinkKeys verifiers check. Skips without DATABASE_URL.

use std::sync::Arc;

use diesel::prelude::*;
use liblinkkeys::application_keys::{self as ak, ApplicationKeyRef, InstanceRef};
use liblinkkeys::claims::ClaimSigner;
use liblinkkeys::crypto::{fingerprint, generate_keypair, sign_with_algorithm, SigningAlgorithm};
use liblinkkeys::generated::{self as g, types as lk};
use ssh_key::{HashAlg, LineEnding, PrivateKey};
use time::{Duration, OffsetDateTime};
use vcsstar_core::linkkeys::RpCaller;
use vcsstar_core::principal::{CredentialKind, Principal, ReqCtx};
use vcsstar_core::services::keys;
use vcsstar_core::{App, Code, Config, Error};
use vcsstar_db::models::{Identity, NewIdentity};
use vcsstar_db::schema::identities;
use vcsstar_transport::{ssh_voucher, Peer};
use vcsstar_types::{Ctx, KeyRef, RegisterKeyRequest, SshKeyStatement, SshKeyVoucher};

const DOMAIN: &str = "voucher.test.local";
const APPLICATION: &str = "vcsstar-client";
const INSTANCE: &str = "laptop-1";

struct Key {
    id: &'static str,
    algorithm: SigningAlgorithm,
    public: Vec<u8>,
    seed: Vec<u8>,
}

fn key(id: &'static str, algorithm: SigningAlgorithm) -> Key {
    let (public, seed) = generate_keypair(algorithm);
    Key {
        id,
        algorithm,
        public,
        seed,
    }
}

/// The RP: the domain key attests `keys` for whichever subject is asked.
struct FakeRp {
    domain: Key,
    keys: Vec<Arc<Key>>,
}

impl RpCaller for FakeRp {
    fn call(&self, op: &str, payload: Vec<u8>) -> Result<Vec<u8>, Error> {
        assert_eq!(op, "resolve-application-keys");
        let req = g::decode_rp_resolve_application_keys_request(&payload).unwrap();
        let now = liblinkkeys::timestamp::now_whole_seconds();
        let instance = InstanceRef {
            subject_user_id: &req.subject_user_id,
            subject_domain: DOMAIN,
            application_id: &req.application_id,
            instance_id: &req.instance_id,
        };
        let signer = ClaimSigner {
            domain: DOMAIN,
            key_id: self.domain.id,
            algorithm: self.domain.algorithm,
            private_key_bytes: &self.domain.seed,
        };
        let application_keys = self
            .keys
            .iter()
            .map(|k| {
                let key = ApplicationKeyRef {
                    key_id: k.id.into(),
                    key_usage: lk::KeyUsage::Sign,
                    algorithm: k.algorithm.key_algorithm(),
                    public_key: k.public.clone(),
                    fingerprint: fingerprint(&k.public),
                    created_at: now - Duration::days(1),
                    expires_at: now + Duration::days(300),
                    revoked_at: None,
                };
                let a = ak::build_attestation(&instance, &key, now - Duration::minutes(1), 86_400);
                ak::sign_attestation(&a, std::slice::from_ref(&signer)).unwrap()
            })
            .collect();
        Ok(
            g::encode_rp_resolve_application_keys_response(&lk::RpResolveApplicationKeysResponse {
                subject_user_id: req.subject_user_id.clone(),
                subject_domain: DOMAIN.into(),
                application_id: req.application_id.clone(),
                instance_id: req.instance_id.clone(),
                application_keys,
                application_key_revocations: vec![],
                home_domain_keys: vec![lk::DomainPublicKey {
                    key_id: self.domain.id.into(),
                    public_key: self.domain.public.clone(),
                    fingerprint: fingerprint(&self.domain.public),
                    algorithm: self.domain.algorithm.key_algorithm(),
                    key_usage: lk::KeyUsage::Sign,
                    created_at: now - Duration::days(30),
                    expires_at: now + Duration::days(300),
                    revoked_at: None,
                    signed_by_key_id: None,
                    key_signature: None,
                }],
                home_domain_key_revocations: vec![],
                fetched_at: now,
                revocations_checked_at: now,
                cache_status: lk::RpCacheStatus::Fresh,
            })
            .unwrap(),
        )
    }
}

fn ssh_key() -> PrivateKey {
    let seed: [u8; 32] = rand::random();
    PrivateKey::from(ssh_key::private::Ed25519Keypair::from_seed(&seed))
}

fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

fn statement(user: &str, by: &Key, ssh: &PrivateKey) -> SshKeyStatement {
    SshKeyStatement {
        subject_user_id: user.into(),
        subject_domain: DOMAIN.into(),
        application_id: APPLICATION.into(),
        instance_id: INSTANCE.into(),
        lk_key_id: by.id.into(),
        public_key: ssh_voucher::bare_public_key(&ssh.public_key().to_openssh().unwrap()),
        usage: "signing".into(),
        issued_at: now_ms(),
    }
}

/// A request for `ssh` with `st` signed by `by` and, for possession, `holder`.
fn request(
    st: &SshKeyStatement,
    by: &Key,
    ssh: &PrivateKey,
    holder: &PrivateKey,
    namespace: &str,
) -> RegisterKeyRequest {
    let statement = vcsstar_types::encode_ssh_key_statement(st).unwrap();
    RegisterKeyRequest {
        ctx: wire_ctx(),
        public_key: ssh.public_key().to_openssh().unwrap(),
        usage: "signing".into(),
        application_id: Some(APPLICATION.into()),
        instance_id: Some(INSTANCE.into()),
        lk_key_id: Some(by.id.into()),
        voucher: Some(SshKeyVoucher {
            signature: sign_with_algorithm(
                by.algorithm,
                &ssh_voucher::signature_input(&statement),
                &by.seed,
            )
            .unwrap(),
            possession: holder
                .sign(namespace, HashAlg::Sha512, &statement)
                .unwrap()
                .to_pem(LineEnding::LF)
                .unwrap(),
            statement,
        }),
    }
}

fn wire_ctx() -> Ctx {
    Ctx {
        request_id: "voucher-test".into(),
        deadline_ms: None,
        contract_version: None,
        contract_digest: None,
    }
}

#[test]
fn an_ml_dsa_key_vouches_for_an_ssh_key() {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL unset; skipping");
        return;
    };
    std::env::set_var("VCSSTAR__DATABASE_URL", &url);
    std::env::set_var("VCSSTAR__INSTANCE_DOMAIN", DOMAIN);
    std::env::set_var("VCSSTAR__LINKKEYS_RP_DOMAIN", DOMAIN);
    let config = Config::from_env().unwrap();
    let db = vcsstar_db::pool(&url, 2).unwrap();
    vcsstar_db::run_migrations(&mut db.get().unwrap()).unwrap();
    let voucher_key = Arc::new(key("key-1", SigningAlgorithm::MlDsa65));
    let classical = Arc::new(key("old-1", SigningAlgorithm::Ed25519));
    let app = App::with_rp(
        config,
        db,
        Arc::new(FakeRp {
            domain: key("dom-1", SigningAlgorithm::MlDsa65),
            keys: vec![voucher_key.clone(), classical.clone()],
        }),
    );
    let mut conn = app.conn().unwrap();
    let user = uuid::Uuid::now_v7();
    let identity: Identity = diesel::insert_into(identities::table)
        .values(&NewIdentity {
            id: vcsstar_db::new_id(),
            lk_user_id: user,
            lk_domain: DOMAIN,
            handle: "dev",
            display_name: None,
            email: None,
            email_verified: false,
        })
        .returning(Identity::as_returning())
        .get_result(&mut conn)
        .unwrap();
    let ctx = ReqCtx {
        request_id: "voucher-test".into(),
        principal: Some(Principal {
            identity,
            scopes: vec!["*".into()],
            kind: CredentialKind::Session,
            acting_via: None,
            credential_id: None,
            expires_at: None,
            instance_role: None,
        }),
        peer: Peer::default(),
    };
    let user = user.to_string();
    let ns = ssh_voucher::POSSESSION_NAMESPACE;
    let ssh = ssh_key();
    let good = statement(&user, &voucher_key, &ssh);
    let refused = |what: &str, req: RegisterKeyRequest, code: Code| {
        let e = keys::register(&app, &ctx, req).expect_err(what);
        assert_eq!(e.code, code, "{what}: {e:?}");
    };

    let other_key = key("key-1", SigningAlgorithm::MlDsa65);
    refused(
        "a voucher from a key that the home domain does not attest",
        request(&good, &other_key, &ssh, &ssh, ns),
        Code::PreconditionFailed,
    );
    refused(
        "an Ed25519 application key",
        request(
            &statement(&user, &classical, &ssh),
            &classical,
            &ssh,
            &ssh,
            ns,
        ),
        Code::PreconditionFailed,
    );
    refused(
        "an SSH key of another person",
        request(&good, &voucher_key, &ssh, &ssh_key(), ns),
        Code::PreconditionFailed,
    );
    refused(
        "a commit signature as the possession proof",
        request(&good, &voucher_key, &ssh, &ssh, "git"),
        Code::PreconditionFailed,
    );
    let mut st = good.clone();
    st.subject_user_id = uuid::Uuid::now_v7().to_string();
    refused(
        "another identity",
        request(&st, &voucher_key, &ssh, &ssh, ns),
        Code::PreconditionFailed,
    );
    let mut st = good.clone();
    st.usage = "auth".into();
    refused(
        "another use",
        request(&st, &voucher_key, &ssh, &ssh, ns),
        Code::PreconditionFailed,
    );
    for issued_at in [
        now_ms() - ssh_voucher::MAX_AGE_MS - 60_000,
        now_ms() + ssh_voucher::MAX_AGE_MS + 60_000,
        i64::MIN,
    ] {
        let mut st = good.clone();
        st.issued_at = issued_at;
        refused(
            "a statement that is not current",
            request(&st, &voucher_key, &ssh, &ssh, ns),
            Code::PreconditionFailed,
        );
    }
    let mut no_voucher = request(&good, &voucher_key, &ssh, &ssh, ns);
    no_voucher.voucher = None;
    refused("coordinates alone", no_voucher, Code::InvalidArgument);
    let mut no_coordinates = request(&good, &voucher_key, &ssh, &ssh, ns);
    no_coordinates.lk_key_id = None;
    refused("a voucher alone", no_coordinates, Code::InvalidArgument);

    let info = keys::register(&app, &ctx, request(&good, &voucher_key, &ssh, &ssh, ns))
        .expect("a good voucher");
    assert_eq!(info.status, "attested");
    assert!(info.attested_until.unwrap() > now_ms());
    // The renewal path sends the same key again.
    let again = keys::register(&app, &ctx, request(&good, &voucher_key, &ssh, &ssh, ns)).unwrap();
    assert_eq!(again.key_id, info.key_id);

    // A voucher does not bring back a revoked key.
    keys::revoke(
        &app,
        &ctx,
        KeyRef {
            ctx: wire_ctx(),
            key_id: info.key_id,
        },
    )
    .unwrap();
    refused(
        "a revoked key",
        request(&good, &voucher_key, &ssh, &ssh, ns),
        Code::PreconditionFailed,
    );

    // An upload without LinkKeys coordinates still works.
    let plain = keys::register(
        &app,
        &ctx,
        RegisterKeyRequest {
            ctx: wire_ctx(),
            public_key: ssh_key().public_key().to_openssh().unwrap(),
            usage: "auth".into(),
            application_id: None,
            instance_id: None,
            lk_key_id: None,
            voucher: None,
        },
    )
    .unwrap();
    assert_eq!(plain.status, "unattested");
}
