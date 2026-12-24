//! `vcsstar keys`: developer SSH keys that LinkKeys application keys vouch for.
//!
//! The CLI makes three ML-DSA-65 application keys and enrolls this machine
//! as an application instance at the user's home domain
//! (`Account/enroll-application-instance`). OpenSSH has no ML-DSA, so the
//! auth and signing keys are Ed25519 files that the home domain never sees:
//! an application key signs a statement about each one, and the CLI sends it
//! to vcsstar (`Auth/register-key`). Renewal and revocation of application
//! keys talk to the home domain with the keys themselves.

use liblinkkeys::timestamp::Rfc3339 as _;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use liblinkkeys::application_keys as ak;
use liblinkkeys::crypto::CURRENT_SIGNING_ALGORITHM;
use liblinkkeys::generated::types as lk;
use liblinkkeys::generated::{self as g};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};
use time::{Duration, OffsetDateTime};
use vcsstar_transport::ssh_voucher;

pub const APPLICATION_ID: &str = "vcsstar-client";
const KEY_LIFETIME_SECONDS: i64 = 365 * 86_400;
/// Two keys authorize a revocation, so three let the user revoke one.
const APPLICATION_KEYS: usize = 3;
pub const SSH_ROLES: [&str; 2] = ["auth", "signing"];

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct KeyStore {
    #[serde(default)]
    pub enrollments: BTreeMap<String, Enrollment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Enrollment {
    /// `user_id@domain` of the developer.
    pub identity: String,
    pub subject_user_id: String,
    pub domain: String,
    pub application_id: String,
    pub instance_id: String,
    /// `host:port` of the home domain's TCP CSIL port.
    pub server: String,
    pub application_keys: Vec<ApplicationKey>,
    pub ssh_keys: Vec<SshKey>,
}

/// An ML-DSA-65 key that the home domain attests.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplicationKey {
    pub key_id: String,
    /// File with the 32-byte seed in hex.
    pub path: PathBuf,
    /// LinkKeys fingerprint (hex SHA-256 of the raw public key).
    pub fingerprint: String,
    #[serde(default)]
    pub attested_at: Option<String>,
    #[serde(default)]
    pub attestation_expires_at: Option<String>,
}

/// An Ed25519 key in an OpenSSH file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SshKey {
    /// "auth" | "signing"
    pub role: String,
    pub path: PathBuf,
    pub openssh_public: String,
    /// The application key that vouched for this key.
    #[serde(default)]
    pub vouched_by: Option<String>,
    /// vcsstar's id for the registered key.
    #[serde(default)]
    pub vcsstar_key_id: Option<String>,
    /// The end of the attestation that vcsstar holds.
    #[serde(default)]
    pub attested_until_ms: Option<i64>,
}

impl ApplicationKey {
    fn expires(&self) -> Option<OffsetDateTime> {
        parse_time(self.attestation_expires_at.as_deref()?)
    }

    fn seed(&self) -> Result<Vec<u8>> {
        let text = std::fs::read_to_string(&self.path)
            .with_context(|| format!("read {}", self.path.display()))?;
        hex::decode(text.trim()).with_context(|| format!("{} is not hex", self.path.display()))
    }
}

impl Enrollment {
    /// The application key with the longest attestation.
    fn voucher_key(&self) -> Result<&ApplicationKey> {
        self.application_keys
            .iter()
            .max_by_key(|k| k.expires())
            .ok_or_else(|| anyhow!("no application key in this enrollment"))
    }

    /// Must vcsstar get a new voucher for this SSH key? True when it has
    /// none, the key that vouched is gone, or a longer attestation exists.
    pub fn needs_registration(&self, ssh: &SshKey) -> bool {
        let vouched = ssh
            .vouched_by
            .as_ref()
            .is_some_and(|id| self.application_keys.iter().any(|k| &k.key_id == id));
        let longest = self
            .application_keys
            .iter()
            .filter_map(|k| k.expires())
            .max();
        ssh.vcsstar_key_id.is_none()
            || !vouched
            || longest.is_some_and(|x| ssh.attested_until_ms.unwrap_or(0) < unix_ms(x))
    }

