//! The instance's own LinkKeys application keys: application `vcsstar`,
//! one instance id per deployment, three ML-DSA-65 signing keys enrolled at
//! the instance account's home domain with the account API key the RP
//! client already holds. They sign act-as scope sets. Merge commits use the
//! SSH signature format, which has no ML-DSA, so an Ed25519 commit key signs
//! those; it is not a LinkKeys key. Seeds are sealed in Postgres with the
//! credential key.
//!
//! An instance from before the post-quantum release has three Ed25519
//! application keys. `ensure_enrolled` adds the ML-DSA keys with a quorum of
//! those keys, then revokes them as application keys. Their rows stay,
//! because they signed the merge commits in history.

use diesel::prelude::*;
use liblinkkeys::application_keys as ak;
use liblinkkeys::crypto::{SigningAlgorithm, CURRENT_SIGNING_ALGORITHM};
use liblinkkeys::generated::types as lk;
use liblinkkeys::generated::{self as g};

use time::{Duration, OffsetDateTime};
use vcsstar_db::schema::instance_keys;
use vcsstar_db::DbConn;
use vcsstar_vcs::Signer;

use crate::mirror::cred;
use crate::{App, Code, Error};

pub const APPLICATION_ID: &str = "vcsstar";
const KEY_LIFETIME_SECONDS: i64 = 365 * 86_400;
const ROLES: [&str; 3] = ["signing-a", "signing-b", "signing-c"];
/// The role of a key that only signs commits.
const COMMIT_ROLE: &str = "commit";
/// Advisory lock class of enrollment and migration ("inst").
const KEYS_LOCK: i64 = 0x696e_7374;

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = instance_keys)]
pub struct KeyRow {
    pub key_id: String,
    pub instance_id: String,
    pub role: String,
    pub public_key: Vec<u8>,
    pub private_sealed: Vec<u8>,
    pub attested_at: Option<OffsetDateTime>,
    pub attestation_expires_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    pub revoked_at: Option<OffsetDateTime>,
    pub algorithm: String,
    pub application_revoked_at: Option<OffsetDateTime>,
}

impl KeyRow {
    pub fn algorithm(&self) -> Result<SigningAlgorithm, Error> {
        match self.algorithm.as_str() {
            "ml_dsa_65" => Ok(SigningAlgorithm::MlDsa65),
            "ed25519" => Ok(SigningAlgorithm::Ed25519),
            other => Err(Error::internal(format!("instance key algorithm {other}"))),
        }
    }

    /// Was this key enrolled at the home domain (now or in the past)?
    pub fn was_application_key(&self) -> bool {
        self.role != COMMIT_ROLE
    }

    /// Does the home domain hold this key as a live application key?
    pub fn is_application_key(&self) -> bool {
        self.was_application_key() && self.application_revoked_at.is_none()
    }

    fn is_post_quantum(&self) -> bool {
        self.algorithm == "ml_dsa_65"
    }
}

/// A usable signing key: seed in memory for the duration of one operation.
pub struct Unsealed {
    pub key_id: String,
    pub algorithm: SigningAlgorithm,
    pub public: Vec<u8>,
    pub seed: Vec<u8>,
}

/// An OpenSSH private key file for git, removed on drop.
pub struct SshSigner {
    pub signer: Signer,
    _file: tempfile::NamedTempFile,
}

/// `user_id@domain` of the instance account, from configuration.
pub fn account(app: &App) -> Result<(String, String), Error> {
    let id = &app.config.instance_identity;
    let (user, domain) = id.rsplit_once('@').ok_or_else(|| {
        Error::new(
            Code::PreconditionFailed,
            "VCSSTAR__INSTANCE_IDENTITY must be user_id@domain",
        )
    })?;
    Ok((user.to_string(), domain.to_string()))
}

pub fn instance_id(app: &App) -> String {
    app.config
        .public_url
        .split("://")
        .nth(1)
        .unwrap_or(&app.config.public_url)
        .trim_end_matches('/')
        .replace([':', '/'], "-")
}

pub fn load(conn: &mut PgConnection) -> Result<Vec<KeyRow>, Error> {
    Ok(instance_keys::table
        .filter(instance_keys::revoked_at.is_null())
        .order(instance_keys::created_at.asc())
        .select(KeyRow::as_select())
        .load(conn)?)
}

