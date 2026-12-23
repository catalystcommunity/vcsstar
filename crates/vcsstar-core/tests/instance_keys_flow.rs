//! Instance application keys against a fake home domain that runs the real
//! LinkKeys verifiers: the move from Ed25519 to ML-DSA-65, and the channel
//! binding of the real RP caller. The database part runs only when
//! DATABASE_URL points at a migrated dev database.

use std::sync::{Arc, Mutex};

use diesel::prelude::*;
use liblinkkeys::application_keys::{self as ak, ApplicationKeyRef, InstanceRef};
use liblinkkeys::crypto::{classical_accepted_at, SigningAlgorithm};
use liblinkkeys::crypto::{fingerprint, generate_keypair, generate_signing_keypair};
use liblinkkeys::generated::{self as g, types as lk};
use linkkeys_rpc_client::{answer_bind, DomainIdentity};
use time::{Duration, OffsetDateTime};
use vcsstar_core::linkkeys::{RpCaller, TcpRpCaller};
use vcsstar_core::{instance_keys, App, Config, Error};
use vcsstar_db::schema::instance_keys as ik;

const DOMAIN: &str = "keys.test.local";
const USER: &str = "0193a000-0000-7000-8000-000000000077";

/// Holds the instance's keys as a home domain does. `fail_revoke` makes the
/// next revocation fail once.
struct Home {
    instance: String,
    keys: Mutex<Vec<ApplicationKeyRef>>,
    calls: Mutex<Vec<String>>,
    fail_revoke: Mutex<bool>,
}

impl Home {
    fn instance(&self) -> InstanceRef<'_> {
        InstanceRef {
            subject_user_id: USER,
            subject_domain: DOMAIN,
            application_id: "vcsstar",
            instance_id: &self.instance,
        }
    }

    fn accept(&self, a: &lk::ApplicationKeyAddition) -> lk::SignedApplicationKeyAttestation {
        let now = OffsetDateTime::now_utc();
        let key = ApplicationKeyRef {
            key_id: a.key_id.clone(),
            key_usage: a.key_usage,
            algorithm: a.algorithm,
            public_key: a.public_key.clone(),
            fingerprint: a.fingerprint.clone(),
            created_at: now,
            expires_at: now + Duration::days(365),
            revoked_at: None,
        };
        let att = ak::build_attestation(&self.instance(), &key, now, 86_400);
        self.keys.lock().unwrap().push(key);
        ak::sign_attestation(&att, &[]).unwrap()
    }
}

struct Caller(Arc<Home>);

impl RpCaller for Caller {
    fn call(&self, op: &str, _: Vec<u8>) -> Result<Vec<u8>, Error> {
        panic!("unexpected rp op {op}")
    }

    fn call_service(
        &self,
        _service: &str,
        op: &str,
        payload: Vec<u8>,
        _with_api_key: bool,
    ) -> Result<Vec<u8>, Error> {
        let home = &self.0;
        home.calls.lock().unwrap().push(op.to_string());
        let now = OffsetDateTime::now_utc();
        Ok(match op {
            "start-key-challenge" => g::encode_start_application_key_challenge_response(
                &lk::StartApplicationKeyChallengeResponse {
                    challenge_id: "c".into(),
                    challenge: Some(vec![7; 32]),
                    sealed_challenge: None,
                    expires_at: now + Duration::minutes(5),
                },
            )
            .unwrap(),
            "enroll-application-instance" => {
                let req = g::decode_enroll_application_instance_request(&payload).unwrap();
                let added = ak::verify_initial_enrollment(&req.keys, &home.instance(), now, 300)
                    .expect("enrollment verifies");
                g::encode_enroll_application_instance_response(
                    &lk::EnrollApplicationInstanceResponse {
                        subject_user_id: USER.into(),
                        subject_domain: DOMAIN.into(),
                        application_id: req.application_id,
                        instance_id: req.instance_id,
                        attestations: added.iter().map(|a| home.accept(a)).collect(),
                    },
                )
                .unwrap()
            }
            "add-key" => {
                let req = g::decode_add_application_key_request(&payload).unwrap();
                let keys = home.keys.lock().unwrap().clone();
                let added = ak::verify_addition(&req.request, &keys, &home.instance(), now, 300)
                    .expect("addition verifies");
                g::encode_add_application_key_response(&lk::AddApplicationKeyResponse {
                    attestation: home.accept(&added),
                })
                .unwrap()
            }
            "revoke-key" => {
                if std::mem::take(&mut *home.fail_revoke.lock().unwrap()) {
                    return Err(Error::internal("home domain went away"));
                }
                let rev = g::decode_revoke_application_key_request(&payload)
                    .unwrap()
                    .revocation;
                let mut keys = home.keys.lock().unwrap();
                ak::check_revocation_effective_time(&rev.revoked_at, now, 300).unwrap();
                ak::verify_revocation(&rev, &keys, &home.instance()).expect("revocation verifies");
                keys.iter_mut()
                    .find(|k| k.key_id == rev.target_key_id)
                    .unwrap()
                    .revoked_at = Some(rev.revoked_at);
                g::encode_revoke_application_key_response(&lk::RevokeApplicationKeyResponse {
                    revoked_at: rev.revoked_at,
                })
                .unwrap()
            }
            other => panic!("unexpected op {other}"),
        })
    }
}

