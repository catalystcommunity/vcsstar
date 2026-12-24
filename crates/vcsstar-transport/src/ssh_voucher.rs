//! The signature inputs of `SshKeyVoucher`, shared by the CLI that signs and
//! the server that verifies. `csil/vcsstar.csil` describes the format.

/// The SSH signature namespace of the possession proof. It differs from
/// "git", so a commit signature is never a possession proof.
pub const POSSESSION_NAMESPACE: &str = "ssh-key-statement@vcsstar";

/// How far `issued_at` may be from the server's clock.
pub const MAX_AGE_MS: i64 = 10 * 60 * 1000;

const STATEMENT_TAG: &[u8] = b"vcsstar-ssh-key-statement-v1\0";

/// The bytes that the application key signs.
pub fn signature_input(statement: &[u8]) -> Vec<u8> {
    [STATEMENT_TAG, statement].concat()
}

/// "<type> <base64>" of an OpenSSH public key line: no comment.
pub fn bare_public_key(line: &str) -> String {
    let mut parts = line.split_whitespace();
    match (parts.next(), parts.next()) {
        (Some(kind), Some(data)) => format!("{kind} {data}"),
        _ => line.trim().to_string(),
    }
}