    /// The `Auth/register-key` request for an SSH key, with its voucher.
    /// Returns the id of the application key that vouches.
    pub fn registration(&self, ssh: &SshKey) -> Result<(String, Json)> {
        let by = self.voucher_key()?;
        let statement = vcsstar_types::encode_ssh_key_statement(&vcsstar_types::SshKeyStatement {
            subject_user_id: self.subject_user_id.clone(),
            subject_domain: self.domain.clone(),
            application_id: self.application_id.clone(),
            instance_id: self.instance_id.clone(),
            lk_key_id: by.key_id.clone(),
            public_key: ssh_voucher::bare_public_key(&ssh.openssh_public),
            usage: ssh.role.clone(),
            issued_at: unix_ms(OffsetDateTime::now_utc()),
        })
        .map_err(|e| anyhow!("encode statement: {e}"))?;
        let signature = liblinkkeys::crypto::sign_with_algorithm(
            CURRENT_SIGNING_ALGORITHM,
            &ssh_voucher::signature_input(&statement),
            &by.seed()?,
        )
        .map_err(|e| anyhow!("sign statement: {e}"))?;
        let possession = ssh_key::PrivateKey::read_openssh_file(&ssh.path)
            .and_then(|key| {
                key.sign(
                    ssh_voucher::POSSESSION_NAMESPACE,
                    ssh_key::HashAlg::Sha512,
                    &statement,
                )
            })
            .and_then(|sig| sig.to_pem(ssh_key::LineEnding::LF))
            .with_context(|| format!("sign with {}", ssh.path.display()))?;
        let b64 = |b: &[u8]| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b);
        Ok((
            by.key_id.clone(),
            json!({
                "public_key": ssh.openssh_public,
                "usage": ssh.role,
                "application_id": self.application_id,
                "instance_id": self.instance_id,
                "lk_key_id": by.key_id,
                "voucher": {
                    "statement": b64(&statement),
                    "signature": b64(&signature),
                    "possession": possession,
                },
            }),
        ))
    }
}

fn parse_time(s: &str) -> Option<OffsetDateTime> {
    liblinkkeys::timestamp::parse_rfc3339(s).ok()
}

fn unix_ms(t: OffsetDateTime) -> i64 {
    (t.unix_timestamp_nanos() / 1_000_000) as i64
}

pub fn store_path() -> PathBuf {
    if let Ok(p) = std::env::var("VCSSTAR_KEYS") {
        return PathBuf::from(p);
    }
    crate::profiles::path().with_file_name("keys.json")
}