pub fn unseal(app: &App, row: &KeyRow) -> Result<Unsealed, Error> {
    let seed_hex = cred::open(app, &row.private_sealed)?;
    let seed = hex::decode(seed_hex.trim())
        .map_err(|_| Error::internal("instance key seed is not hex"))?;
    Ok(Unsealed {
        key_id: row.key_id.clone(),
        algorithm: row.algorithm()?,
        public: row.public_key.clone(),
        seed,
    })
}

/// Home-domain TCP caller for the instance account: the RP connection.
fn home(app: &App) -> Result<crate::linkkeys::Rp<'_>, Error> {
    app.rp()
}

fn now_window() -> (OffsetDateTime, OffsetDateTime) {
    let now = liblinkkeys::timestamp::now_whole_seconds();
    (now - Duration::seconds(30), now + Duration::seconds(120))
}

/// Ask the home domain for a plaintext challenge for one signing key.
fn challenge(
    app: &App,
    instance: &str,
    purpose: lk::ApplicationKeyChallengePurpose,
    algorithm: SigningAlgorithm,
    public: &[u8],
) -> Result<(String, Vec<u8>), Error> {
    let (user_id, _) = account(app)?;
    let ch = g::decode_start_application_key_challenge_response(
        &home(app)?.caller.call_service(
            "ApplicationKeys",
            "start-key-challenge",
            g::encode_start_application_key_challenge_request(
                &lk::StartApplicationKeyChallengeRequest {
                    subject_user_id: user_id,
                    application_id: APPLICATION_ID.into(),
                    instance_id: instance.to_string(),
                    purpose,
                    key_usage: ak::KEY_USAGE_SIGN,
                    algorithm: algorithm.key_algorithm(),
                    public_key: public.to_vec(),
                },
            )
            .map_err(Error::internal)?,
            false,
        )?,
    )
    .map_err(|e| Error::new(Code::Unavailable, format!("start-key-challenge: {e}")))?;
    let nonce = ch
        .challenge
        .ok_or_else(|| Error::new(Code::Unavailable, "no plaintext challenge"))?;
    Ok((ch.challenge_id, nonce))
}

fn as_signer(key: &Unsealed) -> ak::ApplicationSigner<'_> {
    ak::ApplicationSigner {
        key_id: &key.key_id,
        algorithm: key.algorithm,
        private_key_bytes: &key.seed,
    }
}

/// Make an ML-DSA-65 key and the signed request that adds it. `quorum` is
/// empty for the first enrollment.
fn new_application_key(
    app: &App,
    instance: &str,
    role: &str,
    quorum: &[Unsealed],
) -> Result<(Unsealed, lk::SignedApplicationKeyAddition), Error> {
    let (user_id, domain) = account(app)?;
    let algorithm = CURRENT_SIGNING_ALGORITHM;
    let (public, seed) = liblinkkeys::crypto::generate_keypair(algorithm);
    let key = Unsealed {
        key_id: format!(
            "{role}-{}",
            &uuid::Uuid::now_v7().simple().to_string()[..12]
        ),
        algorithm,
        public,
        seed,
    };
    let (challenge_id, nonce) = challenge(app, instance, ak::PURPOSE_ADD, algorithm, &key.public)?;
    let (requested_at, expires_at) = now_window();
    let addition = lk::ApplicationKeyAddition {
        subject_user_id: user_id,
        subject_domain: domain,
        application_id: APPLICATION_ID.into(),
        instance_id: instance.to_string(),
        key_id: key.key_id.clone(),
        key_usage: ak::KEY_USAGE_SIGN,
        algorithm: algorithm.key_algorithm(),
        public_key: key.public.clone(),
        fingerprint: liblinkkeys::crypto::fingerprint(&key.public),
        requested_key_lifetime_seconds: KEY_LIFETIME_SECONDS,
        challenge_id,
        challenge: nonce,
        requested_at,
        expires_at,
    };
    let quorum: Vec<_> = quorum.iter().map(as_signer).collect();
    let signed = ak::sign_addition(&addition, &quorum, Some(&as_signer(&key)))
        .map_err(|e| Error::internal(e.to_string()))?;
    Ok((key, signed))
}