fn app(host: &str) -> Option<(App, Arc<Home>)> {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL unset; skipping");
        return None;
    };
    std::env::set_var("VCSSTAR__DATABASE_URL", &url);
    let mut config = Config::from_env().unwrap();
    config.public_url = format!("http://{host}");
    config.instance_identity = format!("{USER}@{DOMAIN}");
    config.credential_key = Some([9; 32]);
    let db = vcsstar_db::pool(&url, 2).unwrap();
    vcsstar_db::run_migrations(&mut db.get().unwrap()).unwrap();
    let home = Arc::new(Home {
        instance: host.to_string(),
        keys: Mutex::default(),
        calls: Mutex::default(),
        fail_revoke: Mutex::new(false),
    });
    let app = App::with_rp(config, db, Arc::new(Caller(Arc::clone(&home))));
    diesel::delete(ik::table.filter(ik::instance_id.eq(host)))
        .execute(&mut app.conn().unwrap())
        .unwrap();
    Some((app, home))
}

fn rows(app: &App, host: &str) -> Vec<instance_keys::KeyRow> {
    instance_keys::load(&mut app.conn().unwrap())
        .unwrap()
        .into_iter()
        .filter(|r| r.instance_id == host)
        .collect()
}

/// The lock is one per database, so both cases run in one test.
#[test]
fn enrollment_and_the_move_to_ml_dsa() {
    let host = "new.instance.test";
    let Some((new, home)) = app(host) else { return };
    let mut conn = new.conn().unwrap();
    assert_eq!(
        instance_keys::ensure_enrolled(&new, &mut conn).unwrap(),
        4,
        "three application keys and the commit key"
    );
    assert_eq!(instance_keys::ensure_enrolled(&new, &mut conn).unwrap(), 0);
    let stored = rows(&new, host);
    assert_eq!(stored.iter().filter(|r| r.is_application_key()).count(), 3);
    assert!(stored
        .iter()
        .all(|r| r.is_application_key() == (r.algorithm == "ml_dsa_65")));
    assert_eq!(home.keys.lock().unwrap().len(), 3);
    assert!(instance_keys::signer(&new, &mut conn).unwrap().is_some());

    // An instance from before the post-quantum release.
    let host = "old.instance.test";
    let (old, home) = app(host).unwrap();
    let mut conn = old.conn().unwrap();
    let created = OffsetDateTime::now_utc() - Duration::days(30);
    for role in ["signing-a", "signing-b", "signing-c"] {
        let (public, seed) = generate_keypair(SigningAlgorithm::Ed25519);
        let key_id = format!("{role}-old-test");
        let sealed = vcsstar_core::mirror::cred::seal(&old, hex::encode(&seed).as_bytes()).unwrap();
        diesel::insert_into(ik::table)
            .values((
                ik::key_id.eq(&key_id),
                ik::instance_id.eq(host),
                ik::role.eq(role),
                ik::public_key.eq(&public),
                ik::private_sealed.eq(&sealed),
                ik::attested_at.eq(created),
                ik::attestation_expires_at.eq(created + Duration::days(1)),
                ik::created_at.eq(created),
            ))
            .execute(&mut conn)
            .unwrap();
        home.keys.lock().unwrap().push(ApplicationKeyRef {
            key_id,
            key_usage: lk::KeyUsage::Sign,
            algorithm: lk::KeyAlgorithm::Ed25519,
            fingerprint: fingerprint(&public),
            public_key: public,
            created_at: created,
            expires_at: created + Duration::days(365),
            revoked_at: None,
        });
    }
    *home.fail_revoke.lock().unwrap() = true;
    assert!(instance_keys::ensure_enrolled(&old, &mut conn).is_err());
    // The next run finishes the revocations and adds nothing more.
    assert_eq!(instance_keys::ensure_enrolled(&old, &mut conn).unwrap(), 3);
    assert_eq!(instance_keys::ensure_enrolled(&old, &mut conn).unwrap(), 0);

    let stored = rows(&old, host);
    assert_eq!(stored.len(), 6);
    assert!(stored
        .iter()
        .all(|r| r.is_application_key() == (r.algorithm == "ml_dsa_65")));
    let calls = home.calls.lock().unwrap();
    // After the LinkKeys sunset the old keys have no authority, so the
    // account API key enrolls the new keys.
    let (adds, enrolls) = if classical_accepted_at(&OffsetDateTime::now_utc()) {
        (3, 0)
    } else {
        (0, 1)
    };
    assert_eq!(calls.iter().filter(|c| *c == "add-key").count(), adds);
    assert_eq!(
        calls
            .iter()
            .filter(|c| *c == "enroll-application-instance")
            .count(),
        enrolls
    );
    let keys = home.keys.lock().unwrap();
    for k in keys.iter() {
        assert_eq!(
            k.revoked_at.is_some(),
            k.algorithm == lk::KeyAlgorithm::Ed25519
        );
    }
    // Commits are still signed with, and verified by, the Ed25519 keys.
    assert!(instance_keys::signer(&old, &mut conn).unwrap().is_some());
}