pub fn load() -> Result<KeyStore> {
    match std::fs::read(store_path()) {
        Ok(b) => serde_json::from_slice(&b).with_context(|| {
            format!(
                "parse {}; an older CLI wrote another format: move the file away and enroll again",
                store_path().display()
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(KeyStore::default()),
        Err(e) => Err(e.into()),
    }
}

pub fn save(store: &KeyStore) -> Result<()> {
    let p = store_path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = p.with_extension("json.tmp");
    {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(store)?)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, &p)?;
    Ok(())
}

/// Home-domain endpoint discovery: `_linkkeys_apis.<domain>` for the TCP
/// address and `_linkkeys.<domain>` for the domain key fingerprints.
pub struct HomeDomain {
    pub server: String,
    pub fingerprints: Vec<String>,
}

pub fn discover(domain: &str) -> Result<HomeDomain> {
    let apis = txt_records(&liblinkkeys::dns::linkkeys_apis_dns_name(domain))?;
    let mut server = None;
    for txt in &apis {
        if let Ok(rec) = liblinkkeys::dns::parse_linkkeys_apis_txt(txt) {
            if let Some(tcp) = rec.tcp {
                server = Some(if tcp.contains(':') {
                    tcp
                } else {
                    format!("{tcp}:4987")
                });
            }
        }
    }
    let server = server.unwrap_or_else(|| format!("linkkeys.{domain}:4987"));
    let anchors = txt_records(&liblinkkeys::dns::linkkeys_dns_name(domain))?;
    let mut fingerprints = Vec::new();
    for txt in &anchors {
        if let Ok(rec) = liblinkkeys::dns::parse_linkkeys_txt(txt) {
            fingerprints.extend(rec.fingerprints);
        }
    }
    if fingerprints.is_empty() {
        bail!(
            "no `_linkkeys.{domain}` TXT record with fingerprints; is {domain} a LinkKeys domain?"
        );
    }
    Ok(HomeDomain {
        server,
        fingerprints,
    })
}

fn txt_records(name: &str) -> Result<Vec<String>> {
    let name = format!("{}.", name.trim_end_matches('.'));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async move {
        let resolver = hickory_resolver::TokioResolver::builder_tokio()
            .map_err(|e| anyhow!("resolver: {e}"))?
            .build()
            .map_err(|e| anyhow!("resolver: {e}"))?;
        let lookup = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            resolver.lookup(name.clone(), hickory_resolver::proto::rr::RecordType::TXT),
        )
        .await
        .map_err(|_| anyhow!("DNS lookup of {name} timed out"))?
        .map_err(|e| anyhow!("DNS lookup of {name}: {e}"))?;
        let mut out = Vec::new();
        for record in lookup.answers() {
            if let hickory_resolver::proto::rr::RData::TXT(txt) = &record.data {
                out.push(
                    txt.txt_data
                        .iter()
                        .map(|b| String::from_utf8_lossy(b).into_owned())
                        .collect::<String>(),
                );
            }
        }
        Ok(out)
    })
}

pub struct Home<'a> {
    pub server: &'a str,
    pub fingerprints: &'a [String],
}

impl Home<'_> {
    pub fn call(
        &self,
        service: &str,
        op: &str,
        payload: Vec<u8>,
        api_key: Option<&str>,
    ) -> Result<Vec<u8>> {
        linkkeys_rpc_client::send_request(
            self.server,
            self.fingerprints,
            None,
            service,
            op,
            payload,
            api_key,
        )
        .map_err(|e| anyhow!("{service}/{op} at {}: {e}", self.server))
    }
}

/// Write a file that only the user can read. Refuses to replace a file.
fn write_secret(path: &Path, content: &str) -> Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(path)
        .with_context(|| format!("write {}", path.display()))?;
    f.write_all(content.as_bytes())?;
    f.sync_all()?;
    Ok(())
}