fn store(
    app: &App,
    conn: &mut PgConnection,
    instance: &str,
    role: &str,
    key: &Unsealed,
    attestation: Option<&lk::ApplicationKeyAttestation>,
) -> Result<(), Error> {
    let sealed = cred::seal(app, hex::encode(&key.seed).as_bytes())?;
    diesel::insert_into(instance_keys::table)
        .values((
            instance_keys::key_id.eq(&key.key_id),
            instance_keys::instance_id.eq(instance),
            instance_keys::role.eq(role),
            instance_keys::algorithm.eq(key.algorithm.key_algorithm().as_str()),
            instance_keys::public_key.eq(&key.public),
            instance_keys::private_sealed.eq(&sealed),
            instance_keys::attested_at.eq(attestation.map(|a| a.attested_at)),
            instance_keys::attestation_expires_at.eq(attestation.map(|a| a.attestation_expires_at)),
        ))
        .execute(conn)?;
    Ok(())
}

/// Bring the instance to three ML-DSA application keys and one commit key.
/// Needs the credential key (to seal seeds) and the RP connection (the
/// account API key). Safe to call at every start and to repeat after a
/// failure: each finished step is stored. Returns the number of changes.
pub fn ensure_enrolled(app: &App, conn: &mut DbConn) -> Result<usize, Error> {
    if app.config.credential_key.is_none() {
        return Err(Error::new(
            Code::PreconditionFailed,
            "instance keys need SECRET_VCSSTAR__CREDENTIAL_KEY",
        ));
    }
    #[derive(QueryableByName)]
    struct Locked {
        #[diesel(sql_type = diesel::sql_types::Bool)]
        locked: bool,
    }
    let got: Locked = diesel::sql_query("SELECT pg_try_advisory_lock($1) AS locked")
        .bind::<diesel::sql_types::BigInt, _>(KEYS_LOCK)
        .get_result(conn)?;
    if !got.locked {
        return Ok(0);
    }
    let result = enroll_or_migrate(app, conn);
    diesel::sql_query("SELECT pg_advisory_unlock($1)")
        .bind::<diesel::sql_types::BigInt, _>(KEYS_LOCK)
        .execute(conn)?;
    result
}

fn enroll_or_migrate(app: &App, conn: &mut DbConn) -> Result<usize, Error> {
    let instance = instance_id(app);
    let rows: Vec<KeyRow> = load(conn)?
        .into_iter()
        .filter(|r| r.instance_id == instance)
        .collect();
    let mut changed = 0;
    if !rows.iter().any(|r| !r.is_post_quantum()) {
        let (public, seed) = liblinkkeys::crypto::generate_keypair(SigningAlgorithm::Ed25519);
        let key = Unsealed {
            key_id: format!(
                "{COMMIT_ROLE}-{}",
                &uuid::Uuid::now_v7().simple().to_string()[..12]
            ),
            algorithm: SigningAlgorithm::Ed25519,
            public,
            seed,
        };
        store(app, conn, &instance, COMMIT_ROLE, &key, None)?;
        changed += 1;
    }

    let mut current: Vec<Unsealed> = Vec::new();
    let mut missing = ROLES.to_vec();
    let mut classical: Vec<(&KeyRow, Unsealed)> = Vec::new();
    for row in rows.iter().filter(|r| r.is_application_key()) {
        let key = unseal(app, row)?;
        if row.is_post_quantum() {
            missing.retain(|role| *role != row.role);
            current.push(key);
        } else {
            classical.push((row, key));
        }
    }
    if !missing.is_empty() {
        // Two live keys authorize an addition. Classical signatures count
        // only until the LinkKeys sunset.
        let quorum: Vec<Unsealed> = if current.len() >= ak::ADDITION_QUORUM {
            std::mem::take(&mut current)
        } else if classical.len() >= ak::ADDITION_QUORUM
            && liblinkkeys::crypto::classical_accepted_at(&OffsetDateTime::now_utc())
        {
            classical
                .iter()
                .map(|(row, _)| unseal(app, row))
                .collect::<Result<_, _>>()?
        } else {
            Vec::new()
        };
        if quorum.is_empty() {
            changed += enroll(app, conn, &instance)?;
        } else {
            for role in missing {
                add(app, conn, &instance, role, &quorum[..ak::ADDITION_QUORUM])?;
                changed += 1;
            }
        }
        current = load(conn)?
            .iter()
            .filter(|r| r.instance_id == instance && r.is_application_key() && r.is_post_quantum())
            .map(|r| unseal(app, r))
            .collect::<Result<_, _>>()?;
    }
    for (row, _) in &classical {
        revoke(app, conn, row, &current)?;
        changed += 1;
    }
    Ok(changed)
}