/// The caller sends its API key only to a server that proves a pinned key.
#[test]
fn rp_caller_requires_the_pinned_domain_key() {
    let (public_key, private_key) = generate_signing_keypair();
    let pinned = fingerprint(&public_key);
    let identity = DomainIdentity {
        domain: DOMAIN.into(),
        algorithm: SigningAlgorithm::MlDsa65,
        public_key,
        private_key: private_key.into(),
    };
    let call = |fingerprints: Vec<String>| {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let identity = identity.clone();
        // Returns the bytes that arrive after the bind.
        let server = std::thread::spawn(move || {
            use std::io::Read;
            let (sock, _) = listener.accept().unwrap();
            let conn = rustls::ServerConnection::new(
                linkkeys_rpc_client::tls::throwaway_server_config(DOMAIN).unwrap(),
            )
            .unwrap();
            let mut tls = rustls::StreamOwned::new(conn, sock);
            answer_bind(&mut tls, &identity).unwrap();
            let mut buf = vec![0; 4096];
            tls.read(&mut buf).unwrap_or(0)
        });
        let mut cfg = config().linkkeys;
        cfg.rp_addr = Some(addr.to_string());
        cfg.api_key = Some("secret-key".into());
        cfg.rp_fingerprints = fingerprints;
        let error = TcpRpCaller::from_config(&cfg)
            .unwrap()
            .call("sign-request", vec![])
            .unwrap_err();
        (error.message, server.join().unwrap())
    };
    // The fake server closes after the first request.
    let (_, received) = call(vec![pinned]);
    assert!(received > 0, "the request follows a good proof");
    let (message, received) = call(vec!["00".repeat(32)]);
    assert!(message.contains("server proof refused"), "{message}");
    assert_eq!(received, 0, "nothing follows a refused proof");
}

fn config() -> Config {
    if std::env::var("VCSSTAR__DATABASE_URL").is_err() {
        std::env::set_var("VCSSTAR__DATABASE_URL", "postgres://unused");
    }
    Config::from_env().unwrap()
}