fn write_private(path: &Path, key: &ssh_key::PrivateKey) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
    }
    if path.exists() {
        bail!("{} exists; remove it or pass --key-dir", path.display());
    }
    key.write_openssh_file(path, ssh_key::LineEnding::LF)
        .with_context(|| format!("write {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    // Not `with_extension`: a profile name such as "host.example.com" has dots.
    let mut pub_path = path.as_os_str().to_owned();
    pub_path.push(".pub");
    std::fs::write(
        PathBuf::from(pub_path),
        format!(
            "{}\n",
            key.public_key()
                .to_openssh()
                .map_err(|e| anyhow!("encode public key: {e}"))?
        ),
    )?;
    Ok(())
}

fn now_window() -> (OffsetDateTime, OffsetDateTime) {
    let now = liblinkkeys::timestamp::now_whole_seconds();
    (now - Duration::seconds(30), now + Duration::seconds(120))
}

fn decode_attestation(
    signed: &lk::SignedApplicationKeyAttestation,
) -> Result<lk::ApplicationKeyAttestation> {
    g::decode_application_key_attestation(&signed.attestation)
        .map_err(|e| anyhow!("attestation decode: {e}"))
}

/// Make an Ed25519 SSH key file for one role.
pub fn new_ssh_key(profile: &str, identity: &str, role: &str, key_dir: &Path) -> Result<SshKey> {
    let mut key = ssh_key::PrivateKey::random(&mut rand::rngs::OsRng, ssh_key::Algorithm::Ed25519)
        .map_err(|e| anyhow!("keygen: {e}"))?;
    key.set_comment(format!("vcsstar {role} {identity}"));
    let path = key_dir.join(format!("vcsstar-{}-{role}", sanitize(profile)));
    write_private(&path, &key)?;
    Ok(SshKey {
        role: role.into(),
        path,
        openssh_public: key
            .public_key()
            .to_openssh()
            .map_err(|e| anyhow!("encode public key: {e}"))?,
        vouched_by: None,
        vcsstar_key_id: None,
        attested_until_ms: None,
    })
}

/// Enroll this machine at the home domain with three application keys. The
/// caller adds the SSH keys.
pub fn enroll(identity: &str, api_key: &str, instance_id: Option<&str>) -> Result<Enrollment> {
    let (user_id, domain) = identity
        .rsplit_once('@')
        .ok_or_else(|| anyhow!("identity must be user_id@domain"))?;
    let home = discover(domain)?;
    let h = Home {
        server: &home.server,
        fingerprints: &home.fingerprints,
    };
    let me = g::decode_get_my_info_response(&h.call(
        "Account",
        "get-my-info",
        g::encode_empty_request(&lk::EmptyRequest {})?,
        Some(api_key),
    )?)
    .map_err(|e| anyhow!("get-my-info: {e}"))?;
    if !me.user.id.eq_ignore_ascii_case(user_id) {
        bail!(
            "the LinkKeys API key belongs to {}@{domain}, not to the vcsstar login {identity}",
            me.user.id
        );
    }
    let instance_id = match instance_id {
        Some(i) => i.to_string(),
        None => {
            let host = hostname();
            format!("{host}-{}", &uuid::Uuid::now_v7().simple().to_string()[..8])
        }
    };
    let mut e = Enrollment {
        identity: identity.to_string(),
        subject_user_id: user_id.to_string(),
        domain: domain.to_string(),
        application_id: APPLICATION_ID.into(),
        instance_id,
        server: home.server.clone(),
        application_keys: Vec::new(),
        ssh_keys: Vec::new(),
    };
    let result = enroll_application_keys(&h, &mut e, api_key);
    if result.is_err() {
        // The home domain has no use for these keys now.
        for k in &e.application_keys {
            let _ = std::fs::remove_file(&k.path);
        }
    }
    result.map(|()| e)
}

fn enroll_application_keys(h: &Home<'_>, e: &mut Enrollment, api_key: &str) -> Result<()> {
    let dir = store_path().with_file_name("application-keys");
    let mut signed = Vec::new();
    for _ in 0..APPLICATION_KEYS {
        let (public, seed) = liblinkkeys::crypto::generate_keypair(CURRENT_SIGNING_ALGORITHM);
        // The last characters of a v7 UUID are random; the first are the time.
        let key_id = format!("key-{}", &uuid::Uuid::now_v7().simple().to_string()[20..]);
        let path = dir.join(format!("{key_id}.seed"));
        write_secret(&path, &hex::encode(&seed))?;
        e.application_keys.push(ApplicationKey {
            key_id: key_id.clone(),
            path,
            fingerprint: liblinkkeys::crypto::fingerprint(&public),
            attested_at: None,
            attestation_expires_at: None,
        });
        let (challenge_id, challenge) = start_challenge(h, e, ak::PURPOSE_ADD, &public)?;
        let (requested_at, expires_at) = now_window();
        let addition = lk::ApplicationKeyAddition {
            subject_user_id: e.subject_user_id.clone(),
            subject_domain: e.domain.clone(),
            application_id: e.application_id.clone(),
            instance_id: e.instance_id.clone(),
            key_id: key_id.clone(),
            key_usage: ak::KEY_USAGE_SIGN,
            algorithm: CURRENT_SIGNING_ALGORITHM.key_algorithm(),
            fingerprint: liblinkkeys::crypto::fingerprint(&public),
            public_key: public,
            requested_key_lifetime_seconds: KEY_LIFETIME_SECONDS,
            challenge_id,
            challenge,
            requested_at,
            expires_at,
        };
        signed.push(
            ak::sign_addition(&addition, &[], Some(&signer(&key_id, &seed)))
                .map_err(|e| anyhow!("sign addition: {e}"))?,
        );
    }
    let resp = g::decode_enroll_application_instance_response(&h.call(
        "Account",
        "enroll-application-instance",
        g::encode_enroll_application_instance_request(&lk::EnrollApplicationInstanceRequest {
            application_id: e.application_id.clone(),
            instance_id: e.instance_id.clone(),
            keys: signed,
        })?,
        Some(api_key),
    )?)
    .map_err(|e| anyhow!("enroll-application-instance: {e}"))?;
    for att in &resp.attestations {
        let a = decode_attestation(att)?;
        if let Some(k) = e.application_keys.iter_mut().find(|k| k.key_id == a.key_id) {
            k.attested_at = Some(a.attested_at.to_rfc3339());
            k.attestation_expires_at = Some(a.attestation_expires_at.to_rfc3339());
        }
    }
    Ok(())
}

fn signer<'a>(key_id: &'a str, seed: &'a [u8]) -> ak::ApplicationSigner<'a> {
    ak::ApplicationSigner {
        key_id,
        algorithm: CURRENT_SIGNING_ALGORITHM,
        private_key_bytes: seed,
    }
}

/// Ask the home domain for a challenge. Returns its id and the nonce.
fn start_challenge(
    h: &Home<'_>,
    e: &Enrollment,
    purpose: lk::ApplicationKeyChallengePurpose,
    public: &[u8],
) -> Result<(String, Vec<u8>)> {
    let ch = g::decode_start_application_key_challenge_response(&h.call(
        "ApplicationKeys",
        "start-key-challenge",
        g::encode_start_application_key_challenge_request(
            &lk::StartApplicationKeyChallengeRequest {
                subject_user_id: e.subject_user_id.clone(),
                application_id: e.application_id.clone(),
                instance_id: e.instance_id.clone(),
                purpose,
                key_usage: ak::KEY_USAGE_SIGN,
                algorithm: CURRENT_SIGNING_ALGORITHM.key_algorithm(),
                public_key: public.to_vec(),
            },
        )?,
        None,
    )?)
    .map_err(|err| anyhow!("start-key-challenge: {err}"))?;
    let nonce = ch
        .challenge
        .ok_or_else(|| anyhow!("home domain sent no plaintext challenge"))?;
    Ok((ch.challenge_id, nonce))
}

/// Renew every attestation below half-life (or all with `force`). Returns
/// the number of renewed keys.
pub fn renew(e: &mut Enrollment, force: bool) -> Result<usize> {
    let home = discover(&e.domain)?;
    e.server = home.server.clone();
    let h = Home {
        server: &home.server,
        fingerprints: &home.fingerprints,
    };
    let now = OffsetDateTime::now_utc();
    let mut renewed = 0;
    for i in 0..e.application_keys.len() {
        let k = &e.application_keys[i];
        let due = match (k.attested_at.as_deref().and_then(parse_time), k.expires()) {
            (Some(a), Some(x)) => ak::needs_new_attestation(&a, &x, now).unwrap_or(true),
            _ => true,
        };
        if !due && !force {
            continue;
        }
        let seed = k.seed()?;
        let public = liblinkkeys::crypto::signing_public_key(CURRENT_SIGNING_ALGORITHM, &seed)
            .map_err(|err| anyhow!("{}: {err}", k.path.display()))?;
        let (challenge_id, challenge) = start_challenge(&h, e, ak::PURPOSE_RENEW, &public)?;
        let (requested_at, expires_at) = now_window();
        let renewal = lk::ApplicationKeyRenewal {
            subject_user_id: e.subject_user_id.clone(),
            subject_domain: e.domain.clone(),
            application_id: e.application_id.clone(),
            instance_id: e.instance_id.clone(),
            key_id: k.key_id.clone(),
            challenge_id,
            challenge,
            requested_at,
            expires_at,
        };
        let signed = ak::sign_renewal(&renewal, &[], Some(&signer(&k.key_id, &seed)))
            .map_err(|err| anyhow!("sign renewal: {err}"))?;
        let resp = g::decode_renew_application_key_attestation_response(&h.call(
            "ApplicationKeys",
            "renew-attestation",
            g::encode_renew_application_key_attestation_request(
                &lk::RenewApplicationKeyAttestationRequest { request: signed },
            )?,
            None,
        )?)
        .map_err(|err| anyhow!("renew-attestation: {err}"))?;
        let a = decode_attestation(&resp.attestation)?;
        let k = &mut e.application_keys[i];
        k.attested_at = Some(a.attested_at.to_rfc3339());
        k.attestation_expires_at = Some(a.attestation_expires_at.to_rfc3339());
        renewed += 1;
    }
    Ok(renewed)
}

/// Revoke one application key at the home domain with two sibling signatures.
pub fn revoke(e: &Enrollment, target: &ApplicationKey) -> Result<String> {
    let home = discover(&e.domain)?;
    let h = Home {
        server: &home.server,
        fingerprints: &home.fingerprints,
    };
    let loaded: Vec<(&str, Vec<u8>)> = e
        .application_keys
        .iter()
        .filter(|k| k.key_id != target.key_id)
        .take(2)
        .map(|k| Ok((k.key_id.as_str(), k.seed()?)))
        .collect::<Result<_>>()?;
    if loaded.len() < 2 {
        bail!("revocation needs two other application keys of this instance");
    }
    let signers: Vec<_> = loaded.iter().map(|(id, seed)| signer(id, seed)).collect();
    let revoked_at = liblinkkeys::timestamp::now_whole_seconds();
    let rev = ak::sign_revocation(
        &ak::InstanceRef {
            subject_user_id: &e.subject_user_id,
            subject_domain: &e.domain,
            application_id: &e.application_id,
            instance_id: &e.instance_id,
        },
        &target.key_id,
        &target.fingerprint,
        &revoked_at,
        &signers,
    )
    .map_err(|err| anyhow!("sign revocation: {err}"))?;
    let resp = g::decode_revoke_application_key_response(&h.call(
        "ApplicationKeys",
        "revoke-key",
        g::encode_revoke_application_key_request(&lk::RevokeApplicationKeyRequest {
            revocation: rev,
        })?,
        None,
    )?)
    .map_err(|err| anyhow!("revoke-key: {err}"))?;
    Ok(resp.revoked_at.to_rfc3339())
}

pub fn status_json(e: &Enrollment) -> Json {
    let now = OffsetDateTime::now_utc();
    json!({
        "identity": e.identity,
        "application_id": e.application_id,
        "instance_id": e.instance_id,
        "home_server": e.server,
        "application_keys": e.application_keys.iter().map(|k| {
            let state = match k.expires() {
                Some(x) if x <= now => "attestation expired",
                Some(_) => "attested",
                None => "not attested",
            };
            json!({
                "key_id": k.key_id, "path": k.path, "fingerprint": k.fingerprint,
                "attested_at": k.attested_at, "attestation_expires_at": k.attestation_expires_at,
                "state": state,
            })
        }).collect::<Vec<_>>(),
        "ssh_keys": e.ssh_keys.iter().map(|k| json!({
            "role": k.role, "path": k.path, "public_key": k.openssh_public,
            "vouched_by": k.vouched_by, "vcsstar_key_id": k.vcsstar_key_id,
            "state": if e.needs_registration(k) { "run `vcsstar keys renew`" } else { "registered" },
        })).collect::<Vec<_>>(),
    })
}

/// Write the git signing configuration for the enrollment.
pub fn git_config(
    e: &Enrollment,
    global: bool,
    allowed_signers: Option<&Path>,
) -> Result<Vec<String>> {
    let signing = e
        .ssh_keys
        .iter()
        .find(|k| k.role == "signing")
        .ok_or_else(|| anyhow!("no signing key in this enrollment"))?;
    let mut settings = vec![
        ("gpg.format".to_string(), "ssh".to_string()),
        (
            "user.signingkey".to_string(),
            signing.path.display().to_string(),
        ),
        ("commit.gpgsign".to_string(), "true".to_string()),
        ("tag.gpgsign".to_string(), "true".to_string()),
    ];
    if let Some(p) = allowed_signers {
        settings.push((
            "gpg.ssh.allowedSignersFile".to_string(),
            p.display().to_string(),
        ));
    }
    let mut applied = Vec::new();
    for (k, v) in &settings {
        let mut c = std::process::Command::new("git");
        c.arg("config");
        if global {
            c.arg("--global");
        }
        c.arg(k).arg(v);
        let st = c.status().context("run git config")?;
        if !st.success() {
            bail!("git config {k} failed");
        }
        applied.push(format!("{k}={v}"));
    }
    Ok(applied)
}

fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "host".into())
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn application_key(dir: &Path, id: &str, expires: &str) -> (ApplicationKey, Vec<u8>) {
        let (public, seed) = liblinkkeys::crypto::generate_keypair(CURRENT_SIGNING_ALGORITHM);
        let path = dir.join(id);
        write_secret(&path, &hex::encode(seed)).unwrap();
        let key = ApplicationKey {
            key_id: id.into(),
            path,
            fingerprint: liblinkkeys::crypto::fingerprint(&public),
            attested_at: None,
            attestation_expires_at: Some(expires.into()),
        };
        (key, public)
    }

    #[test]
    fn registration_has_both_signatures_and_follows_the_application_keys() {
        let dir = std::env::temp_dir().join(format!("vcsstar-keys-{}", uuid::Uuid::now_v7()));
        let (short, _) = application_key(&dir, "key-short", "2027-01-01T00:00:00Z");
        let (long, public) = application_key(&dir, "key-long", "2027-01-02T00:00:00Z");
        let ssh = new_ssh_key("host.example.com", "u@example.com", "signing", &dir).unwrap();
        assert!(dir.join("vcsstar-host.example.com-signing.pub").exists());
        let mut e = Enrollment {
            identity: "u@example.com".into(),
            subject_user_id: "u".into(),
            domain: "example.com".into(),
            application_id: APPLICATION_ID.into(),
            instance_id: "i".into(),
            server: "example.com:4987".into(),
            application_keys: vec![short, long],
            ssh_keys: vec![ssh],
        };
        assert!(e.needs_registration(&e.ssh_keys[0]));

        let (by, request) = e.registration(&e.ssh_keys[0]).unwrap();
        assert_eq!(by, "key-long");
        let field = |name: &str| {
            base64::Engine::decode(
                &base64::engine::general_purpose::STANDARD,
                request["voucher"][name].as_str().unwrap(),
            )
            .unwrap()
        };
        let statement = field("statement");
        liblinkkeys::crypto::verify_with_algorithm(
            CURRENT_SIGNING_ALGORITHM,
            &ssh_voucher::signature_input(&statement),
            &field("signature"),
            &public,
        )
        .unwrap();
        let sig =
            ssh_key::SshSig::from_pem(request["voucher"]["possession"].as_str().unwrap()).unwrap();
        ssh_key::PublicKey::from_openssh(&e.ssh_keys[0].openssh_public)
            .unwrap()
            .verify(ssh_voucher::POSSESSION_NAMESPACE, &statement, &sig)
            .unwrap();

        let ssh = &mut e.ssh_keys[0];
        ssh.vouched_by = Some(by);
        ssh.vcsstar_key_id = Some("id".into());
        ssh.attested_until_ms = e.application_keys[1].expires().map(unix_ms);
        assert!(!e.needs_registration(&e.ssh_keys[0]));
        e.application_keys.remove(1);
        assert!(e.needs_registration(&e.ssh_keys[0]));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