/// First enrollment, or a new one when no quorum is left: the account API
/// key authorizes three keys at once.
fn enroll(app: &App, conn: &mut DbConn, instance: &str) -> Result<usize, Error> {
    let mut keys = Vec::new();
    let mut signed = Vec::new();
    for role in ROLES {
        let (key, request) = new_application_key(app, instance, role, &[])?;
        keys.push((role, key));
        signed.push(request);
    }
    let resp = g::decode_enroll_application_instance_response(
        &home(app)?.caller.call_service(
            "Account",
            "enroll-application-instance",
            g::encode_enroll_application_instance_request(&lk::EnrollApplicationInstanceRequest {
                application_id: APPLICATION_ID.into(),
                instance_id: instance.to_string(),
                keys: signed,
            })
            .map_err(Error::internal)?,
            true,
        )?,
    )
    .map_err(|e| {
        Error::new(
            Code::Unavailable,
            format!("enroll-application-instance: {e}"),
        )
    })?;
    conn.transaction::<_, Error, _>(|conn| {
        for (role, key) in &keys {
            let att = resp
                .attestations
                .iter()
                .filter_map(|a| g::decode_application_key_attestation(&a.attestation).ok())
                .find(|a| a.key_id == key.key_id);
            store(app, conn, instance, role, key, att.as_ref())?;
        }
        Ok(())
    })?;
    tracing::info!(%instance, "instance application keys enrolled");
    Ok(keys.len())
}

/// Add one key to the enrolled instance with a quorum of its live keys.
fn add(
    app: &App,
    conn: &mut DbConn,
    instance: &str,
    role: &str,
    quorum: &[Unsealed],
) -> Result<(), Error> {
    let (key, request) = new_application_key(app, instance, role, quorum)?;
    let resp = g::decode_add_application_key_response(
        &home(app)?.caller.call_service(
            "ApplicationKeys",
            "add-key",
            g::encode_add_application_key_request(&lk::AddApplicationKeyRequest { request })
                .map_err(Error::internal)?,
            false,
        )?,
    )
    .map_err(|e| Error::new(Code::Unavailable, format!("add-key: {e}")))?;
    let att = g::decode_application_key_attestation(&resp.attestation.attestation).ok();
    store(app, conn, instance, role, &key, att.as_ref())?;
    tracing::info!(%instance, key_id = %key.key_id, "instance application key added");
    Ok(())
}

/// Revoke a classical key as an application key. The row stays: the key
/// signs commits and verifies the commits it signed.
fn revoke(app: &App, conn: &mut DbConn, row: &KeyRow, quorum: &[Unsealed]) -> Result<(), Error> {
    let (user_id, domain) = account(app)?;
    let signers: Vec<_> = quorum
        .iter()
        .take(ak::REVOCATION_QUORUM)
        .map(as_signer)
        .collect();
    // The home domain checks that the signers were valid at this instant. It
    // may have stored them in the current second, so a time cut to the second
    // can be before that. A few seconds ahead is inside its clock skew.
    let revoked_at = liblinkkeys::timestamp::now_whole_seconds() + Duration::seconds(5);
    let revocation = ak::sign_revocation(
        &ak::InstanceRef {
            subject_user_id: &user_id,
            subject_domain: &domain,
            application_id: APPLICATION_ID,
            instance_id: &row.instance_id,
        },
        &row.key_id,
        &liblinkkeys::crypto::fingerprint(&row.public_key),
        &revoked_at,
        &signers,
    )
    .map_err(|e| Error::internal(e.to_string()))?;
    let resp = g::decode_revoke_application_key_response(
        &home(app)?.caller.call_service(
            "ApplicationKeys",
            "revoke-key",
            g::encode_revoke_application_key_request(&lk::RevokeApplicationKeyRequest {
                revocation,
            })
            .map_err(Error::internal)?,
            false,
        )?,
    )
    .map_err(|e| Error::new(Code::Unavailable, format!("revoke-key: {e}")))?;
    diesel::update(instance_keys::table.find(&row.key_id))
        .set(instance_keys::application_revoked_at.eq(resp.revoked_at))
        .execute(conn)?;
    tracing::info!(key_id = %row.key_id, "classical application key revoked");
    Ok(())
}

/// Renew attestations below half-life. Call every few hours.
pub fn renew(app: &App, conn: &mut DbConn) -> Result<usize, Error> {
    let rows: Vec<KeyRow> = load(conn)?
        .into_iter()
        .filter(KeyRow::is_application_key)
        .collect();
    if rows.is_empty() {
        return Ok(0);
    }
    let (user_id, domain) = account(app)?;
    let rp = home(app)?;
    let now = OffsetDateTime::now_utc();
    let mut renewed = 0;
    for row in &rows {
        let due = match (row.attested_at, row.attestation_expires_at) {
            (Some(a), Some(x)) => ak::needs_new_attestation(&a, &x, now).unwrap_or(true),
            _ => true,
        };
        if !due {
            continue;
        }
        let key = unseal(app, row)?;
        let (challenge_id, nonce) = challenge(
            app,
            &row.instance_id,
            ak::PURPOSE_RENEW,
            key.algorithm,
            &key.public,
        )?;
        let (requested_at, expires_at) = now_window();
        let renewal = lk::ApplicationKeyRenewal {
            subject_user_id: user_id.clone(),
            subject_domain: domain.clone(),
            application_id: APPLICATION_ID.into(),
            instance_id: row.instance_id.clone(),
            key_id: row.key_id.clone(),
            challenge_id,
            challenge: nonce,
            requested_at,
            expires_at,
        };
        let signed = ak::sign_renewal(&renewal, &[], Some(&as_signer(&key)))
            .map_err(|e| Error::internal(e.to_string()))?;
        let resp = g::decode_renew_application_key_attestation_response(
            &rp.caller.call_service(
                "ApplicationKeys",
                "renew-attestation",
                g::encode_renew_application_key_attestation_request(
                    &lk::RenewApplicationKeyAttestationRequest { request: signed },
                )
                .map_err(Error::internal)?,
                false,
            )?,
        )
        .map_err(|e| Error::new(Code::Unavailable, format!("renew-attestation: {e}")))?;
        if let Ok(a) = g::decode_application_key_attestation(&resp.attestation.attestation) {
            diesel::update(instance_keys::table.find(&row.key_id))
                .set((
                    instance_keys::attested_at.eq(a.attested_at),
                    instance_keys::attestation_expires_at.eq(a.attestation_expires_at),
                ))
                .execute(conn)?;
        }
        renewed += 1;
    }
    Ok(renewed)
}

/// The signer for server-made commits: the oldest Ed25519 key as an OpenSSH
/// private key file. `None` when the instance has no keys yet, so merges
/// stay unsigned rather than failing.
pub fn signer(app: &App, conn: &mut DbConn) -> Result<Option<SshSigner>, Error> {
    let current_instance = instance_id(app);
    let rows = load(conn)?;
    let Some(row) = rows
        .iter()
        .find(|r| r.instance_id == current_instance && !r.is_post_quantum())
    else {
        return Ok(None);
    };
    let key = unseal(app, row)?;
    let seed: [u8; 32] = key
        .seed
        .as_slice()
        .try_into()
        .map_err(|_| Error::internal("instance key seed length"))?;
    let kp = ssh_key::private::Ed25519Keypair::from_seed(&seed);
    let mut private = ssh_key::PrivateKey::from(kp);
    private.set_comment(format!("vcsstar {} {}", row.instance_id, row.key_id));
    let file = tempfile::Builder::new()
        .prefix("vcsstar-sign-")
        .tempfile()
        .map_err(Error::internal)?;
    private
        .write_openssh_file(file.path(), ssh_key::LineEnding::LF)
        .map_err(|e| Error::internal(format!("write signing key: {e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(0o600));
    }
    Ok(Some(SshSigner {
        signer: Signer {
            private_key_path: file.path().to_path_buf(),
        },
        _file: file,
    }))
}

/// The instance's public commit keys in OpenSSH form (for allowed-signers
/// files and the UI).
pub fn public_openssh(conn: &mut PgConnection) -> Result<Vec<String>, Error> {
    let mut out = Vec::new();
    for row in load(conn)?.iter().filter(|r| !r.is_post_quantum()) {
        let bytes: [u8; 32] = match row.public_key.as_slice().try_into() {
            Ok(b) => b,
            Err(_) => continue,
        };
        let pk = ssh_key::public::Ed25519PublicKey(bytes);
        let key = ssh_key::PublicKey::from(pk);
        if let Ok(s) = key.to_openssh() {
            out.push(s);
        }
    }
    Ok(out)
}

/// Application signers for act-as scope sets: every live application key.
pub fn application_signers(app: &App, conn: &mut PgConnection) -> Result<Vec<Unsealed>, Error> {
    let mut out = Vec::new();
    for row in load(conn)?.iter().filter(|r| r.is_application_key()) {
        out.push(unseal(app, row)?);
    }
    Ok(out)
}
