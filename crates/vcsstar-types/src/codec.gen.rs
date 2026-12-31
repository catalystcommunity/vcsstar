//! Generated self-contained canonical-CBOR codec from CSIL specification.
//!
//! CSIL is the CBOR Service Interface Language; this codec owns the payload
//! wire (a CBOR map keyed by the verbatim CSIL field name in canonical RFC
//! 8949 order) so the generated types need no serde derive. One
//! `encode_`/`decode_` pair is emitted per record type.
#![allow(dead_code, clippy::vec_init_then_push, clippy::let_unit_value)]

use super::types::*;

/// A decode failure: the CBOR was malformed or did not match the expected shape.
#[derive(Debug, Clone, PartialEq)]
pub struct CsilCborError(pub String);

impl std::fmt::Display for CsilCborError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CsilCborError {}

/// A minimal canonical-CBOR value tree: a closed set of variants the generated codec
/// builds and walks. A map is an ordered list of pairs, so the encoder controls the
/// wire order of a record's keys explicitly (laid down in canonical order).
#[derive(Debug, Clone, PartialEq)]
pub enum CsilCborValue {
    Uint(u64),
    Int(i64),
    Bool(bool),
    Float(f64),
    Null,
    Text(String),
    Bytes(Vec<u8>),
    Array(Vec<CsilCborValue>),
    Map(Vec<(CsilCborValue, CsilCborValue)>),
    Tag(u64, Box<CsilCborValue>),
}

fn cbor_int(x: i64) -> CsilCborValue {
    CsilCborValue::Int(x)
}
fn cbor_uint(x: u64) -> CsilCborValue {
    CsilCborValue::Uint(x)
}
fn cbor_float(x: f64) -> CsilCborValue {
    CsilCborValue::Float(x)
}
fn cbor_bool(x: bool) -> CsilCborValue {
    CsilCborValue::Bool(x)
}
fn cbor_text(x: &str) -> CsilCborValue {
    CsilCborValue::Text(x.to_string())
}
fn cbor_bytes(x: &[u8]) -> CsilCborValue {
    CsilCborValue::Bytes(x.to_vec())
}

/// Serialize a value tree to canonical CBOR bytes.
fn cbor_encode(v: &CsilCborValue) -> Vec<u8> {
    let mut out = Vec::new();
    cbor_enc(v, &mut out);
    out
}

fn cbor_head(major: u8, n: u64, out: &mut Vec<u8>) {
    let mt = major << 5;
    if n < 24 {
        out.push(mt | n as u8);
    } else if n < 0x100 {
        out.push(mt | 24);
        out.push(n as u8);
    } else if n < 0x10000 {
        out.push(mt | 25);
        out.extend_from_slice(&(n as u16).to_be_bytes());
    } else if n < 0x1_0000_0000 {
        out.push(mt | 26);
        out.extend_from_slice(&(n as u32).to_be_bytes());
    } else {
        out.push(mt | 27);
        out.extend_from_slice(&n.to_be_bytes());
    }
}

fn cbor_enc(v: &CsilCborValue, out: &mut Vec<u8>) {
    match v {
        CsilCborValue::Uint(x) => cbor_head(0, *x, out),
        // A non-negative `Int` rides major type 0 so it is byte-identical to a `Uint`
        // of the same magnitude; only a genuinely negative value uses major type 1.
        CsilCborValue::Int(x) => {
            if *x >= 0 {
                cbor_head(0, *x as u64, out);
            } else {
                cbor_head(1, (-(*x + 1)) as u64, out);
            }
        }
        CsilCborValue::Bool(x) => out.push(if *x { 0xf5 } else { 0xf4 }),
        CsilCborValue::Null => out.push(0xf6),
        CsilCborValue::Float(x) => {
            out.push(0xfb);
            out.extend_from_slice(&x.to_bits().to_be_bytes());
        }
        CsilCborValue::Text(s) => {
            let bytes = s.as_bytes();
            cbor_head(3, bytes.len() as u64, out);
            out.extend_from_slice(bytes);
        }
        CsilCborValue::Bytes(b) => {
            cbor_head(2, b.len() as u64, out);
            out.extend_from_slice(b);
        }
        CsilCborValue::Array(items) => {
            cbor_head(4, items.len() as u64, out);
            for item in items {
                cbor_enc(item, out);
            }
        }
        CsilCborValue::Map(entries) => {
            cbor_head(5, entries.len() as u64, out);
            for (k, val) in entries {
                cbor_enc(k, out);
                cbor_enc(val, out);
            }
        }
        CsilCborValue::Tag(num, inner) => {
            cbor_head(6, *num, out);
            cbor_enc(inner, out);
        }
    }
}

/// Parse a full CBOR item and reject trailing bytes, so a payload that is not
/// exactly one value is an error rather than a silently-truncated read.
fn cbor_decode(b: &[u8]) -> Result<CsilCborValue, CsilCborError> {
    let mut pos = 0usize;
    let v = cbor_dec(b, &mut pos, 0)?;
    if pos != b.len() {
        return Err(CsilCborError(format!(
            "csil cbor: {} trailing bytes",
            b.len() - pos
        )));
    }
    Ok(v)
}

fn cbor_read_arg(b: &[u8], pos: &mut usize, low: u8) -> Result<u64, CsilCborError> {
    if low < 24 {
        *pos += 1;
        return Ok(low as u64);
    }
    let width = match low {
        24 => 1usize,
        25 => 2,
        26 => 4,
        27 => 8,
        _ => {
            return Err(CsilCborError(format!(
                "csil cbor: reserved additional info {low}"
            )));
        }
    };
    let bytes = pos
        .checked_add(1)
        .and_then(|start| b.get(start..start.checked_add(width)?))
        .ok_or_else(|| CsilCborError("csil cbor: truncated argument".to_string()))?;
    let mut v = 0u64;
    for &byte in bytes {
        v = (v << 8) | byte as u64;
    }
    *pos += 1 + width;
    Ok(v)
}

/// Whether the item head at `at` uses the shortest argument for its value or
/// length (RFC 8949 section 4.2.1). A map key with a longer head has a second byte
/// form, and the canonical order check could then accept a map that no canonical
/// encoder writes. Floats and simple values (major type 7) are not checked here,
/// and a truncated head is left to the decoder to report.
fn cbor_head_is_shortest(b: &[u8], at: usize) -> bool {
    let Some(&ib) = b.get(at) else {
        return true;
    };
    let (major, low) = (ib >> 5, ib & 0x1f);
    let width = match low {
        24 => 1usize,
        25 => 2,
        26 => 4,
        27 => 8,
        _ => return true,
    };
    if major == 7 {
        return true;
    }
    let Some(bytes) = b.get(at + 1..at + 1 + width) else {
        return true;
    };
    let value = bytes.iter().fold(0u64, |v, &byte| (v << 8) | byte as u64);
    match width {
        1 => value >= 24,
        2 => value > 0xff,
        4 => value > 0xffff,
        _ => value > 0xffff_ffff,
    }
}

/// The most elements a decoded array or map reserves before it reads them. The
/// declared length is checked against the remaining input, but one input byte can
/// become a much larger value, so reserving the full declared length lets a small
/// frame reserve a large multiple of its size at every nesting level. Past this
/// bound, the vector grows only as elements are actually read.
const CSIL_CBOR_PREALLOC_LIMIT: usize = 1024;

/// The `len` bytes at `start`, or `None` when the input is shorter. `get` is
/// used instead of indexing so a bad length can never panic.
fn cbor_take(b: &[u8], start: usize, len: u64) -> Option<&[u8]> {
    let end = start.checked_add(usize::try_from(len).ok()?)?;
    b.get(start..end)
}

/// Widen an IEEE 754 half-precision value (RFC 8949 Appendix D) exactly to binary64.
fn cbor_half_to_f64(half: u16) -> f64 {
    let exp = (half >> 10) & 0x1f;
    let mant = f64::from(half & 0x3ff);
    let magnitude = match exp {
        0 => mant * 2f64.powi(-24),
        31 if mant == 0.0 => f64::INFINITY,
        31 => f64::NAN,
        _ => (mant + 1024.0) * 2f64.powi(i32::from(exp) - 25),
    };
    if half & 0x8000 != 0 {
        -magnitude
    } else {
        magnitude
    }
}

fn cbor_dec(b: &[u8], pos: &mut usize, depth: usize) -> Result<CsilCborValue, CsilCborError> {
    if depth > 64 {
        return Err(CsilCborError(
            "csil cbor: nesting limit exceeded".to_string(),
        ));
    }
    let Some(&ib) = b.get(*pos) else {
        return Err(CsilCborError(
            "csil cbor: unexpected end of input".to_string(),
        ));
    };
    let major = ib >> 5;
    let low = ib & 0x1f;
    if major == 7 {
        return match low {
            20 => {
                *pos += 1;
                Ok(CsilCborValue::Bool(false))
            }
            21 => {
                *pos += 1;
                Ok(CsilCborValue::Bool(true))
            }
            22 | 23 => {
                *pos += 1;
                Ok(CsilCborValue::Null)
            }
            25 => {
                let bits = cbor_read_arg(b, pos, low)?;
                Ok(CsilCborValue::Float(cbor_half_to_f64(bits as u16)))
            }
            26 => {
                let bits = cbor_read_arg(b, pos, low)?;
                Ok(CsilCborValue::Float(f32::from_bits(bits as u32) as f64))
            }
            27 => {
                let bits = cbor_read_arg(b, pos, low)?;
                Ok(CsilCborValue::Float(f64::from_bits(bits)))
            }
            _ => Err(CsilCborError(format!(
                "csil cbor: unsupported simple value {low}"
            ))),
        };
    }
    let arg = cbor_read_arg(b, pos, low)?;
    match major {
        0 => Ok(CsilCborValue::Uint(arg)),
        1 => {
            if arg > i64::MAX as u64 {
                return Err(CsilCborError(
                    "csil cbor: negative integer out of range".to_string(),
                ));
            }
            Ok(CsilCborValue::Int(-1 - arg as i64))
        }
        2 => {
            let slice = cbor_take(b, *pos, arg)
                .ok_or_else(|| CsilCborError("csil cbor: truncated byte string".to_string()))?;
            *pos += slice.len();
            Ok(CsilCborValue::Bytes(slice.to_vec()))
        }
        3 => {
            let slice = cbor_take(b, *pos, arg)
                .ok_or_else(|| CsilCborError("csil cbor: truncated text string".to_string()))?;
            let s = std::str::from_utf8(slice)
                .map_err(|e| CsilCborError(format!("csil cbor: invalid utf-8: {e}")))?
                .to_string();
            *pos += slice.len();
            Ok(CsilCborValue::Text(s))
        }
        4 => {
            if arg > b.len().saturating_sub(*pos) as u64 {
                return Err(CsilCborError(
                    "csil cbor: array length exceeds remaining input".to_string(),
                ));
            }
            let n = arg as usize;
            let mut items = Vec::with_capacity(n.min(CSIL_CBOR_PREALLOC_LIMIT));
            for _ in 0..n {
                items.push(cbor_dec(b, pos, depth + 1)?);
            }
            Ok(CsilCborValue::Array(items))
        }
        5 => {
            if arg > b.len().saturating_sub(*pos) as u64 {
                return Err(CsilCborError(
                    "csil cbor: map length exceeds remaining input".to_string(),
                ));
            }
            let n = arg as usize;
            let mut entries = Vec::with_capacity(n.min(CSIL_CBOR_PREALLOC_LIMIT));
            for _ in 0..n {
                if !cbor_head_is_shortest(b, *pos) {
                    return Err(CsilCborError(
                        "csil cbor: map key is not in shortest form".to_string(),
                    ));
                }
                let k = cbor_dec(b, pos, depth + 1)?;
                let val = cbor_dec(b, pos, depth + 1)?;
                entries.push((k, val));
            }
            Ok(CsilCborValue::Map(entries))
        }
        6 => {
            let inner = cbor_dec(b, pos, depth + 1)?;
            Ok(CsilCborValue::Tag(arg, Box::new(inner)))
        }
        _ => Err(CsilCborError(format!(
            "csil cbor: unexpected major type {major}"
        ))),
    }
}

/// Map a typed slice to a CBOR array via the per-element encoder.
fn cbor_enc_array<E>(
    xs: &[E],
    f: impl Fn(&E) -> Result<CsilCborValue, CsilCborError>,
) -> Result<CsilCborValue, CsilCborError> {
    xs.iter()
        .map(f)
        .collect::<Result<Vec<_>, _>>()
        .map(CsilCborValue::Array)
}

/// Map a typed map to a CBOR map with its entries in canonical order: the bytewise
/// order of each encoded key (RFC 8949 section 4.2.1). `HashMap` iteration order is
/// arbitrary, and a peer rejects a map whose keys are not in that order.
fn cbor_enc_map<K, V>(
    m: &std::collections::HashMap<K, V>,
    kf: impl Fn(&K) -> Result<CsilCborValue, CsilCborError>,
    vf: impl Fn(&V) -> Result<CsilCborValue, CsilCborError>,
) -> Result<CsilCborValue, CsilCborError> {
    let mut entries = m
        .iter()
        .map(|(k, v)| Ok((kf(k)?, vf(v)?)))
        .collect::<Result<Vec<_>, CsilCborError>>()?;
    entries.sort_by_cached_key(|(k, _)| cbor_encode(k));
    Ok(CsilCborValue::Map(entries))
}

fn cbor_dec_array<E>(
    v: &CsilCborValue,
    f: impl Fn(&CsilCborValue) -> Result<E, CsilCborError>,
) -> Result<Vec<E>, CsilCborError> {
    cbor_as_array(v)?.iter().map(f).collect()
}

/// Decode a dynamic map. Its keys must be in strictly ascending canonical order, so
/// each key is compared with the one before it only: one pass, no sort, and a key
/// that comes twice is refused too.
fn cbor_dec_map<K: std::cmp::Eq + std::hash::Hash, V>(
    v: &CsilCborValue,
    kf: impl Fn(&CsilCborValue) -> Result<K, CsilCborError>,
    vf: impl Fn(&CsilCborValue) -> Result<V, CsilCborError>,
) -> Result<std::collections::HashMap<K, V>, CsilCborError> {
    let entries = cbor_as_map(v)?;
    let mut out = std::collections::HashMap::with_capacity(entries.len());
    let mut previous: Option<Vec<u8>> = None;
    for (k, val) in entries {
        let key = cbor_encode(k);
        match previous.as_deref().map(|p| p.cmp(key.as_slice())) {
            Some(std::cmp::Ordering::Equal) => return Err(cbor_duplicate_key(k)),
            Some(std::cmp::Ordering::Greater) => {
                return Err(CsilCborError(
                    "csil cbor: map keys are not in canonical order".to_string(),
                ));
            }
            _ => {}
        }
        out.insert(kf(k)?, vf(val)?);
        previous = Some(key);
    }
    Ok(out)
}

fn cbor_duplicate_key(k: &CsilCborValue) -> CsilCborError {
    match k {
        CsilCborValue::Text(name) => CsilCborError(format!("csil cbor: duplicate key {name:?}")),
        other => CsilCborError(format!("csil cbor: duplicate key {other:?}")),
    }
}

/// Refuse a record map that names one key twice. Record fields may come in any
/// order, so a set of the encoded keys finds a repeat in one pass.
fn cbor_check_record(v: &CsilCborValue) -> Result<(), CsilCborError> {
    let entries = cbor_as_map(v)?;
    let mut seen = std::collections::HashSet::with_capacity(entries.len());
    for (k, _) in entries {
        if !seen.insert(cbor_encode(k)) {
            return Err(cbor_duplicate_key(k));
        }
    }
    Ok(())
}

fn cbor_map_get<'a>(v: &'a CsilCborValue, key: &str) -> Option<&'a CsilCborValue> {
    if let CsilCborValue::Map(entries) = v {
        for (k, val) in entries {
            if matches!(k, CsilCborValue::Text(name) if name == key) {
                return Some(val);
            }
        }
    }
    None
}

fn cbor_expect_value(v: &CsilCborValue, expected: &CsilCborValue) -> Result<(), CsilCborError> {
    if v == expected {
        Ok(())
    } else {
        Err(CsilCborError(format!(
            "csil cbor: expected literal {expected:?}, got {v:?}"
        )))
    }
}

fn cbor_require<'a>(v: &'a CsilCborValue, key: &str) -> Result<&'a CsilCborValue, CsilCborError> {
    cbor_map_get(v, key).ok_or_else(|| CsilCborError(format!("csil cbor: missing field {key:?}")))
}

fn cbor_as_i64(v: &CsilCborValue) -> Result<i64, CsilCborError> {
    match v {
        CsilCborValue::Uint(x) => i64::try_from(*x)
            .map_err(|_| CsilCborError("csil cbor: integer overflows i64".to_string())),
        CsilCborValue::Int(x) => Ok(*x),
        _ => Err(CsilCborError("csil cbor: expected integer".to_string())),
    }
}

fn cbor_as_u64(v: &CsilCborValue) -> Result<u64, CsilCborError> {
    match v {
        CsilCborValue::Uint(x) => Ok(*x),
        CsilCborValue::Int(x) if *x >= 0 => Ok(*x as u64),
        CsilCborValue::Int(_) => Err(CsilCborError(
            "csil cbor: negative integer where unsigned expected".to_string(),
        )),
        _ => Err(CsilCborError(
            "csil cbor: expected unsigned integer".to_string(),
        )),
    }
}

fn cbor_as_f64(v: &CsilCborValue) -> Result<f64, CsilCborError> {
    match v {
        CsilCborValue::Float(x) => Ok(*x),
        CsilCborValue::Uint(x) => Ok(*x as f64),
        CsilCborValue::Int(x) => Ok(*x as f64),
        _ => Err(CsilCborError("csil cbor: expected float".to_string())),
    }
}

fn cbor_as_bool(v: &CsilCborValue) -> Result<bool, CsilCborError> {
    match v {
        CsilCborValue::Bool(b) => Ok(*b),
        _ => Err(CsilCborError("csil cbor: expected bool".to_string())),
    }
}

fn cbor_as_text(v: &CsilCborValue) -> Result<String, CsilCborError> {
    match v {
        CsilCborValue::Text(s) => Ok(s.clone()),
        _ => Err(CsilCborError("csil cbor: expected text".to_string())),
    }
}

fn cbor_as_bytes(v: &CsilCborValue) -> Result<Vec<u8>, CsilCborError> {
    match v {
        CsilCborValue::Bytes(b) => Ok(b.clone()),
        _ => Err(CsilCborError("csil cbor: expected byte string".to_string())),
    }
}

fn cbor_as_array(v: &CsilCborValue) -> Result<&[CsilCborValue], CsilCborError> {
    match v {
        CsilCborValue::Array(a) => Ok(a),
        _ => Err(CsilCborError("csil cbor: expected array".to_string())),
    }
}

fn cbor_as_map(v: &CsilCborValue) -> Result<&[(CsilCborValue, CsilCborValue)], CsilCborError> {
    match v {
        CsilCborValue::Map(m) => Ok(m),
        _ => Err(CsilCborError("csil cbor: expected map".to_string())),
    }
}

/// Build the canonical CBOR value tree for a Ctx.
fn csil_enc_ctx(csil_v: &Ctx) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("request_id"), cbor_text(&csil_v.request_id)));
    if let Some(csil_inner) = &csil_v.deadline_ms {
        csil_entries.push((cbor_text("deadline_ms"), cbor_uint(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.contract_digest {
        csil_entries.push((cbor_text("contract_digest"), cbor_bytes(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.contract_version {
        csil_entries.push((cbor_text("contract_version"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Ctx from a decoded CBOR value tree.
fn csil_dec_ctx(csil_root: &CsilCborValue) -> Result<Ctx, CsilCborError> {
    cbor_check_record(csil_root)?;
    let request_id = {
        let csil_field = cbor_require(csil_root, "request_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let deadline_ms = match cbor_map_get(csil_root, "deadline_ms") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let contract_version = match cbor_map_get(csil_root, "contract_version") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let contract_digest = match cbor_map_get(csil_root, "contract_digest") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bytes;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(Ctx {
        request_id,
        deadline_ms,
        contract_version,
        contract_digest,
    })
}

/// Encode a Ctx to canonical CSIL CBOR bytes.
pub fn encode_ctx(csil_v: &Ctx) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_ctx(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Ctx.
pub fn decode_ctx(csil_data: &[u8]) -> Result<Ctx, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_ctx(&csil_root)
}

/// Build the canonical CBOR value tree for a ServiceError.
fn csil_enc_service_error(csil_v: &ServiceError) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("code"), cbor_uint(csil_v.code)));
    csil_entries.push((cbor_text("message"), cbor_text(&csil_v.message)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ServiceError from a decoded CBOR value tree.
fn csil_dec_service_error(csil_root: &CsilCborValue) -> Result<ServiceError, CsilCborError> {
    cbor_check_record(csil_root)?;
    let code = {
        let csil_field = cbor_require(csil_root, "code")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let message = {
        let csil_field = cbor_require(csil_root, "message")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(ServiceError { code, message })
}

/// Encode a ServiceError to canonical CSIL CBOR bytes.
pub fn encode_service_error(csil_v: &ServiceError) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_service_error(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ServiceError.
pub fn decode_service_error(csil_data: &[u8]) -> Result<ServiceError, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_service_error(&csil_root)
}

/// Build the canonical CBOR value tree for a Ok.
fn csil_enc_ok(csil_v: &Ok) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((cbor_text("ok"), cbor_bool(csil_v.ok)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Ok from a decoded CBOR value tree.
fn csil_dec_ok(csil_root: &CsilCborValue) -> Result<Ok, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ok = {
        let csil_field = cbor_require(csil_root, "ok")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    Ok(Ok { ok })
}

/// Encode a Ok to canonical CSIL CBOR bytes.
pub fn encode_ok(csil_v: &Ok) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_ok(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Ok.
pub fn decode_ok(csil_data: &[u8]) -> Result<Ok, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_ok(&csil_root)
}

/// Build the canonical CBOR value tree for a Empty.
fn csil_enc_empty(csil_v: &Empty) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Empty from a decoded CBOR value tree.
fn csil_dec_empty(csil_root: &CsilCborValue) -> Result<Empty, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    Ok(Empty { ctx })
}

/// Encode a Empty to canonical CSIL CBOR bytes.
pub fn encode_empty(csil_v: &Empty) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_empty(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Empty.
pub fn decode_empty(csil_data: &[u8]) -> Result<Empty, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_empty(&csil_root)
}

/// Build the canonical CBOR value tree for a Identity.
fn csil_enc_identity(csil_v: &Identity) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("domain"), cbor_text(&csil_v.domain)));
    if let Some(csil_inner) = &csil_v.handle {
        csil_entries.push((cbor_text("handle"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("user_id"), cbor_text(&csil_v.user_id)));
    if let Some(csil_inner) = &csil_v.display_name {
        csil_entries.push((cbor_text("display_name"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Identity from a decoded CBOR value tree.
fn csil_dec_identity(csil_root: &CsilCborValue) -> Result<Identity, CsilCborError> {
    cbor_check_record(csil_root)?;
    let user_id = {
        let csil_field = cbor_require(csil_root, "user_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let domain = {
        let csil_field = cbor_require(csil_root, "domain")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let handle = match cbor_map_get(csil_root, "handle") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let display_name = match cbor_map_get(csil_root, "display_name") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(Identity {
        user_id,
        domain,
        handle,
        display_name,
    })
}

/// Encode a Identity to canonical CSIL CBOR bytes.
pub fn encode_identity(csil_v: &Identity) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_identity(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Identity.
pub fn decode_identity(csil_data: &[u8]) -> Result<Identity, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_identity(&csil_root)
}

/// Build the canonical CBOR value tree for a RepoRef.
fn csil_enc_repo_ref(csil_v: &RepoRef) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    if let Some(csil_inner) = &csil_v.instance {
        csil_entries.push((cbor_text("instance"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a RepoRef from a decoded CBOR value tree.
fn csil_dec_repo_ref(csil_root: &CsilCborValue) -> Result<RepoRef, CsilCborError> {
    cbor_check_record(csil_root)?;
    let instance = match cbor_map_get(csil_root, "instance") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(RepoRef {
        instance,
        org,
        name,
    })
}

/// Encode a RepoRef to canonical CSIL CBOR bytes.
pub fn encode_repo_ref(csil_v: &RepoRef) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_repo_ref(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a RepoRef.
pub fn decode_repo_ref(csil_data: &[u8]) -> Result<RepoRef, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_repo_ref(&csil_root)
}

/// Build the canonical CBOR value tree for a OrgRef.
fn csil_enc_org_ref(csil_v: &OrgRef) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a OrgRef from a decoded CBOR value tree.
fn csil_dec_org_ref(csil_root: &CsilCborValue) -> Result<OrgRef, CsilCborError> {
    cbor_check_record(csil_root)?;
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(OrgRef { org })
}

/// Encode a OrgRef to canonical CSIL CBOR bytes.
pub fn encode_org_ref(csil_v: &OrgRef) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_org_ref(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a OrgRef.
pub fn decode_org_ref(csil_data: &[u8]) -> Result<OrgRef, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_org_ref(&csil_root)
}

/// Build the canonical CBOR value tree for a OrgRepoRef.
fn csil_enc_org_repo_ref(csil_v: &OrgRepoRef) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    if let Some(csil_inner) = &csil_v.repo {
        csil_entries.push((cbor_text("repo"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a OrgRepoRef from a decoded CBOR value tree.
fn csil_dec_org_repo_ref(csil_root: &CsilCborValue) -> Result<OrgRepoRef, CsilCborError> {
    cbor_check_record(csil_root)?;
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let repo = match cbor_map_get(csil_root, "repo") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(OrgRepoRef { org, repo })
}

/// Encode a OrgRepoRef to canonical CSIL CBOR bytes.
pub fn encode_org_repo_ref(csil_v: &OrgRepoRef) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_org_repo_ref(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a OrgRepoRef.
pub fn decode_org_repo_ref(csil_data: &[u8]) -> Result<OrgRepoRef, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_org_repo_ref(&csil_root)
}

/// Build the canonical CBOR value tree for a Page.
fn csil_enc_page(csil_v: &Page) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    if let Some(csil_inner) = &csil_v.limit {
        csil_entries.push((cbor_text("limit"), cbor_uint(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.cursor {
        csil_entries.push((cbor_text("cursor"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Page from a decoded CBOR value tree.
fn csil_dec_page(csil_root: &CsilCborValue) -> Result<Page, CsilCborError> {
    cbor_check_record(csil_root)?;
    let cursor = match cbor_map_get(csil_root, "cursor") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let limit = match cbor_map_get(csil_root, "limit") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(Page { cursor, limit })
}

/// Encode a Page to canonical CSIL CBOR bytes.
pub fn encode_page(csil_v: &Page) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_page(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Page.
pub fn decode_page(csil_data: &[u8]) -> Result<Page, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_page(&csil_root)
}

/// Build the canonical CBOR value tree for a ServerInfo.
fn csil_enc_server_info(csil_v: &ServerInfo) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(7);
    csil_entries.push((cbor_text("version"), cbor_text(&csil_v.version)));
    csil_entries.push((
        cbor_text("features"),
        cbor_enc_array(&csil_v.features, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    csil_entries.push((cbor_text("public_url"), cbor_text(&csil_v.public_url)));
    csil_entries.push((
        cbor_text("contract_digest"),
        cbor_bytes(&csil_v.contract_digest),
    ));
    csil_entries.push((
        cbor_text("instance_domain"),
        cbor_text(&csil_v.instance_domain),
    ));
    csil_entries.push((
        cbor_text("contract_version"),
        cbor_text(&csil_v.contract_version),
    ));
    csil_entries.push((
        cbor_text("instance_identity"),
        cbor_text(&csil_v.instance_identity),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ServerInfo from a decoded CBOR value tree.
fn csil_dec_server_info(csil_root: &CsilCborValue) -> Result<ServerInfo, CsilCborError> {
    cbor_check_record(csil_root)?;
    let version = {
        let csil_field = cbor_require(csil_root, "version")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let contract_version = {
        let csil_field = cbor_require(csil_root, "contract_version")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let contract_digest = {
        let csil_field = cbor_require(csil_root, "contract_digest")?;
        let csil_decode = cbor_as_bytes;
        csil_decode(csil_field)?
    };
    let features = {
        let csil_field = cbor_require(csil_root, "features")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let instance_domain = {
        let csil_field = cbor_require(csil_root, "instance_domain")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let public_url = {
        let csil_field = cbor_require(csil_root, "public_url")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let instance_identity = {
        let csil_field = cbor_require(csil_root, "instance_identity")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(ServerInfo {
        version,
        contract_version,
        contract_digest,
        features,
        instance_domain,
        public_url,
        instance_identity,
    })
}

/// Encode a ServerInfo to canonical CSIL CBOR bytes.
pub fn encode_server_info(csil_v: &ServerInfo) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_server_info(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ServerInfo.
pub fn decode_server_info(csil_data: &[u8]) -> Result<ServerInfo, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_server_info(&csil_root)
}

/// Build the canonical CBOR value tree for a BeginLoginRequest.
fn csil_enc_begin_login_request(
    csil_v: &BeginLoginRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.return_to {
        csil_entries.push((cbor_text("return_to"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.link_local {
        csil_entries.push((cbor_text("link_local"), cbor_bool(*csil_inner)));
    }
    csil_entries.push((
        cbor_text("identity_input"),
        cbor_text(&csil_v.identity_input),
    ));
    if let Some(csil_inner) = &csil_v.device_user_code {
        csil_entries.push((cbor_text("device_user_code"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a BeginLoginRequest from a decoded CBOR value tree.
fn csil_dec_begin_login_request(
    csil_root: &CsilCborValue,
) -> Result<BeginLoginRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let identity_input = {
        let csil_field = cbor_require(csil_root, "identity_input")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let return_to = match cbor_map_get(csil_root, "return_to") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let device_user_code = match cbor_map_get(csil_root, "device_user_code") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let link_local = match cbor_map_get(csil_root, "link_local") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(BeginLoginRequest {
        ctx,
        identity_input,
        return_to,
        device_user_code,
        link_local,
    })
}

/// Encode a BeginLoginRequest to canonical CSIL CBOR bytes.
pub fn encode_begin_login_request(csil_v: &BeginLoginRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_begin_login_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a BeginLoginRequest.
pub fn decode_begin_login_request(csil_data: &[u8]) -> Result<BeginLoginRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_begin_login_request(&csil_root)
}

/// Build the canonical CBOR value tree for a LoginPost.
fn csil_enc_login_post(csil_v: &LoginPost) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("action"), cbor_text(&csil_v.action)));
    if let Some(csil_inner) = &csil_v.username {
        csil_entries.push((cbor_text("username"), cbor_text(csil_inner)));
    }
    csil_entries.push((
        cbor_text("signed_request"),
        cbor_text(&csil_v.signed_request),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a LoginPost from a decoded CBOR value tree.
fn csil_dec_login_post(csil_root: &CsilCborValue) -> Result<LoginPost, CsilCborError> {
    cbor_check_record(csil_root)?;
    let action = {
        let csil_field = cbor_require(csil_root, "action")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let signed_request = {
        let csil_field = cbor_require(csil_root, "signed_request")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let username = match cbor_map_get(csil_root, "username") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(LoginPost {
        action,
        signed_request,
        username,
    })
}

/// Encode a LoginPost to canonical CSIL CBOR bytes.
pub fn encode_login_post(csil_v: &LoginPost) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_login_post(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a LoginPost.
pub fn decode_login_post(csil_data: &[u8]) -> Result<LoginPost, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_login_post(&csil_root)
}

/// Build the canonical CBOR value tree for a BeginLoginResponse.
fn csil_enc_begin_login_response(
    csil_v: &BeginLoginResponse,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    if let Some(csil_inner) = &csil_v.post {
        csil_entries.push((cbor_text("post"), csil_enc_login_post(csil_inner)?));
    }
    csil_entries.push((cbor_text("expires_at"), cbor_int(csil_v.expires_at)));
    csil_entries.push((cbor_text("redirect_url"), cbor_text(&csil_v.redirect_url)));
    csil_entries.push((cbor_text("attempt_token"), cbor_text(&csil_v.attempt_token)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a BeginLoginResponse from a decoded CBOR value tree.
fn csil_dec_begin_login_response(
    csil_root: &CsilCborValue,
) -> Result<BeginLoginResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let redirect_url = {
        let csil_field = cbor_require(csil_root, "redirect_url")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let attempt_token = {
        let csil_field = cbor_require(csil_root, "attempt_token")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let expires_at = {
        let csil_field = cbor_require(csil_root, "expires_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let post = match cbor_map_get(csil_root, "post") {
        Some(csil_field) => {
            let csil_decode = csil_dec_login_post;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(BeginLoginResponse {
        redirect_url,
        attempt_token,
        expires_at,
        post,
    })
}

/// Encode a BeginLoginResponse to canonical CSIL CBOR bytes.
pub fn encode_begin_login_response(csil_v: &BeginLoginResponse) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_begin_login_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a BeginLoginResponse.
pub fn decode_begin_login_response(csil_data: &[u8]) -> Result<BeginLoginResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_begin_login_response(&csil_root)
}

/// Build the canonical CBOR value tree for a CompleteLoginRequest.
fn csil_enc_complete_login_request(
    csil_v: &CompleteLoginRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("attempt_token"), cbor_text(&csil_v.attempt_token)));
    csil_entries.push((
        cbor_text("encrypted_token"),
        cbor_text(&csil_v.encrypted_token),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a CompleteLoginRequest from a decoded CBOR value tree.
fn csil_dec_complete_login_request(
    csil_root: &CsilCborValue,
) -> Result<CompleteLoginRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let attempt_token = {
        let csil_field = cbor_require(csil_root, "attempt_token")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let encrypted_token = {
        let csil_field = cbor_require(csil_root, "encrypted_token")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(CompleteLoginRequest {
        ctx,
        attempt_token,
        encrypted_token,
    })
}

/// Encode a CompleteLoginRequest to canonical CSIL CBOR bytes.
pub fn encode_complete_login_request(
    csil_v: &CompleteLoginRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_complete_login_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a CompleteLoginRequest.
pub fn decode_complete_login_request(
    csil_data: &[u8],
) -> Result<CompleteLoginRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_complete_login_request(&csil_root)
}

/// Build the canonical CBOR value tree for a Session.
fn csil_enc_session(csil_v: &Session) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("identity"), csil_enc_identity(&csil_v.identity)?));
    if let Some(csil_inner) = &csil_v.return_to {
        csil_entries.push((cbor_text("return_to"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("expires_at"), cbor_int(csil_v.expires_at)));
    csil_entries.push((cbor_text("session_token"), cbor_text(&csil_v.session_token)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Session from a decoded CBOR value tree.
fn csil_dec_session(csil_root: &CsilCborValue) -> Result<Session, CsilCborError> {
    cbor_check_record(csil_root)?;
    let session_token = {
        let csil_field = cbor_require(csil_root, "session_token")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let identity = {
        let csil_field = cbor_require(csil_root, "identity")?;
        let csil_decode = csil_dec_identity;
        csil_decode(csil_field)?
    };
    let expires_at = {
        let csil_field = cbor_require(csil_root, "expires_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let return_to = match cbor_map_get(csil_root, "return_to") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(Session {
        session_token,
        identity,
        expires_at,
        return_to,
    })
}

/// Encode a Session to canonical CSIL CBOR bytes.
pub fn encode_session(csil_v: &Session) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_session(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Session.
pub fn decode_session(csil_data: &[u8]) -> Result<Session, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_session(&csil_root)
}

/// Build the canonical CBOR value tree for a CreateTokenRequest.
fn csil_enc_create_token_request(
    csil_v: &CreateTokenRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    csil_entries.push((
        cbor_text("scopes"),
        cbor_enc_array(&csil_v.scopes, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    if let Some(csil_inner) = &csil_v.expires_at {
        csil_entries.push((cbor_text("expires_at"), cbor_int(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.client_label {
        csil_entries.push((cbor_text("client_label"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a CreateTokenRequest from a decoded CBOR value tree.
fn csil_dec_create_token_request(
    csil_root: &CsilCborValue,
) -> Result<CreateTokenRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let scopes = {
        let csil_field = cbor_require(csil_root, "scopes")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let client_label = match cbor_map_get(csil_root, "client_label") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let expires_at = match cbor_map_get(csil_root, "expires_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(CreateTokenRequest {
        ctx,
        name,
        scopes,
        client_label,
        expires_at,
    })
}

/// Encode a CreateTokenRequest to canonical CSIL CBOR bytes.
pub fn encode_create_token_request(csil_v: &CreateTokenRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_create_token_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a CreateTokenRequest.
pub fn decode_create_token_request(csil_data: &[u8]) -> Result<CreateTokenRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_create_token_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ApiToken.
fn csil_enc_api_token(csil_v: &ApiToken) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(7);
    csil_entries.push((cbor_text("id"), cbor_text(&csil_v.id)));
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    csil_entries.push((
        cbor_text("scopes"),
        cbor_enc_array(&csil_v.scopes, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    if let Some(csil_inner) = &csil_v.secret {
        csil_entries.push((cbor_text("secret"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("created_at"), cbor_int(csil_v.created_at)));
    if let Some(csil_inner) = &csil_v.expires_at {
        csil_entries.push((cbor_text("expires_at"), cbor_int(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.client_label {
        csil_entries.push((cbor_text("client_label"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ApiToken from a decoded CBOR value tree.
fn csil_dec_api_token(csil_root: &CsilCborValue) -> Result<ApiToken, CsilCborError> {
    cbor_check_record(csil_root)?;
    let id = {
        let csil_field = cbor_require(csil_root, "id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let scopes = {
        let csil_field = cbor_require(csil_root, "scopes")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let client_label = match cbor_map_get(csil_root, "client_label") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let created_at = {
        let csil_field = cbor_require(csil_root, "created_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let expires_at = match cbor_map_get(csil_root, "expires_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let secret = match cbor_map_get(csil_root, "secret") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(ApiToken {
        id,
        name,
        scopes,
        client_label,
        created_at,
        expires_at,
        secret,
    })
}

/// Encode a ApiToken to canonical CSIL CBOR bytes.
pub fn encode_api_token(csil_v: &ApiToken) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_api_token(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ApiToken.
pub fn decode_api_token(csil_data: &[u8]) -> Result<ApiToken, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_api_token(&csil_root)
}

/// Build the canonical CBOR value tree for a RevokeTokenRequest.
fn csil_enc_revoke_token_request(
    csil_v: &RevokeTokenRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("token_id"), cbor_text(&csil_v.token_id)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a RevokeTokenRequest from a decoded CBOR value tree.
fn csil_dec_revoke_token_request(
    csil_root: &CsilCborValue,
) -> Result<RevokeTokenRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let token_id = {
        let csil_field = cbor_require(csil_root, "token_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(RevokeTokenRequest { ctx, token_id })
}

/// Encode a RevokeTokenRequest to canonical CSIL CBOR bytes.
pub fn encode_revoke_token_request(csil_v: &RevokeTokenRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_revoke_token_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a RevokeTokenRequest.
pub fn decode_revoke_token_request(csil_data: &[u8]) -> Result<RevokeTokenRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_revoke_token_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ListTokensResponse.
fn csil_enc_list_tokens_response(
    csil_v: &ListTokensResponse,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("tokens"),
        cbor_enc_array(&csil_v.tokens, csil_enc_api_token)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListTokensResponse from a decoded CBOR value tree.
fn csil_dec_list_tokens_response(
    csil_root: &CsilCborValue,
) -> Result<ListTokensResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let tokens = {
        let csil_field = cbor_require(csil_root, "tokens")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_api_token);
        csil_decode(csil_field)?
    };
    Ok(ListTokensResponse { tokens })
}

/// Encode a ListTokensResponse to canonical CSIL CBOR bytes.
pub fn encode_list_tokens_response(csil_v: &ListTokensResponse) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_tokens_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListTokensResponse.
pub fn decode_list_tokens_response(csil_data: &[u8]) -> Result<ListTokensResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_tokens_response(&csil_root)
}

/// Build the canonical CBOR value tree for a Preferences.
fn csil_enc_preferences(csil_v: &Preferences) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((cbor_text("diff_layout"), cbor_text(&csil_v.diff_layout)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Preferences from a decoded CBOR value tree.
fn csil_dec_preferences(csil_root: &CsilCborValue) -> Result<Preferences, CsilCborError> {
    cbor_check_record(csil_root)?;
    let diff_layout = {
        let csil_field = cbor_require(csil_root, "diff_layout")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(Preferences { diff_layout })
}

/// Encode a Preferences to canonical CSIL CBOR bytes.
pub fn encode_preferences(csil_v: &Preferences) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_preferences(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Preferences.
pub fn decode_preferences(csil_data: &[u8]) -> Result<Preferences, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_preferences(&csil_root)
}

/// Build the canonical CBOR value tree for a SetPreferencesRequest.
fn csil_enc_set_preferences_request(
    csil_v: &SetPreferencesRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.diff_layout {
        csil_entries.push((cbor_text("diff_layout"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SetPreferencesRequest from a decoded CBOR value tree.
fn csil_dec_set_preferences_request(
    csil_root: &CsilCborValue,
) -> Result<SetPreferencesRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let diff_layout = match cbor_map_get(csil_root, "diff_layout") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(SetPreferencesRequest { ctx, diff_layout })
}

/// Encode a SetPreferencesRequest to canonical CSIL CBOR bytes.
pub fn encode_set_preferences_request(
    csil_v: &SetPreferencesRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_set_preferences_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SetPreferencesRequest.
pub fn decode_set_preferences_request(
    csil_data: &[u8],
) -> Result<SetPreferencesRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_set_preferences_request(&csil_root)
}

/// Build the canonical CBOR value tree for a WhoAmI.
fn csil_enc_who_am_i(csil_v: &WhoAmI) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(7);
    csil_entries.push((
        cbor_text("scopes"),
        cbor_enc_array(&csil_v.scopes, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    csil_entries.push((cbor_text("identity"), csil_enc_identity(&csil_v.identity)?));
    if let Some(csil_inner) = &csil_v.acting_via {
        csil_entries.push((cbor_text("acting_via"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.expires_at {
        csil_entries.push((cbor_text("expires_at"), cbor_int(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.personal_org {
        csil_entries.push((cbor_text("personal_org"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.instance_role {
        csil_entries.push((cbor_text("instance_role"), cbor_text(csil_inner)));
    }
    csil_entries.push((
        cbor_text("credential_kind"),
        cbor_text(&csil_v.credential_kind),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a WhoAmI from a decoded CBOR value tree.
fn csil_dec_who_am_i(csil_root: &CsilCborValue) -> Result<WhoAmI, CsilCborError> {
    cbor_check_record(csil_root)?;
    let identity = {
        let csil_field = cbor_require(csil_root, "identity")?;
        let csil_decode = csil_dec_identity;
        csil_decode(csil_field)?
    };
    let scopes = {
        let csil_field = cbor_require(csil_root, "scopes")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let credential_kind = {
        let csil_field = cbor_require(csil_root, "credential_kind")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let acting_via = match cbor_map_get(csil_root, "acting_via") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let expires_at = match cbor_map_get(csil_root, "expires_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let instance_role = match cbor_map_get(csil_root, "instance_role") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let personal_org = match cbor_map_get(csil_root, "personal_org") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(WhoAmI {
        identity,
        scopes,
        credential_kind,
        acting_via,
        expires_at,
        instance_role,
        personal_org,
    })
}

/// Encode a WhoAmI to canonical CSIL CBOR bytes.
pub fn encode_who_am_i(csil_v: &WhoAmI) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_who_am_i(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a WhoAmI.
pub fn decode_who_am_i(csil_data: &[u8]) -> Result<WhoAmI, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_who_am_i(&csil_root)
}

/// Build the canonical CBOR value tree for a BeginDeviceRequest.
fn csil_enc_begin_device_request(
    csil_v: &BeginDeviceRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((
        cbor_text("scopes"),
        cbor_enc_array(&csil_v.scopes, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    csil_entries.push((cbor_text("client_label"), cbor_text(&csil_v.client_label)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a BeginDeviceRequest from a decoded CBOR value tree.
fn csil_dec_begin_device_request(
    csil_root: &CsilCborValue,
) -> Result<BeginDeviceRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let client_label = {
        let csil_field = cbor_require(csil_root, "client_label")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let scopes = {
        let csil_field = cbor_require(csil_root, "scopes")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    Ok(BeginDeviceRequest {
        ctx,
        client_label,
        scopes,
    })
}

/// Encode a BeginDeviceRequest to canonical CSIL CBOR bytes.
pub fn encode_begin_device_request(csil_v: &BeginDeviceRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_begin_device_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a BeginDeviceRequest.
pub fn decode_begin_device_request(csil_data: &[u8]) -> Result<BeginDeviceRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_begin_device_request(&csil_root)
}

/// Build the canonical CBOR value tree for a DeviceCode.
fn csil_enc_device_code(csil_v: &DeviceCode) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("user_code"), cbor_text(&csil_v.user_code)));
    csil_entries.push((cbor_text("expires_at"), cbor_int(csil_v.expires_at)));
    csil_entries.push((cbor_text("device_code"), cbor_text(&csil_v.device_code)));
    csil_entries.push((
        cbor_text("poll_interval_ms"),
        cbor_uint(csil_v.poll_interval_ms),
    ));
    csil_entries.push((
        cbor_text("verification_url"),
        cbor_text(&csil_v.verification_url),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a DeviceCode from a decoded CBOR value tree.
fn csil_dec_device_code(csil_root: &CsilCborValue) -> Result<DeviceCode, CsilCborError> {
    cbor_check_record(csil_root)?;
    let device_code = {
        let csil_field = cbor_require(csil_root, "device_code")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let user_code = {
        let csil_field = cbor_require(csil_root, "user_code")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let verification_url = {
        let csil_field = cbor_require(csil_root, "verification_url")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let expires_at = {
        let csil_field = cbor_require(csil_root, "expires_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let poll_interval_ms = {
        let csil_field = cbor_require(csil_root, "poll_interval_ms")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    Ok(DeviceCode {
        device_code,
        user_code,
        verification_url,
        expires_at,
        poll_interval_ms,
    })
}

/// Encode a DeviceCode to canonical CSIL CBOR bytes.
pub fn encode_device_code(csil_v: &DeviceCode) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_device_code(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a DeviceCode.
pub fn decode_device_code(csil_data: &[u8]) -> Result<DeviceCode, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_device_code(&csil_root)
}

/// Build the canonical CBOR value tree for a DevicePollRequest.
fn csil_enc_device_poll_request(
    csil_v: &DevicePollRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("device_code"), cbor_text(&csil_v.device_code)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a DevicePollRequest from a decoded CBOR value tree.
fn csil_dec_device_poll_request(
    csil_root: &CsilCborValue,
) -> Result<DevicePollRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let device_code = {
        let csil_field = cbor_require(csil_root, "device_code")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(DevicePollRequest { ctx, device_code })
}

/// Encode a DevicePollRequest to canonical CSIL CBOR bytes.
pub fn encode_device_poll_request(csil_v: &DevicePollRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_device_poll_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a DevicePollRequest.
pub fn decode_device_poll_request(csil_data: &[u8]) -> Result<DevicePollRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_device_poll_request(&csil_root)
}

/// Build the canonical CBOR value tree for a DevicePollResponse.
fn csil_enc_device_poll_response(
    csil_v: &DevicePollResponse,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    if let Some(csil_inner) = &csil_v.token {
        csil_entries.push((cbor_text("token"), csil_enc_api_token(csil_inner)?));
    }
    csil_entries.push((cbor_text("pending"), cbor_bool(csil_v.pending)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a DevicePollResponse from a decoded CBOR value tree.
fn csil_dec_device_poll_response(
    csil_root: &CsilCborValue,
) -> Result<DevicePollResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let pending = {
        let csil_field = cbor_require(csil_root, "pending")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let token = match cbor_map_get(csil_root, "token") {
        Some(csil_field) => {
            let csil_decode = csil_dec_api_token;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(DevicePollResponse { pending, token })
}

/// Encode a DevicePollResponse to canonical CSIL CBOR bytes.
pub fn encode_device_poll_response(csil_v: &DevicePollResponse) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_device_poll_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a DevicePollResponse.
pub fn decode_device_poll_response(csil_data: &[u8]) -> Result<DevicePollResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_device_poll_response(&csil_root)
}

/// Build the canonical CBOR value tree for a DeviceApproveRequest.
fn csil_enc_device_approve_request(
    csil_v: &DeviceApproveRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("approve"), cbor_bool(csil_v.approve)));
    csil_entries.push((cbor_text("user_code"), cbor_text(&csil_v.user_code)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a DeviceApproveRequest from a decoded CBOR value tree.
fn csil_dec_device_approve_request(
    csil_root: &CsilCborValue,
) -> Result<DeviceApproveRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let user_code = {
        let csil_field = cbor_require(csil_root, "user_code")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let approve = {
        let csil_field = cbor_require(csil_root, "approve")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    Ok(DeviceApproveRequest {
        ctx,
        user_code,
        approve,
    })
}

/// Encode a DeviceApproveRequest to canonical CSIL CBOR bytes.
pub fn encode_device_approve_request(
    csil_v: &DeviceApproveRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_device_approve_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a DeviceApproveRequest.
pub fn decode_device_approve_request(
    csil_data: &[u8],
) -> Result<DeviceApproveRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_device_approve_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ActAsExchangeRequest.
fn csil_enc_act_as_exchange_request(
    csil_v: &ActAsExchangeRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((
        cbor_text("credential_cbor"),
        cbor_bytes(&csil_v.credential_cbor),
    ));
    csil_entries.push((
        cbor_text("requested_scopes"),
        cbor_enc_array(&csil_v.requested_scopes, |csil_elem| {
            Ok(cbor_text(csil_elem))
        })?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ActAsExchangeRequest from a decoded CBOR value tree.
fn csil_dec_act_as_exchange_request(
    csil_root: &CsilCborValue,
) -> Result<ActAsExchangeRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let credential_cbor = {
        let csil_field = cbor_require(csil_root, "credential_cbor")?;
        let csil_decode = cbor_as_bytes;
        csil_decode(csil_field)?
    };
    let requested_scopes = {
        let csil_field = cbor_require(csil_root, "requested_scopes")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    Ok(ActAsExchangeRequest {
        ctx,
        credential_cbor,
        requested_scopes,
    })
}

/// Encode a ActAsExchangeRequest to canonical CSIL CBOR bytes.
pub fn encode_act_as_exchange_request(
    csil_v: &ActAsExchangeRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_act_as_exchange_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ActAsExchangeRequest.
pub fn decode_act_as_exchange_request(
    csil_data: &[u8],
) -> Result<ActAsExchangeRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_act_as_exchange_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ScopedBearer.
fn csil_enc_scoped_bearer(csil_v: &ScopedBearer) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("bearer"), cbor_text(&csil_v.bearer)));
    csil_entries.push((
        cbor_text("scopes"),
        cbor_enc_array(&csil_v.scopes, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    csil_entries.push((cbor_text("subject"), csil_enc_identity(&csil_v.subject)?));
    csil_entries.push((cbor_text("acting_via"), cbor_text(&csil_v.acting_via)));
    csil_entries.push((cbor_text("expires_at"), cbor_int(csil_v.expires_at)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ScopedBearer from a decoded CBOR value tree.
fn csil_dec_scoped_bearer(csil_root: &CsilCborValue) -> Result<ScopedBearer, CsilCborError> {
    cbor_check_record(csil_root)?;
    let bearer = {
        let csil_field = cbor_require(csil_root, "bearer")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let scopes = {
        let csil_field = cbor_require(csil_root, "scopes")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let expires_at = {
        let csil_field = cbor_require(csil_root, "expires_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let subject = {
        let csil_field = cbor_require(csil_root, "subject")?;
        let csil_decode = csil_dec_identity;
        csil_decode(csil_field)?
    };
    let acting_via = {
        let csil_field = cbor_require(csil_root, "acting_via")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(ScopedBearer {
        bearer,
        scopes,
        expires_at,
        subject,
        acting_via,
    })
}

/// Encode a ScopedBearer to canonical CSIL CBOR bytes.
pub fn encode_scoped_bearer(csil_v: &ScopedBearer) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_scoped_bearer(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ScopedBearer.
pub fn decode_scoped_bearer(csil_data: &[u8]) -> Result<ScopedBearer, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_scoped_bearer(&csil_root)
}

/// Build the canonical CBOR value tree for a ScopeSetRequest.
fn csil_enc_scope_set_request(csil_v: &ScopeSetRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((
        cbor_text("scopes"),
        cbor_enc_array(&csil_v.scopes, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    csil_entries.push((cbor_text("grantee_cbor"), cbor_bytes(&csil_v.grantee_cbor)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ScopeSetRequest from a decoded CBOR value tree.
fn csil_dec_scope_set_request(csil_root: &CsilCborValue) -> Result<ScopeSetRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let grantee_cbor = {
        let csil_field = cbor_require(csil_root, "grantee_cbor")?;
        let csil_decode = cbor_as_bytes;
        csil_decode(csil_field)?
    };
    let scopes = {
        let csil_field = cbor_require(csil_root, "scopes")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    Ok(ScopeSetRequest {
        ctx,
        grantee_cbor,
        scopes,
    })
}

/// Encode a ScopeSetRequest to canonical CSIL CBOR bytes.
pub fn encode_scope_set_request(csil_v: &ScopeSetRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_scope_set_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ScopeSetRequest.
pub fn decode_scope_set_request(csil_data: &[u8]) -> Result<ScopeSetRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_scope_set_request(&csil_root)
}

/// Build the canonical CBOR value tree for a SignedActAsScopeSet.
fn csil_enc_signed_act_as_scope_set(
    csil_v: &SignedActAsScopeSet,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((
        cbor_text("scopes"),
        cbor_enc_array(&csil_v.scopes, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    csil_entries.push((cbor_text("expires_at"), cbor_int(csil_v.expires_at)));
    csil_entries.push((
        cbor_text("scope_set_cbor"),
        cbor_bytes(&csil_v.scope_set_cbor),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SignedActAsScopeSet from a decoded CBOR value tree.
fn csil_dec_signed_act_as_scope_set(
    csil_root: &CsilCborValue,
) -> Result<SignedActAsScopeSet, CsilCborError> {
    cbor_check_record(csil_root)?;
    let scope_set_cbor = {
        let csil_field = cbor_require(csil_root, "scope_set_cbor")?;
        let csil_decode = cbor_as_bytes;
        csil_decode(csil_field)?
    };
    let scopes = {
        let csil_field = cbor_require(csil_root, "scopes")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let expires_at = {
        let csil_field = cbor_require(csil_root, "expires_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    Ok(SignedActAsScopeSet {
        scope_set_cbor,
        scopes,
        expires_at,
    })
}

/// Encode a SignedActAsScopeSet to canonical CSIL CBOR bytes.
pub fn encode_signed_act_as_scope_set(
    csil_v: &SignedActAsScopeSet,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_signed_act_as_scope_set(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SignedActAsScopeSet.
pub fn decode_signed_act_as_scope_set(
    csil_data: &[u8],
) -> Result<SignedActAsScopeSet, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_signed_act_as_scope_set(&csil_root)
}

/// Build the canonical CBOR value tree for a SshKeyInfo.
fn csil_enc_ssh_key_info(csil_v: &SshKeyInfo) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(8);
    csil_entries.push((cbor_text("usage"), cbor_text(&csil_v.usage)));
    csil_entries.push((cbor_text("key_id"), cbor_text(&csil_v.key_id)));
    csil_entries.push((cbor_text("status"), cbor_text(&csil_v.status)));
    csil_entries.push((cbor_text("created_at"), cbor_int(csil_v.created_at)));
    csil_entries.push((cbor_text("public_key"), cbor_text(&csil_v.public_key)));
    if let Some(csil_inner) = &csil_v.instance_id {
        csil_entries.push((cbor_text("instance_id"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.application_id {
        csil_entries.push((cbor_text("application_id"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.attested_until {
        csil_entries.push((cbor_text("attested_until"), cbor_int(*csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SshKeyInfo from a decoded CBOR value tree.
fn csil_dec_ssh_key_info(csil_root: &CsilCborValue) -> Result<SshKeyInfo, CsilCborError> {
    cbor_check_record(csil_root)?;
    let key_id = {
        let csil_field = cbor_require(csil_root, "key_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let public_key = {
        let csil_field = cbor_require(csil_root, "public_key")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let usage = {
        let csil_field = cbor_require(csil_root, "usage")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let status = {
        let csil_field = cbor_require(csil_root, "status")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let application_id = match cbor_map_get(csil_root, "application_id") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let instance_id = match cbor_map_get(csil_root, "instance_id") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let attested_until = match cbor_map_get(csil_root, "attested_until") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let created_at = {
        let csil_field = cbor_require(csil_root, "created_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    Ok(SshKeyInfo {
        key_id,
        public_key,
        usage,
        status,
        application_id,
        instance_id,
        attested_until,
        created_at,
    })
}

/// Encode a SshKeyInfo to canonical CSIL CBOR bytes.
pub fn encode_ssh_key_info(csil_v: &SshKeyInfo) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_ssh_key_info(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SshKeyInfo.
pub fn decode_ssh_key_info(csil_data: &[u8]) -> Result<SshKeyInfo, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_ssh_key_info(&csil_root)
}

/// Build the canonical CBOR value tree for a SshKeyStatement.
fn csil_enc_ssh_key_statement(csil_v: &SshKeyStatement) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(8);
    csil_entries.push((cbor_text("usage"), cbor_text(&csil_v.usage)));
    csil_entries.push((cbor_text("issued_at"), cbor_int(csil_v.issued_at)));
    csil_entries.push((cbor_text("lk_key_id"), cbor_text(&csil_v.lk_key_id)));
    csil_entries.push((cbor_text("public_key"), cbor_text(&csil_v.public_key)));
    csil_entries.push((cbor_text("instance_id"), cbor_text(&csil_v.instance_id)));
    csil_entries.push((
        cbor_text("application_id"),
        cbor_text(&csil_v.application_id),
    ));
    csil_entries.push((
        cbor_text("subject_domain"),
        cbor_text(&csil_v.subject_domain),
    ));
    csil_entries.push((
        cbor_text("subject_user_id"),
        cbor_text(&csil_v.subject_user_id),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SshKeyStatement from a decoded CBOR value tree.
fn csil_dec_ssh_key_statement(csil_root: &CsilCborValue) -> Result<SshKeyStatement, CsilCborError> {
    cbor_check_record(csil_root)?;
    let subject_user_id = {
        let csil_field = cbor_require(csil_root, "subject_user_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let subject_domain = {
        let csil_field = cbor_require(csil_root, "subject_domain")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let application_id = {
        let csil_field = cbor_require(csil_root, "application_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let instance_id = {
        let csil_field = cbor_require(csil_root, "instance_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let lk_key_id = {
        let csil_field = cbor_require(csil_root, "lk_key_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let public_key = {
        let csil_field = cbor_require(csil_root, "public_key")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let usage = {
        let csil_field = cbor_require(csil_root, "usage")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let issued_at = {
        let csil_field = cbor_require(csil_root, "issued_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    Ok(SshKeyStatement {
        subject_user_id,
        subject_domain,
        application_id,
        instance_id,
        lk_key_id,
        public_key,
        usage,
        issued_at,
    })
}

/// Encode a SshKeyStatement to canonical CSIL CBOR bytes.
pub fn encode_ssh_key_statement(csil_v: &SshKeyStatement) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_ssh_key_statement(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SshKeyStatement.
pub fn decode_ssh_key_statement(csil_data: &[u8]) -> Result<SshKeyStatement, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_ssh_key_statement(&csil_root)
}

/// Build the canonical CBOR value tree for a SshKeyVoucher.
fn csil_enc_ssh_key_voucher(csil_v: &SshKeyVoucher) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("signature"), cbor_bytes(&csil_v.signature)));
    csil_entries.push((cbor_text("statement"), cbor_bytes(&csil_v.statement)));
    csil_entries.push((cbor_text("possession"), cbor_text(&csil_v.possession)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SshKeyVoucher from a decoded CBOR value tree.
fn csil_dec_ssh_key_voucher(csil_root: &CsilCborValue) -> Result<SshKeyVoucher, CsilCborError> {
    cbor_check_record(csil_root)?;
    let statement = {
        let csil_field = cbor_require(csil_root, "statement")?;
        let csil_decode = cbor_as_bytes;
        csil_decode(csil_field)?
    };
    let signature = {
        let csil_field = cbor_require(csil_root, "signature")?;
        let csil_decode = cbor_as_bytes;
        csil_decode(csil_field)?
    };
    let possession = {
        let csil_field = cbor_require(csil_root, "possession")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(SshKeyVoucher {
        statement,
        signature,
        possession,
    })
}

/// Encode a SshKeyVoucher to canonical CSIL CBOR bytes.
pub fn encode_ssh_key_voucher(csil_v: &SshKeyVoucher) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_ssh_key_voucher(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SshKeyVoucher.
pub fn decode_ssh_key_voucher(csil_data: &[u8]) -> Result<SshKeyVoucher, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_ssh_key_voucher(&csil_root)
}

/// Build the canonical CBOR value tree for a RegisterKeyRequest.
fn csil_enc_register_key_request(
    csil_v: &RegisterKeyRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(7);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("usage"), cbor_text(&csil_v.usage)));
    if let Some(csil_inner) = &csil_v.voucher {
        csil_entries.push((cbor_text("voucher"), csil_enc_ssh_key_voucher(csil_inner)?));
    }
    if let Some(csil_inner) = &csil_v.lk_key_id {
        csil_entries.push((cbor_text("lk_key_id"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("public_key"), cbor_text(&csil_v.public_key)));
    if let Some(csil_inner) = &csil_v.instance_id {
        csil_entries.push((cbor_text("instance_id"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.application_id {
        csil_entries.push((cbor_text("application_id"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a RegisterKeyRequest from a decoded CBOR value tree.
fn csil_dec_register_key_request(
    csil_root: &CsilCborValue,
) -> Result<RegisterKeyRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let public_key = {
        let csil_field = cbor_require(csil_root, "public_key")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let usage = {
        let csil_field = cbor_require(csil_root, "usage")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let application_id = match cbor_map_get(csil_root, "application_id") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let instance_id = match cbor_map_get(csil_root, "instance_id") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let lk_key_id = match cbor_map_get(csil_root, "lk_key_id") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let voucher = match cbor_map_get(csil_root, "voucher") {
        Some(csil_field) => {
            let csil_decode = csil_dec_ssh_key_voucher;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(RegisterKeyRequest {
        ctx,
        public_key,
        usage,
        application_id,
        instance_id,
        lk_key_id,
        voucher,
    })
}

/// Encode a RegisterKeyRequest to canonical CSIL CBOR bytes.
pub fn encode_register_key_request(csil_v: &RegisterKeyRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_register_key_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a RegisterKeyRequest.
pub fn decode_register_key_request(csil_data: &[u8]) -> Result<RegisterKeyRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_register_key_request(&csil_root)
}

/// Build the canonical CBOR value tree for a KeyRef.
fn csil_enc_key_ref(csil_v: &KeyRef) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("key_id"), cbor_text(&csil_v.key_id)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a KeyRef from a decoded CBOR value tree.
fn csil_dec_key_ref(csil_root: &CsilCborValue) -> Result<KeyRef, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let key_id = {
        let csil_field = cbor_require(csil_root, "key_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(KeyRef { ctx, key_id })
}

/// Encode a KeyRef to canonical CSIL CBOR bytes.
pub fn encode_key_ref(csil_v: &KeyRef) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_key_ref(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a KeyRef.
pub fn decode_key_ref(csil_data: &[u8]) -> Result<KeyRef, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_key_ref(&csil_root)
}

/// Build the canonical CBOR value tree for a ListKeysResponse.
fn csil_enc_list_keys_response(csil_v: &ListKeysResponse) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("keys"),
        cbor_enc_array(&csil_v.keys, csil_enc_ssh_key_info)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListKeysResponse from a decoded CBOR value tree.
fn csil_dec_list_keys_response(
    csil_root: &CsilCborValue,
) -> Result<ListKeysResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let keys = {
        let csil_field = cbor_require(csil_root, "keys")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_ssh_key_info);
        csil_decode(csil_field)?
    };
    Ok(ListKeysResponse { keys })
}

/// Encode a ListKeysResponse to canonical CSIL CBOR bytes.
pub fn encode_list_keys_response(csil_v: &ListKeysResponse) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_keys_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListKeysResponse.
pub fn decode_list_keys_response(csil_data: &[u8]) -> Result<ListKeysResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_keys_response(&csil_root)
}

/// Build the canonical CBOR value tree for a GithubLink.
fn csil_enc_github_link(csil_v: &GithubLink) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(9);
    if let Some(csil_inner) = &csil_v.kind {
        csil_entries.push((cbor_text("kind"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.login {
        csil_entries.push((cbor_text("login"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("linked"), cbor_bool(csil_v.linked)));
    if let Some(csil_inner) = &csil_v.app_slug {
        csil_entries.push((cbor_text("app_slug"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.github_id {
        csil_entries.push((cbor_text("github_id"), cbor_uint(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.linked_at {
        csil_entries.push((cbor_text("linked_at"), cbor_int(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.start_url {
        csil_entries.push((cbor_text("start_url"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.expires_at {
        csil_entries.push((cbor_text("expires_at"), cbor_int(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.broken_reason {
        csil_entries.push((cbor_text("broken_reason"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a GithubLink from a decoded CBOR value tree.
fn csil_dec_github_link(csil_root: &CsilCborValue) -> Result<GithubLink, CsilCborError> {
    cbor_check_record(csil_root)?;
    let linked = {
        let csil_field = cbor_require(csil_root, "linked")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let kind = match cbor_map_get(csil_root, "kind") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let login = match cbor_map_get(csil_root, "login") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let github_id = match cbor_map_get(csil_root, "github_id") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let linked_at = match cbor_map_get(csil_root, "linked_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let expires_at = match cbor_map_get(csil_root, "expires_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let broken_reason = match cbor_map_get(csil_root, "broken_reason") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let start_url = match cbor_map_get(csil_root, "start_url") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let app_slug = match cbor_map_get(csil_root, "app_slug") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(GithubLink {
        linked,
        kind,
        login,
        github_id,
        linked_at,
        expires_at,
        broken_reason,
        start_url,
        app_slug,
    })
}

/// Encode a GithubLink to canonical CSIL CBOR bytes.
pub fn encode_github_link(csil_v: &GithubLink) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_github_link(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a GithubLink.
pub fn decode_github_link(csil_data: &[u8]) -> Result<GithubLink, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_github_link(&csil_root)
}

/// Build the canonical CBOR value tree for a SetGithubTokenRequest.
fn csil_enc_set_github_token_request(
    csil_v: &SetGithubTokenRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("token"), cbor_text(&csil_v.token)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SetGithubTokenRequest from a decoded CBOR value tree.
fn csil_dec_set_github_token_request(
    csil_root: &CsilCborValue,
) -> Result<SetGithubTokenRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let token = {
        let csil_field = cbor_require(csil_root, "token")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(SetGithubTokenRequest { ctx, token })
}

/// Encode a SetGithubTokenRequest to canonical CSIL CBOR bytes.
pub fn encode_set_github_token_request(
    csil_v: &SetGithubTokenRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_set_github_token_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SetGithubTokenRequest.
pub fn decode_set_github_token_request(
    csil_data: &[u8],
) -> Result<SetGithubTokenRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_set_github_token_request(&csil_root)
}

/// Build the canonical CBOR value tree for a LocalLoginRequest.
fn csil_enc_local_login_request(
    csil_v: &LocalLoginRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("password"), cbor_text(&csil_v.password)));
    csil_entries.push((cbor_text("username"), cbor_text(&csil_v.username)));
    if let Some(csil_inner) = &csil_v.return_to {
        csil_entries.push((cbor_text("return_to"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.device_user_code {
        csil_entries.push((cbor_text("device_user_code"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a LocalLoginRequest from a decoded CBOR value tree.
fn csil_dec_local_login_request(
    csil_root: &CsilCborValue,
) -> Result<LocalLoginRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let username = {
        let csil_field = cbor_require(csil_root, "username")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let password = {
        let csil_field = cbor_require(csil_root, "password")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let return_to = match cbor_map_get(csil_root, "return_to") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let device_user_code = match cbor_map_get(csil_root, "device_user_code") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(LocalLoginRequest {
        ctx,
        username,
        password,
        return_to,
        device_user_code,
    })
}

/// Encode a LocalLoginRequest to canonical CSIL CBOR bytes.
pub fn encode_local_login_request(csil_v: &LocalLoginRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_local_login_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a LocalLoginRequest.
pub fn decode_local_login_request(csil_data: &[u8]) -> Result<LocalLoginRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_local_login_request(&csil_root)
}

/// Build the canonical CBOR value tree for a CreateLocalAccountRequest.
fn csil_enc_create_local_account_request(
    csil_v: &CreateLocalAccountRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("password"), cbor_text(&csil_v.password)));
    csil_entries.push((cbor_text("username"), cbor_text(&csil_v.username)));
    if let Some(csil_inner) = &csil_v.display_name {
        csil_entries.push((cbor_text("display_name"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a CreateLocalAccountRequest from a decoded CBOR value tree.
fn csil_dec_create_local_account_request(
    csil_root: &CsilCborValue,
) -> Result<CreateLocalAccountRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let username = {
        let csil_field = cbor_require(csil_root, "username")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let password = {
        let csil_field = cbor_require(csil_root, "password")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let display_name = match cbor_map_get(csil_root, "display_name") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(CreateLocalAccountRequest {
        ctx,
        username,
        password,
        display_name,
    })
}

/// Encode a CreateLocalAccountRequest to canonical CSIL CBOR bytes.
pub fn encode_create_local_account_request(
    csil_v: &CreateLocalAccountRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_create_local_account_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a CreateLocalAccountRequest.
pub fn decode_create_local_account_request(
    csil_data: &[u8],
) -> Result<CreateLocalAccountRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_create_local_account_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ResetLocalPasswordRequest.
fn csil_enc_reset_local_password_request(
    csil_v: &ResetLocalPasswordRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("identity"), cbor_text(&csil_v.identity)));
    csil_entries.push((cbor_text("password"), cbor_text(&csil_v.password)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ResetLocalPasswordRequest from a decoded CBOR value tree.
fn csil_dec_reset_local_password_request(
    csil_root: &CsilCborValue,
) -> Result<ResetLocalPasswordRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let identity = {
        let csil_field = cbor_require(csil_root, "identity")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let password = {
        let csil_field = cbor_require(csil_root, "password")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(ResetLocalPasswordRequest {
        ctx,
        identity,
        password,
    })
}

/// Encode a ResetLocalPasswordRequest to canonical CSIL CBOR bytes.
pub fn encode_reset_local_password_request(
    csil_v: &ResetLocalPasswordRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_reset_local_password_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ResetLocalPasswordRequest.
pub fn decode_reset_local_password_request(
    csil_data: &[u8],
) -> Result<ResetLocalPasswordRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_reset_local_password_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ChangeLocalPasswordRequest.
fn csil_enc_change_local_password_request(
    csil_v: &ChangeLocalPasswordRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("new_password"), cbor_text(&csil_v.new_password)));
    csil_entries.push((
        cbor_text("current_password"),
        cbor_text(&csil_v.current_password),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ChangeLocalPasswordRequest from a decoded CBOR value tree.
fn csil_dec_change_local_password_request(
    csil_root: &CsilCborValue,
) -> Result<ChangeLocalPasswordRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let current_password = {
        let csil_field = cbor_require(csil_root, "current_password")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let new_password = {
        let csil_field = cbor_require(csil_root, "new_password")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(ChangeLocalPasswordRequest {
        ctx,
        current_password,
        new_password,
    })
}

/// Encode a ChangeLocalPasswordRequest to canonical CSIL CBOR bytes.
pub fn encode_change_local_password_request(
    csil_v: &ChangeLocalPasswordRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_change_local_password_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ChangeLocalPasswordRequest.
pub fn decode_change_local_password_request(
    csil_data: &[u8],
) -> Result<ChangeLocalPasswordRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_change_local_password_request(&csil_root)
}

/// Build the canonical CBOR value tree for a LocalAccount.
fn csil_enc_local_account(csil_v: &LocalAccount) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("identity"), csil_enc_identity(&csil_v.identity)?));
    if let Some(csil_inner) = &csil_v.username {
        csil_entries.push((cbor_text("username"), cbor_text(csil_inner)));
    }
    csil_entries.push((
        cbor_text("password_login"),
        cbor_bool(csil_v.password_login),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a LocalAccount from a decoded CBOR value tree.
fn csil_dec_local_account(csil_root: &CsilCborValue) -> Result<LocalAccount, CsilCborError> {
    cbor_check_record(csil_root)?;
    let identity = {
        let csil_field = cbor_require(csil_root, "identity")?;
        let csil_decode = csil_dec_identity;
        csil_decode(csil_field)?
    };
    let username = match cbor_map_get(csil_root, "username") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let password_login = {
        let csil_field = cbor_require(csil_root, "password_login")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    Ok(LocalAccount {
        identity,
        username,
        password_login,
    })
}

/// Encode a LocalAccount to canonical CSIL CBOR bytes.
pub fn encode_local_account(csil_v: &LocalAccount) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_local_account(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a LocalAccount.
pub fn decode_local_account(csil_data: &[u8]) -> Result<LocalAccount, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_local_account(&csil_root)
}

/// Build the canonical CBOR value tree for a Org.
fn csil_enc_org(csil_v: &Org) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(8);
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    if let Some(csil_inner) = &csil_v.personal {
        csil_entries.push((cbor_text("personal"), cbor_bool(*csil_inner)));
    }
    csil_entries.push((cbor_text("created_at"), cbor_int(csil_v.created_at)));
    if let Some(csil_inner) = &csil_v.viewer_role {
        csil_entries.push((cbor_text("viewer_role"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.display_name {
        csil_entries.push((cbor_text("display_name"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.github_owner {
        csil_entries.push((cbor_text("github_owner"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.default_merge_kinds {
        csil_entries.push((
            cbor_text("default_merge_kinds"),
            cbor_enc_array(csil_inner, |csil_elem| Ok(cbor_text(csil_elem)))?,
        ));
    }
    if let Some(csil_inner) = &csil_v.default_required_approvals {
        csil_entries.push((
            cbor_text("default_required_approvals"),
            cbor_uint(*csil_inner),
        ));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Org from a decoded CBOR value tree.
fn csil_dec_org(csil_root: &CsilCborValue) -> Result<Org, CsilCborError> {
    cbor_check_record(csil_root)?;
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let display_name = match cbor_map_get(csil_root, "display_name") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let github_owner = match cbor_map_get(csil_root, "github_owner") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let created_at = {
        let csil_field = cbor_require(csil_root, "created_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let viewer_role = match cbor_map_get(csil_root, "viewer_role") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let default_merge_kinds = match cbor_map_get(csil_root, "default_merge_kinds") {
        Some(csil_field) => {
            let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let default_required_approvals = match cbor_map_get(csil_root, "default_required_approvals") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let personal = match cbor_map_get(csil_root, "personal") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(Org {
        name,
        display_name,
        github_owner,
        created_at,
        viewer_role,
        default_merge_kinds,
        default_required_approvals,
        personal,
    })
}

/// Encode a Org to canonical CSIL CBOR bytes.
pub fn encode_org(csil_v: &Org) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_org(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Org.
pub fn decode_org(csil_data: &[u8]) -> Result<Org, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_org(&csil_root)
}

/// Build the canonical CBOR value tree for a CreatePersonalOrgRequest.
fn csil_enc_create_personal_org_request(
    csil_v: &CreatePersonalOrgRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.name {
        csil_entries.push((cbor_text("name"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a CreatePersonalOrgRequest from a decoded CBOR value tree.
fn csil_dec_create_personal_org_request(
    csil_root: &CsilCborValue,
) -> Result<CreatePersonalOrgRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let name = match cbor_map_get(csil_root, "name") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(CreatePersonalOrgRequest { ctx, name })
}

/// Encode a CreatePersonalOrgRequest to canonical CSIL CBOR bytes.
pub fn encode_create_personal_org_request(
    csil_v: &CreatePersonalOrgRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_create_personal_org_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a CreatePersonalOrgRequest.
pub fn decode_create_personal_org_request(
    csil_data: &[u8],
) -> Result<CreatePersonalOrgRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_create_personal_org_request(&csil_root)
}

/// Build the canonical CBOR value tree for a CreateOrgRequest.
fn csil_enc_create_org_request(csil_v: &CreateOrgRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    if let Some(csil_inner) = &csil_v.display_name {
        csil_entries.push((cbor_text("display_name"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.github_owner {
        csil_entries.push((cbor_text("github_owner"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a CreateOrgRequest from a decoded CBOR value tree.
fn csil_dec_create_org_request(
    csil_root: &CsilCborValue,
) -> Result<CreateOrgRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let display_name = match cbor_map_get(csil_root, "display_name") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let github_owner = match cbor_map_get(csil_root, "github_owner") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(CreateOrgRequest {
        ctx,
        name,
        display_name,
        github_owner,
    })
}

/// Encode a CreateOrgRequest to canonical CSIL CBOR bytes.
pub fn encode_create_org_request(csil_v: &CreateOrgRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_create_org_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a CreateOrgRequest.
pub fn decode_create_org_request(csil_data: &[u8]) -> Result<CreateOrgRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_create_org_request(&csil_root)
}

/// Build the canonical CBOR value tree for a GetOrgRequest.
fn csil_enc_get_org_request(csil_v: &GetOrgRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a GetOrgRequest from a decoded CBOR value tree.
fn csil_dec_get_org_request(csil_root: &CsilCborValue) -> Result<GetOrgRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(GetOrgRequest { ctx, org })
}

/// Encode a GetOrgRequest to canonical CSIL CBOR bytes.
pub fn encode_get_org_request(csil_v: &GetOrgRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_get_org_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a GetOrgRequest.
pub fn decode_get_org_request(csil_data: &[u8]) -> Result<GetOrgRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_get_org_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ListOrgsRequest.
fn csil_enc_list_orgs_request(csil_v: &ListOrgsRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.page {
        csil_entries.push((cbor_text("page"), csil_enc_page(csil_inner)?));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListOrgsRequest from a decoded CBOR value tree.
fn csil_dec_list_orgs_request(csil_root: &CsilCborValue) -> Result<ListOrgsRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let page = match cbor_map_get(csil_root, "page") {
        Some(csil_field) => {
            let csil_decode = csil_dec_page;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(ListOrgsRequest { ctx, page })
}

/// Encode a ListOrgsRequest to canonical CSIL CBOR bytes.
pub fn encode_list_orgs_request(csil_v: &ListOrgsRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_orgs_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListOrgsRequest.
pub fn decode_list_orgs_request(csil_data: &[u8]) -> Result<ListOrgsRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_orgs_request(&csil_root)
}

/// Build the canonical CBOR value tree for a OrgPage.
fn csil_enc_org_page(csil_v: &OrgPage) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((
        cbor_text("orgs"),
        cbor_enc_array(&csil_v.orgs, csil_enc_org)?,
    ));
    if let Some(csil_inner) = &csil_v.next_cursor {
        csil_entries.push((cbor_text("next_cursor"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a OrgPage from a decoded CBOR value tree.
fn csil_dec_org_page(csil_root: &CsilCborValue) -> Result<OrgPage, CsilCborError> {
    cbor_check_record(csil_root)?;
    let orgs = {
        let csil_field = cbor_require(csil_root, "orgs")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_org);
        csil_decode(csil_field)?
    };
    let next_cursor = match cbor_map_get(csil_root, "next_cursor") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(OrgPage { orgs, next_cursor })
}

/// Encode a OrgPage to canonical CSIL CBOR bytes.
pub fn encode_org_page(csil_v: &OrgPage) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_org_page(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a OrgPage.
pub fn decode_org_page(csil_data: &[u8]) -> Result<OrgPage, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_org_page(&csil_root)
}

/// Build the canonical CBOR value tree for a UpdateOrgRequest.
fn csil_enc_update_org_request(csil_v: &UpdateOrgRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(6);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    if let Some(csil_inner) = &csil_v.display_name {
        csil_entries.push((cbor_text("display_name"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.github_owner {
        csil_entries.push((cbor_text("github_owner"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.default_merge_kinds {
        csil_entries.push((
            cbor_text("default_merge_kinds"),
            cbor_enc_array(csil_inner, |csil_elem| Ok(cbor_text(csil_elem)))?,
        ));
    }
    if let Some(csil_inner) = &csil_v.default_required_approvals {
        csil_entries.push((
            cbor_text("default_required_approvals"),
            cbor_uint(*csil_inner),
        ));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a UpdateOrgRequest from a decoded CBOR value tree.
fn csil_dec_update_org_request(
    csil_root: &CsilCborValue,
) -> Result<UpdateOrgRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let display_name = match cbor_map_get(csil_root, "display_name") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let github_owner = match cbor_map_get(csil_root, "github_owner") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let default_merge_kinds = match cbor_map_get(csil_root, "default_merge_kinds") {
        Some(csil_field) => {
            let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let default_required_approvals = match cbor_map_get(csil_root, "default_required_approvals") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(UpdateOrgRequest {
        ctx,
        org,
        display_name,
        github_owner,
        default_merge_kinds,
        default_required_approvals,
    })
}

/// Encode a UpdateOrgRequest to canonical CSIL CBOR bytes.
pub fn encode_update_org_request(csil_v: &UpdateOrgRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_update_org_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a UpdateOrgRequest.
pub fn decode_update_org_request(csil_data: &[u8]) -> Result<UpdateOrgRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_update_org_request(&csil_root)
}

/// Build the canonical CBOR value tree for a OrgMember.
fn csil_enc_org_member(csil_v: &OrgMember) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("role"), cbor_text(&csil_v.role)));
    csil_entries.push((cbor_text("identity"), csil_enc_identity(&csil_v.identity)?));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a OrgMember from a decoded CBOR value tree.
fn csil_dec_org_member(csil_root: &CsilCborValue) -> Result<OrgMember, CsilCborError> {
    cbor_check_record(csil_root)?;
    let identity = {
        let csil_field = cbor_require(csil_root, "identity")?;
        let csil_decode = csil_dec_identity;
        csil_decode(csil_field)?
    };
    let role = {
        let csil_field = cbor_require(csil_root, "role")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(OrgMember { identity, role })
}

/// Encode a OrgMember to canonical CSIL CBOR bytes.
pub fn encode_org_member(csil_v: &OrgMember) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_org_member(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a OrgMember.
pub fn decode_org_member(csil_data: &[u8]) -> Result<OrgMember, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_org_member(&csil_root)
}

/// Build the canonical CBOR value tree for a SetOrgMemberRequest.
fn csil_enc_set_org_member_request(
    csil_v: &SetOrgMemberRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    csil_entries.push((cbor_text("role"), cbor_text(&csil_v.role)));
    csil_entries.push((cbor_text("identity"), cbor_text(&csil_v.identity)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SetOrgMemberRequest from a decoded CBOR value tree.
fn csil_dec_set_org_member_request(
    csil_root: &CsilCborValue,
) -> Result<SetOrgMemberRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let identity = {
        let csil_field = cbor_require(csil_root, "identity")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let role = {
        let csil_field = cbor_require(csil_root, "role")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(SetOrgMemberRequest {
        ctx,
        org,
        identity,
        role,
    })
}

/// Encode a SetOrgMemberRequest to canonical CSIL CBOR bytes.
pub fn encode_set_org_member_request(
    csil_v: &SetOrgMemberRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_set_org_member_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SetOrgMemberRequest.
pub fn decode_set_org_member_request(
    csil_data: &[u8],
) -> Result<SetOrgMemberRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_set_org_member_request(&csil_root)
}

/// Build the canonical CBOR value tree for a RemoveOrgMemberRequest.
fn csil_enc_remove_org_member_request(
    csil_v: &RemoveOrgMemberRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    csil_entries.push((cbor_text("identity"), cbor_text(&csil_v.identity)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a RemoveOrgMemberRequest from a decoded CBOR value tree.
fn csil_dec_remove_org_member_request(
    csil_root: &CsilCborValue,
) -> Result<RemoveOrgMemberRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let identity = {
        let csil_field = cbor_require(csil_root, "identity")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(RemoveOrgMemberRequest { ctx, org, identity })
}

/// Encode a RemoveOrgMemberRequest to canonical CSIL CBOR bytes.
pub fn encode_remove_org_member_request(
    csil_v: &RemoveOrgMemberRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_remove_org_member_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a RemoveOrgMemberRequest.
pub fn decode_remove_org_member_request(
    csil_data: &[u8],
) -> Result<RemoveOrgMemberRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_remove_org_member_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ListOrgMembersRequest.
fn csil_enc_list_org_members_request(
    csil_v: &ListOrgMembersRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    if let Some(csil_inner) = &csil_v.page {
        csil_entries.push((cbor_text("page"), csil_enc_page(csil_inner)?));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListOrgMembersRequest from a decoded CBOR value tree.
fn csil_dec_list_org_members_request(
    csil_root: &CsilCborValue,
) -> Result<ListOrgMembersRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let page = match cbor_map_get(csil_root, "page") {
        Some(csil_field) => {
            let csil_decode = csil_dec_page;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(ListOrgMembersRequest { ctx, org, page })
}

/// Encode a ListOrgMembersRequest to canonical CSIL CBOR bytes.
pub fn encode_list_org_members_request(
    csil_v: &ListOrgMembersRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_org_members_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListOrgMembersRequest.
pub fn decode_list_org_members_request(
    csil_data: &[u8],
) -> Result<ListOrgMembersRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_org_members_request(&csil_root)
}

/// Build the canonical CBOR value tree for a OrgMemberPage.
fn csil_enc_org_member_page(csil_v: &OrgMemberPage) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((
        cbor_text("members"),
        cbor_enc_array(&csil_v.members, csil_enc_org_member)?,
    ));
    if let Some(csil_inner) = &csil_v.next_cursor {
        csil_entries.push((cbor_text("next_cursor"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a OrgMemberPage from a decoded CBOR value tree.
fn csil_dec_org_member_page(csil_root: &CsilCborValue) -> Result<OrgMemberPage, CsilCborError> {
    cbor_check_record(csil_root)?;
    let members = {
        let csil_field = cbor_require(csil_root, "members")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_org_member);
        csil_decode(csil_field)?
    };
    let next_cursor = match cbor_map_get(csil_root, "next_cursor") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(OrgMemberPage {
        members,
        next_cursor,
    })
}

/// Encode a OrgMemberPage to canonical CSIL CBOR bytes.
pub fn encode_org_member_page(csil_v: &OrgMemberPage) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_org_member_page(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a OrgMemberPage.
pub fn decode_org_member_page(csil_data: &[u8]) -> Result<OrgMemberPage, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_org_member_page(&csil_root)
}

/// Build the canonical CBOR value tree for a Team.
fn csil_enc_team(csil_v: &Team) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    csil_entries.push((
        cbor_text("members"),
        cbor_enc_array(&csil_v.members, csil_enc_identity)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Team from a decoded CBOR value tree.
fn csil_dec_team(csil_root: &CsilCborValue) -> Result<Team, CsilCborError> {
    cbor_check_record(csil_root)?;
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let members = {
        let csil_field = cbor_require(csil_root, "members")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_identity);
        csil_decode(csil_field)?
    };
    Ok(Team { org, name, members })
}

/// Encode a Team to canonical CSIL CBOR bytes.
pub fn encode_team(csil_v: &Team) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_team(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Team.
pub fn decode_team(csil_data: &[u8]) -> Result<Team, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_team(&csil_root)
}

/// Build the canonical CBOR value tree for a CreateTeamRequest.
fn csil_enc_create_team_request(
    csil_v: &CreateTeamRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a CreateTeamRequest from a decoded CBOR value tree.
fn csil_dec_create_team_request(
    csil_root: &CsilCborValue,
) -> Result<CreateTeamRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(CreateTeamRequest { ctx, org, name })
}

/// Encode a CreateTeamRequest to canonical CSIL CBOR bytes.
pub fn encode_create_team_request(csil_v: &CreateTeamRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_create_team_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a CreateTeamRequest.
pub fn decode_create_team_request(csil_data: &[u8]) -> Result<CreateTeamRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_create_team_request(&csil_root)
}

/// Build the canonical CBOR value tree for a TeamRef.
fn csil_enc_team_ref(csil_v: &TeamRef) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    csil_entries.push((cbor_text("team"), cbor_text(&csil_v.team)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a TeamRef from a decoded CBOR value tree.
fn csil_dec_team_ref(csil_root: &CsilCborValue) -> Result<TeamRef, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let team = {
        let csil_field = cbor_require(csil_root, "team")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(TeamRef { ctx, org, team })
}

/// Encode a TeamRef to canonical CSIL CBOR bytes.
pub fn encode_team_ref(csil_v: &TeamRef) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_team_ref(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a TeamRef.
pub fn decode_team_ref(csil_data: &[u8]) -> Result<TeamRef, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_team_ref(&csil_root)
}

/// Build the canonical CBOR value tree for a SetTeamMemberRequest.
fn csil_enc_set_team_member_request(
    csil_v: &SetTeamMemberRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    csil_entries.push((cbor_text("team"), cbor_text(&csil_v.team)));
    csil_entries.push((cbor_text("member"), cbor_bool(csil_v.member)));
    csil_entries.push((cbor_text("identity"), cbor_text(&csil_v.identity)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SetTeamMemberRequest from a decoded CBOR value tree.
fn csil_dec_set_team_member_request(
    csil_root: &CsilCborValue,
) -> Result<SetTeamMemberRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let team = {
        let csil_field = cbor_require(csil_root, "team")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let identity = {
        let csil_field = cbor_require(csil_root, "identity")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let member = {
        let csil_field = cbor_require(csil_root, "member")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    Ok(SetTeamMemberRequest {
        ctx,
        org,
        team,
        identity,
        member,
    })
}

/// Encode a SetTeamMemberRequest to canonical CSIL CBOR bytes.
pub fn encode_set_team_member_request(
    csil_v: &SetTeamMemberRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_set_team_member_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SetTeamMemberRequest.
pub fn decode_set_team_member_request(
    csil_data: &[u8],
) -> Result<SetTeamMemberRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_set_team_member_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ListTeamsResponse.
fn csil_enc_list_teams_response(
    csil_v: &ListTeamsResponse,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("teams"),
        cbor_enc_array(&csil_v.teams, csil_enc_team)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListTeamsResponse from a decoded CBOR value tree.
fn csil_dec_list_teams_response(
    csil_root: &CsilCborValue,
) -> Result<ListTeamsResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let teams = {
        let csil_field = cbor_require(csil_root, "teams")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_team);
        csil_decode(csil_field)?
    };
    Ok(ListTeamsResponse { teams })
}

/// Encode a ListTeamsResponse to canonical CSIL CBOR bytes.
pub fn encode_list_teams_response(csil_v: &ListTeamsResponse) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_teams_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListTeamsResponse.
pub fn decode_list_teams_response(csil_data: &[u8]) -> Result<ListTeamsResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_teams_response(&csil_root)
}

/// Build the canonical CBOR value tree for a Repo.
fn csil_enc_repo(csil_v: &Repo) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(16);
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    if let Some(csil_inner) = &csil_v.fork_of {
        csil_entries.push((cbor_text("fork_of"), csil_enc_repo_ref(csil_inner)?));
    }
    if let Some(csil_inner) = &csil_v.ssh_url {
        csil_entries.push((cbor_text("ssh_url"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("archived"), cbor_bool(csil_v.archived)));
    csil_entries.push((cbor_text("vcs_type"), cbor_text(&csil_v.vcs_type)));
    csil_entries.push((cbor_text("https_url"), cbor_text(&csil_v.https_url)));
    if let Some(csil_inner) = &csil_v.pushed_at {
        csil_entries.push((cbor_text("pushed_at"), cbor_int(*csil_inner)));
    }
    csil_entries.push((cbor_text("created_at"), cbor_int(csil_v.created_at)));
    csil_entries.push((cbor_text("visibility"), cbor_text(&csil_v.visibility)));
    if let Some(csil_inner) = &csil_v.description {
        csil_entries.push((cbor_text("description"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.viewer_role {
        csil_entries.push((cbor_text("viewer_role"), cbor_text(csil_inner)));
    }
    csil_entries.push((
        cbor_text("default_branch"),
        cbor_text(&csil_v.default_branch),
    ));
    csil_entries.push((
        cbor_text("mirror_enabled"),
        cbor_bool(csil_v.mirror_enabled),
    ));
    if let Some(csil_inner) = &csil_v.allowed_merge_kinds {
        csil_entries.push((
            cbor_text("allowed_merge_kinds"),
            cbor_enc_array(csil_inner, |csil_elem| Ok(cbor_text(csil_elem)))?,
        ));
    }
    if let Some(csil_inner) = &csil_v.pr_base_follows_branch {
        csil_entries.push((cbor_text("pr_base_follows_branch"), cbor_bool(*csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Repo from a decoded CBOR value tree.
fn csil_dec_repo(csil_root: &CsilCborValue) -> Result<Repo, CsilCborError> {
    cbor_check_record(csil_root)?;
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let vcs_type = {
        let csil_field = cbor_require(csil_root, "vcs_type")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let visibility = {
        let csil_field = cbor_require(csil_root, "visibility")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let default_branch = {
        let csil_field = cbor_require(csil_root, "default_branch")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let description = match cbor_map_get(csil_root, "description") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let fork_of = match cbor_map_get(csil_root, "fork_of") {
        Some(csil_field) => {
            let csil_decode = csil_dec_repo_ref;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let mirror_enabled = {
        let csil_field = cbor_require(csil_root, "mirror_enabled")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let archived = {
        let csil_field = cbor_require(csil_root, "archived")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let created_at = {
        let csil_field = cbor_require(csil_root, "created_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let pushed_at = match cbor_map_get(csil_root, "pushed_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let https_url = {
        let csil_field = cbor_require(csil_root, "https_url")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let ssh_url = match cbor_map_get(csil_root, "ssh_url") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let viewer_role = match cbor_map_get(csil_root, "viewer_role") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let pr_base_follows_branch = match cbor_map_get(csil_root, "pr_base_follows_branch") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let allowed_merge_kinds = match cbor_map_get(csil_root, "allowed_merge_kinds") {
        Some(csil_field) => {
            let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(Repo {
        org,
        name,
        vcs_type,
        visibility,
        default_branch,
        description,
        fork_of,
        mirror_enabled,
        archived,
        created_at,
        pushed_at,
        https_url,
        ssh_url,
        viewer_role,
        pr_base_follows_branch,
        allowed_merge_kinds,
    })
}

/// Encode a Repo to canonical CSIL CBOR bytes.
pub fn encode_repo(csil_v: &Repo) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_repo(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Repo.
pub fn decode_repo(csil_data: &[u8]) -> Result<Repo, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_repo(&csil_root)
}

/// Build the canonical CBOR value tree for a CreateRepoRequest.
fn csil_enc_create_repo_request(
    csil_v: &CreateRepoRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(8);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    if let Some(csil_inner) = &csil_v.vcs_type {
        csil_entries.push((cbor_text("vcs_type"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.visibility {
        csil_entries.push((cbor_text("visibility"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.description {
        csil_entries.push((cbor_text("description"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.default_branch {
        csil_entries.push((cbor_text("default_branch"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.sync_to_github {
        csil_entries.push((cbor_text("sync_to_github"), cbor_bool(*csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a CreateRepoRequest from a decoded CBOR value tree.
fn csil_dec_create_repo_request(
    csil_root: &CsilCborValue,
) -> Result<CreateRepoRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let vcs_type = match cbor_map_get(csil_root, "vcs_type") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let visibility = match cbor_map_get(csil_root, "visibility") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let default_branch = match cbor_map_get(csil_root, "default_branch") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let description = match cbor_map_get(csil_root, "description") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let sync_to_github = match cbor_map_get(csil_root, "sync_to_github") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(CreateRepoRequest {
        ctx,
        org,
        name,
        vcs_type,
        visibility,
        default_branch,
        description,
        sync_to_github,
    })
}

/// Encode a CreateRepoRequest to canonical CSIL CBOR bytes.
pub fn encode_create_repo_request(csil_v: &CreateRepoRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_create_repo_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a CreateRepoRequest.
pub fn decode_create_repo_request(csil_data: &[u8]) -> Result<CreateRepoRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_create_repo_request(&csil_root)
}

/// Build the canonical CBOR value tree for a GetRepoRequest.
fn csil_enc_get_repo_request(csil_v: &GetRepoRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a GetRepoRequest from a decoded CBOR value tree.
fn csil_dec_get_repo_request(csil_root: &CsilCborValue) -> Result<GetRepoRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    Ok(GetRepoRequest { ctx, repo })
}

/// Encode a GetRepoRequest to canonical CSIL CBOR bytes.
pub fn encode_get_repo_request(csil_v: &GetRepoRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_get_repo_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a GetRepoRequest.
pub fn decode_get_repo_request(csil_data: &[u8]) -> Result<GetRepoRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_get_repo_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ListReposRequest.
fn csil_enc_list_repos_request(csil_v: &ListReposRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.org {
        csil_entries.push((cbor_text("org"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.page {
        csil_entries.push((cbor_text("page"), csil_enc_page(csil_inner)?));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListReposRequest from a decoded CBOR value tree.
fn csil_dec_list_repos_request(
    csil_root: &CsilCborValue,
) -> Result<ListReposRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = match cbor_map_get(csil_root, "org") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let page = match cbor_map_get(csil_root, "page") {
        Some(csil_field) => {
            let csil_decode = csil_dec_page;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(ListReposRequest { ctx, org, page })
}

/// Encode a ListReposRequest to canonical CSIL CBOR bytes.
pub fn encode_list_repos_request(csil_v: &ListReposRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_repos_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListReposRequest.
pub fn decode_list_repos_request(csil_data: &[u8]) -> Result<ListReposRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_repos_request(&csil_root)
}

/// Build the canonical CBOR value tree for a RepoPage.
fn csil_enc_repo_page(csil_v: &RepoPage) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((
        cbor_text("repos"),
        cbor_enc_array(&csil_v.repos, csil_enc_repo)?,
    ));
    if let Some(csil_inner) = &csil_v.next_cursor {
        csil_entries.push((cbor_text("next_cursor"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a RepoPage from a decoded CBOR value tree.
fn csil_dec_repo_page(csil_root: &CsilCborValue) -> Result<RepoPage, CsilCborError> {
    cbor_check_record(csil_root)?;
    let repos = {
        let csil_field = cbor_require(csil_root, "repos")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_repo);
        csil_decode(csil_field)?
    };
    let next_cursor = match cbor_map_get(csil_root, "next_cursor") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(RepoPage { repos, next_cursor })
}

/// Encode a RepoPage to canonical CSIL CBOR bytes.
pub fn encode_repo_page(csil_v: &RepoPage) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_repo_page(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a RepoPage.
pub fn decode_repo_page(csil_data: &[u8]) -> Result<RepoPage, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_repo_page(&csil_root)
}

/// Build the canonical CBOR value tree for a UpdateRepoRequest.
fn csil_enc_update_repo_request(
    csil_v: &UpdateRepoRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(9);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    if let Some(csil_inner) = &csil_v.archived {
        csil_entries.push((cbor_text("archived"), cbor_bool(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.new_name {
        csil_entries.push((cbor_text("new_name"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.visibility {
        csil_entries.push((cbor_text("visibility"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.description {
        csil_entries.push((cbor_text("description"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.default_branch {
        csil_entries.push((cbor_text("default_branch"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.allowed_merge_kinds {
        csil_entries.push((
            cbor_text("allowed_merge_kinds"),
            cbor_enc_array(csil_inner, |csil_elem| Ok(cbor_text(csil_elem)))?,
        ));
    }
    if let Some(csil_inner) = &csil_v.pr_base_follows_branch {
        csil_entries.push((cbor_text("pr_base_follows_branch"), cbor_bool(*csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a UpdateRepoRequest from a decoded CBOR value tree.
fn csil_dec_update_repo_request(
    csil_root: &CsilCborValue,
) -> Result<UpdateRepoRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let description = match cbor_map_get(csil_root, "description") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let default_branch = match cbor_map_get(csil_root, "default_branch") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let visibility = match cbor_map_get(csil_root, "visibility") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let archived = match cbor_map_get(csil_root, "archived") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let new_name = match cbor_map_get(csil_root, "new_name") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let pr_base_follows_branch = match cbor_map_get(csil_root, "pr_base_follows_branch") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let allowed_merge_kinds = match cbor_map_get(csil_root, "allowed_merge_kinds") {
        Some(csil_field) => {
            let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(UpdateRepoRequest {
        ctx,
        repo,
        description,
        default_branch,
        visibility,
        archived,
        new_name,
        pr_base_follows_branch,
        allowed_merge_kinds,
    })
}

/// Encode a UpdateRepoRequest to canonical CSIL CBOR bytes.
pub fn encode_update_repo_request(csil_v: &UpdateRepoRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_update_repo_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a UpdateRepoRequest.
pub fn decode_update_repo_request(csil_data: &[u8]) -> Result<UpdateRepoRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_update_repo_request(&csil_root)
}

/// Build the canonical CBOR value tree for a DeleteRepoRequest.
fn csil_enc_delete_repo_request(
    csil_v: &DeleteRepoRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("confirm_name"), cbor_text(&csil_v.confirm_name)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a DeleteRepoRequest from a decoded CBOR value tree.
fn csil_dec_delete_repo_request(
    csil_root: &CsilCborValue,
) -> Result<DeleteRepoRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let confirm_name = {
        let csil_field = cbor_require(csil_root, "confirm_name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(DeleteRepoRequest {
        ctx,
        repo,
        confirm_name,
    })
}

/// Encode a DeleteRepoRequest to canonical CSIL CBOR bytes.
pub fn encode_delete_repo_request(csil_v: &DeleteRepoRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_delete_repo_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a DeleteRepoRequest.
pub fn decode_delete_repo_request(csil_data: &[u8]) -> Result<DeleteRepoRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_delete_repo_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ForkRequest.
fn csil_enc_fork_request(csil_v: &ForkRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    if let Some(csil_inner) = &csil_v.name {
        csil_entries.push((cbor_text("name"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("source"), csil_enc_repo_ref(&csil_v.source)?));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ForkRequest from a decoded CBOR value tree.
fn csil_dec_fork_request(csil_root: &CsilCborValue) -> Result<ForkRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let source = {
        let csil_field = cbor_require(csil_root, "source")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let name = match cbor_map_get(csil_root, "name") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(ForkRequest {
        ctx,
        source,
        org,
        name,
    })
}

/// Encode a ForkRequest to canonical CSIL CBOR bytes.
pub fn encode_fork_request(csil_v: &ForkRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_fork_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ForkRequest.
pub fn decode_fork_request(csil_data: &[u8]) -> Result<ForkRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_fork_request(&csil_root)
}

/// Build the canonical CBOR value tree for a RefInfo.
fn csil_enc_ref_info(csil_v: &RefInfo) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    if let Some(csil_inner) = &csil_v.peeled {
        csil_entries.push((cbor_text("peeled"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("target"), cbor_text(&csil_v.target)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a RefInfo from a decoded CBOR value tree.
fn csil_dec_ref_info(csil_root: &CsilCborValue) -> Result<RefInfo, CsilCborError> {
    cbor_check_record(csil_root)?;
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let target = {
        let csil_field = cbor_require(csil_root, "target")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let peeled = match cbor_map_get(csil_root, "peeled") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(RefInfo {
        name,
        target,
        peeled,
    })
}

/// Encode a RefInfo to canonical CSIL CBOR bytes.
pub fn encode_ref_info(csil_v: &RefInfo) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_ref_info(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a RefInfo.
pub fn decode_ref_info(csil_data: &[u8]) -> Result<RefInfo, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_ref_info(&csil_root)
}

/// Build the canonical CBOR value tree for a ListRefsRequest.
fn csil_enc_list_refs_request(csil_v: &ListRefsRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    if let Some(csil_inner) = &csil_v.prefix {
        csil_entries.push((cbor_text("prefix"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListRefsRequest from a decoded CBOR value tree.
fn csil_dec_list_refs_request(csil_root: &CsilCborValue) -> Result<ListRefsRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let prefix = match cbor_map_get(csil_root, "prefix") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(ListRefsRequest { ctx, repo, prefix })
}

/// Encode a ListRefsRequest to canonical CSIL CBOR bytes.
pub fn encode_list_refs_request(csil_v: &ListRefsRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_refs_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListRefsRequest.
pub fn decode_list_refs_request(csil_data: &[u8]) -> Result<ListRefsRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_refs_request(&csil_root)
}

/// Build the canonical CBOR value tree for a CaptureReport.
fn csil_enc_capture_report(csil_v: &CaptureReport) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("bytes"), cbor_uint(csil_v.bytes)));
    csil_entries.push((cbor_text("objects"), cbor_uint(csil_v.objects)));
    if let Some(csil_inner) = &csil_v.segment {
        csil_entries.push((cbor_text("segment"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("uploaded"), cbor_bool(csil_v.uploaded)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a CaptureReport from a decoded CBOR value tree.
fn csil_dec_capture_report(csil_root: &CsilCborValue) -> Result<CaptureReport, CsilCborError> {
    cbor_check_record(csil_root)?;
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let uploaded = {
        let csil_field = cbor_require(csil_root, "uploaded")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let objects = {
        let csil_field = cbor_require(csil_root, "objects")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let bytes = {
        let csil_field = cbor_require(csil_root, "bytes")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let segment = match cbor_map_get(csil_root, "segment") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(CaptureReport {
        repo,
        uploaded,
        objects,
        bytes,
        segment,
    })
}

/// Encode a CaptureReport to canonical CSIL CBOR bytes.
pub fn encode_capture_report(csil_v: &CaptureReport) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_capture_report(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a CaptureReport.
pub fn decode_capture_report(csil_data: &[u8]) -> Result<CaptureReport, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_capture_report(&csil_root)
}

/// Build the canonical CBOR value tree for a ListRefsResponse.
fn csil_enc_list_refs_response(csil_v: &ListRefsResponse) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((
        cbor_text("refs"),
        cbor_enc_array(&csil_v.refs, csil_enc_ref_info)?,
    ));
    csil_entries.push((cbor_text("refs_version"), cbor_uint(csil_v.refs_version)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListRefsResponse from a decoded CBOR value tree.
fn csil_dec_list_refs_response(
    csil_root: &CsilCborValue,
) -> Result<ListRefsResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let refs = {
        let csil_field = cbor_require(csil_root, "refs")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_ref_info);
        csil_decode(csil_field)?
    };
    let refs_version = {
        let csil_field = cbor_require(csil_root, "refs_version")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    Ok(ListRefsResponse { refs, refs_version })
}

/// Encode a ListRefsResponse to canonical CSIL CBOR bytes.
pub fn encode_list_refs_response(csil_v: &ListRefsResponse) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_refs_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListRefsResponse.
pub fn decode_list_refs_response(csil_data: &[u8]) -> Result<ListRefsResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_refs_response(&csil_root)
}

/// Build the canonical CBOR value tree for a UpdateRefRequest.
fn csil_enc_update_ref_request(csil_v: &UpdateRefRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    if let Some(csil_inner) = &csil_v.target {
        csil_entries.push((cbor_text("target"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.expected {
        csil_entries.push((cbor_text("expected"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a UpdateRefRequest from a decoded CBOR value tree.
fn csil_dec_update_ref_request(
    csil_root: &CsilCborValue,
) -> Result<UpdateRefRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let expected = match cbor_map_get(csil_root, "expected") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let target = match cbor_map_get(csil_root, "target") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(UpdateRefRequest {
        ctx,
        repo,
        name,
        expected,
        target,
    })
}

/// Encode a UpdateRefRequest to canonical CSIL CBOR bytes.
pub fn encode_update_ref_request(csil_v: &UpdateRefRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_update_ref_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a UpdateRefRequest.
pub fn decode_update_ref_request(csil_data: &[u8]) -> Result<UpdateRefRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_update_ref_request(&csil_root)
}

/// Build the canonical CBOR value tree for a Signature.
fn csil_enc_signature(csil_v: &Signature) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    if let Some(csil_inner) = &csil_v.signer {
        csil_entries.push((cbor_text("signer"), csil_enc_identity(csil_inner)?));
    }
    csil_entries.push((cbor_text("status"), cbor_text(&csil_v.status)));
    if let Some(csil_inner) = &csil_v.key_fingerprint {
        csil_entries.push((cbor_text("key_fingerprint"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Signature from a decoded CBOR value tree.
fn csil_dec_signature(csil_root: &CsilCborValue) -> Result<Signature, CsilCborError> {
    cbor_check_record(csil_root)?;
    let status = {
        let csil_field = cbor_require(csil_root, "status")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let signer = match cbor_map_get(csil_root, "signer") {
        Some(csil_field) => {
            let csil_decode = csil_dec_identity;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let key_fingerprint = match cbor_map_get(csil_root, "key_fingerprint") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(Signature {
        status,
        signer,
        key_fingerprint,
    })
}

/// Encode a Signature to canonical CSIL CBOR bytes.
pub fn encode_signature(csil_v: &Signature) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_signature(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Signature.
pub fn decode_signature(csil_data: &[u8]) -> Result<Signature, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_signature(&csil_root)
}

/// Build the canonical CBOR value tree for a Commit.
fn csil_enc_commit(csil_v: &Commit) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(11);
    csil_entries.push((cbor_text("id"), cbor_text(&csil_v.id)));
    csil_entries.push((cbor_text("tree"), cbor_text(&csil_v.tree)));
    csil_entries.push((cbor_text("message"), cbor_text(&csil_v.message)));
    csil_entries.push((
        cbor_text("parents"),
        cbor_enc_array(&csil_v.parents, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    csil_entries.push((
        cbor_text("signature"),
        csil_enc_signature(&csil_v.signature)?,
    ));
    csil_entries.push((cbor_text("author_name"), cbor_text(&csil_v.author_name)));
    csil_entries.push((cbor_text("authored_at"), cbor_int(csil_v.authored_at)));
    csil_entries.push((cbor_text("author_email"), cbor_text(&csil_v.author_email)));
    csil_entries.push((cbor_text("committed_at"), cbor_int(csil_v.committed_at)));
    csil_entries.push((
        cbor_text("committer_name"),
        cbor_text(&csil_v.committer_name),
    ));
    csil_entries.push((
        cbor_text("committer_email"),
        cbor_text(&csil_v.committer_email),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Commit from a decoded CBOR value tree.
fn csil_dec_commit(csil_root: &CsilCborValue) -> Result<Commit, CsilCborError> {
    cbor_check_record(csil_root)?;
    let id = {
        let csil_field = cbor_require(csil_root, "id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let parents = {
        let csil_field = cbor_require(csil_root, "parents")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let tree = {
        let csil_field = cbor_require(csil_root, "tree")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let author_name = {
        let csil_field = cbor_require(csil_root, "author_name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let author_email = {
        let csil_field = cbor_require(csil_root, "author_email")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let authored_at = {
        let csil_field = cbor_require(csil_root, "authored_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let committer_name = {
        let csil_field = cbor_require(csil_root, "committer_name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let committer_email = {
        let csil_field = cbor_require(csil_root, "committer_email")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let committed_at = {
        let csil_field = cbor_require(csil_root, "committed_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let message = {
        let csil_field = cbor_require(csil_root, "message")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let signature = {
        let csil_field = cbor_require(csil_root, "signature")?;
        let csil_decode = csil_dec_signature;
        csil_decode(csil_field)?
    };
    Ok(Commit {
        id,
        parents,
        tree,
        author_name,
        author_email,
        authored_at,
        committer_name,
        committer_email,
        committed_at,
        message,
        signature,
    })
}

/// Encode a Commit to canonical CSIL CBOR bytes.
pub fn encode_commit(csil_v: &Commit) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_commit(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Commit.
pub fn decode_commit(csil_data: &[u8]) -> Result<Commit, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_commit(&csil_root)
}

/// Build the canonical CBOR value tree for a LogRequest.
fn csil_enc_log_request(csil_v: &LogRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("rev"), cbor_text(&csil_v.rev)));
    if let Some(csil_inner) = &csil_v.page {
        csil_entries.push((cbor_text("page"), csil_enc_page(csil_inner)?));
    }
    if let Some(csil_inner) = &csil_v.path {
        csil_entries.push((cbor_text("path"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a LogRequest from a decoded CBOR value tree.
fn csil_dec_log_request(csil_root: &CsilCborValue) -> Result<LogRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let rev = {
        let csil_field = cbor_require(csil_root, "rev")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let path = match cbor_map_get(csil_root, "path") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let page = match cbor_map_get(csil_root, "page") {
        Some(csil_field) => {
            let csil_decode = csil_dec_page;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(LogRequest {
        ctx,
        repo,
        rev,
        path,
        page,
    })
}

/// Encode a LogRequest to canonical CSIL CBOR bytes.
pub fn encode_log_request(csil_v: &LogRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_log_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a LogRequest.
pub fn decode_log_request(csil_data: &[u8]) -> Result<LogRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_log_request(&csil_root)
}

/// Build the canonical CBOR value tree for a CommitPage.
fn csil_enc_commit_page(csil_v: &CommitPage) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((
        cbor_text("commits"),
        cbor_enc_array(&csil_v.commits, csil_enc_commit)?,
    ));
    if let Some(csil_inner) = &csil_v.next_cursor {
        csil_entries.push((cbor_text("next_cursor"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a CommitPage from a decoded CBOR value tree.
fn csil_dec_commit_page(csil_root: &CsilCborValue) -> Result<CommitPage, CsilCborError> {
    cbor_check_record(csil_root)?;
    let commits = {
        let csil_field = cbor_require(csil_root, "commits")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_commit);
        csil_decode(csil_field)?
    };
    let next_cursor = match cbor_map_get(csil_root, "next_cursor") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(CommitPage {
        commits,
        next_cursor,
    })
}

/// Encode a CommitPage to canonical CSIL CBOR bytes.
pub fn encode_commit_page(csil_v: &CommitPage) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_commit_page(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a CommitPage.
pub fn decode_commit_page(csil_data: &[u8]) -> Result<CommitPage, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_commit_page(&csil_root)
}

/// Build the canonical CBOR value tree for a GetCommitRequest.
fn csil_enc_get_commit_request(csil_v: &GetCommitRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("rev"), cbor_text(&csil_v.rev)));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a GetCommitRequest from a decoded CBOR value tree.
fn csil_dec_get_commit_request(
    csil_root: &CsilCborValue,
) -> Result<GetCommitRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let rev = {
        let csil_field = cbor_require(csil_root, "rev")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(GetCommitRequest { ctx, repo, rev })
}

/// Encode a GetCommitRequest to canonical CSIL CBOR bytes.
pub fn encode_get_commit_request(csil_v: &GetCommitRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_get_commit_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a GetCommitRequest.
pub fn decode_get_commit_request(csil_data: &[u8]) -> Result<GetCommitRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_get_commit_request(&csil_root)
}

/// Build the canonical CBOR value tree for a TreeEntry.
fn csil_enc_tree_entry(csil_v: &TreeEntry) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("id"), cbor_text(&csil_v.id)));
    csil_entries.push((cbor_text("kind"), cbor_text(&csil_v.kind)));
    csil_entries.push((cbor_text("mode"), cbor_uint(csil_v.mode)));
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    if let Some(csil_inner) = &csil_v.size {
        csil_entries.push((cbor_text("size"), cbor_uint(*csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a TreeEntry from a decoded CBOR value tree.
fn csil_dec_tree_entry(csil_root: &CsilCborValue) -> Result<TreeEntry, CsilCborError> {
    cbor_check_record(csil_root)?;
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let kind = {
        let csil_field = cbor_require(csil_root, "kind")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let id = {
        let csil_field = cbor_require(csil_root, "id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let mode = {
        let csil_field = cbor_require(csil_root, "mode")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let size = match cbor_map_get(csil_root, "size") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(TreeEntry {
        name,
        kind,
        id,
        mode,
        size,
    })
}

/// Encode a TreeEntry to canonical CSIL CBOR bytes.
pub fn encode_tree_entry(csil_v: &TreeEntry) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_tree_entry(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a TreeEntry.
pub fn decode_tree_entry(csil_data: &[u8]) -> Result<TreeEntry, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_tree_entry(&csil_root)
}

/// Build the canonical CBOR value tree for a TreeRequest.
fn csil_enc_tree_request(csil_v: &TreeRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("rev"), cbor_text(&csil_v.rev)));
    if let Some(csil_inner) = &csil_v.path {
        csil_entries.push((cbor_text("path"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a TreeRequest from a decoded CBOR value tree.
fn csil_dec_tree_request(csil_root: &CsilCborValue) -> Result<TreeRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let rev = {
        let csil_field = cbor_require(csil_root, "rev")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let path = match cbor_map_get(csil_root, "path") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(TreeRequest {
        ctx,
        repo,
        rev,
        path,
    })
}

/// Encode a TreeRequest to canonical CSIL CBOR bytes.
pub fn encode_tree_request(csil_v: &TreeRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_tree_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a TreeRequest.
pub fn decode_tree_request(csil_data: &[u8]) -> Result<TreeRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_tree_request(&csil_root)
}

/// Build the canonical CBOR value tree for a TreeResponse.
fn csil_enc_tree_response(csil_v: &TreeResponse) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("rev_id"), cbor_text(&csil_v.rev_id)));
    csil_entries.push((
        cbor_text("entries"),
        cbor_enc_array(&csil_v.entries, csil_enc_tree_entry)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a TreeResponse from a decoded CBOR value tree.
fn csil_dec_tree_response(csil_root: &CsilCborValue) -> Result<TreeResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let entries = {
        let csil_field = cbor_require(csil_root, "entries")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_tree_entry);
        csil_decode(csil_field)?
    };
    let rev_id = {
        let csil_field = cbor_require(csil_root, "rev_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(TreeResponse { entries, rev_id })
}

/// Encode a TreeResponse to canonical CSIL CBOR bytes.
pub fn encode_tree_response(csil_v: &TreeResponse) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_tree_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a TreeResponse.
pub fn decode_tree_response(csil_data: &[u8]) -> Result<TreeResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_tree_response(&csil_root)
}

/// Build the canonical CBOR value tree for a BlobRequest.
fn csil_enc_blob_request(csil_v: &BlobRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(6);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("rev"), cbor_text(&csil_v.rev)));
    csil_entries.push((cbor_text("path"), cbor_text(&csil_v.path)));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    if let Some(csil_inner) = &csil_v.limit {
        csil_entries.push((cbor_text("limit"), cbor_uint(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.offset {
        csil_entries.push((cbor_text("offset"), cbor_uint(*csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a BlobRequest from a decoded CBOR value tree.
fn csil_dec_blob_request(csil_root: &CsilCborValue) -> Result<BlobRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let rev = {
        let csil_field = cbor_require(csil_root, "rev")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let path = {
        let csil_field = cbor_require(csil_root, "path")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let offset = match cbor_map_get(csil_root, "offset") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let limit = match cbor_map_get(csil_root, "limit") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(BlobRequest {
        ctx,
        repo,
        rev,
        path,
        offset,
        limit,
    })
}

/// Encode a BlobRequest to canonical CSIL CBOR bytes.
pub fn encode_blob_request(csil_v: &BlobRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_blob_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a BlobRequest.
pub fn decode_blob_request(csil_data: &[u8]) -> Result<BlobRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_blob_request(&csil_root)
}

/// Build the canonical CBOR value tree for a BlobResponse.
fn csil_enc_blob_response(csil_v: &BlobResponse) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(6);
    csil_entries.push((cbor_text("id"), cbor_text(&csil_v.id)));
    csil_entries.push((cbor_text("size"), cbor_uint(csil_v.size)));
    csil_entries.push((cbor_text("binary"), cbor_bool(csil_v.binary)));
    csil_entries.push((cbor_text("offset"), cbor_uint(csil_v.offset)));
    csil_entries.push((cbor_text("content"), cbor_bytes(&csil_v.content)));
    csil_entries.push((cbor_text("truncated"), cbor_bool(csil_v.truncated)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a BlobResponse from a decoded CBOR value tree.
fn csil_dec_blob_response(csil_root: &CsilCborValue) -> Result<BlobResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let id = {
        let csil_field = cbor_require(csil_root, "id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let size = {
        let csil_field = cbor_require(csil_root, "size")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let offset = {
        let csil_field = cbor_require(csil_root, "offset")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let content = {
        let csil_field = cbor_require(csil_root, "content")?;
        let csil_decode = cbor_as_bytes;
        csil_decode(csil_field)?
    };
    let truncated = {
        let csil_field = cbor_require(csil_root, "truncated")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let binary = {
        let csil_field = cbor_require(csil_root, "binary")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    Ok(BlobResponse {
        id,
        size,
        offset,
        content,
        truncated,
        binary,
    })
}

/// Encode a BlobResponse to canonical CSIL CBOR bytes.
pub fn encode_blob_response(csil_v: &BlobResponse) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_blob_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a BlobResponse.
pub fn decode_blob_response(csil_data: &[u8]) -> Result<BlobResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_blob_response(&csil_root)
}

/// Build the canonical CBOR value tree for a DiffRequest.
fn csil_enc_diff_request(csil_v: &DiffRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(6);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("base"), cbor_text(&csil_v.base)));
    csil_entries.push((cbor_text("head"), cbor_text(&csil_v.head)));
    if let Some(csil_inner) = &csil_v.page {
        csil_entries.push((cbor_text("page"), csil_enc_page(csil_inner)?));
    }
    if let Some(csil_inner) = &csil_v.path {
        csil_entries.push((cbor_text("path"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a DiffRequest from a decoded CBOR value tree.
fn csil_dec_diff_request(csil_root: &CsilCborValue) -> Result<DiffRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let base = {
        let csil_field = cbor_require(csil_root, "base")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let head = {
        let csil_field = cbor_require(csil_root, "head")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let path = match cbor_map_get(csil_root, "path") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let page = match cbor_map_get(csil_root, "page") {
        Some(csil_field) => {
            let csil_decode = csil_dec_page;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(DiffRequest {
        ctx,
        repo,
        base,
        head,
        path,
        page,
    })
}

/// Encode a DiffRequest to canonical CSIL CBOR bytes.
pub fn encode_diff_request(csil_v: &DiffRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_diff_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a DiffRequest.
pub fn decode_diff_request(csil_data: &[u8]) -> Result<DiffRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_diff_request(&csil_root)
}

/// Build the canonical CBOR value tree for a FileDiff.
fn csil_enc_file_diff(csil_v: &FileDiff) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(6);
    if let Some(csil_inner) = &csil_v.patch {
        csil_entries.push((cbor_text("patch"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("status"), cbor_text(&csil_v.status)));
    if let Some(csil_inner) = &csil_v.new_path {
        csil_entries.push((cbor_text("new_path"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.old_path {
        csil_entries.push((cbor_text("old_path"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("additions"), cbor_uint(csil_v.additions)));
    csil_entries.push((cbor_text("deletions"), cbor_uint(csil_v.deletions)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a FileDiff from a decoded CBOR value tree.
fn csil_dec_file_diff(csil_root: &CsilCborValue) -> Result<FileDiff, CsilCborError> {
    cbor_check_record(csil_root)?;
    let status = {
        let csil_field = cbor_require(csil_root, "status")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let old_path = match cbor_map_get(csil_root, "old_path") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let new_path = match cbor_map_get(csil_root, "new_path") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let additions = {
        let csil_field = cbor_require(csil_root, "additions")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let deletions = {
        let csil_field = cbor_require(csil_root, "deletions")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let patch = match cbor_map_get(csil_root, "patch") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(FileDiff {
        status,
        old_path,
        new_path,
        additions,
        deletions,
        patch,
    })
}

/// Encode a FileDiff to canonical CSIL CBOR bytes.
pub fn encode_file_diff(csil_v: &FileDiff) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_file_diff(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a FileDiff.
pub fn decode_file_diff(csil_data: &[u8]) -> Result<FileDiff, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_file_diff(&csil_root)
}

/// Build the canonical CBOR value tree for a DiffResponse.
fn csil_enc_diff_response(csil_v: &DiffResponse) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((
        cbor_text("files"),
        cbor_enc_array(&csil_v.files, csil_enc_file_diff)?,
    ));
    if let Some(csil_inner) = &csil_v.next_cursor {
        csil_entries.push((cbor_text("next_cursor"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a DiffResponse from a decoded CBOR value tree.
fn csil_dec_diff_response(csil_root: &CsilCborValue) -> Result<DiffResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let files = {
        let csil_field = cbor_require(csil_root, "files")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_file_diff);
        csil_decode(csil_field)?
    };
    let next_cursor = match cbor_map_get(csil_root, "next_cursor") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(DiffResponse { files, next_cursor })
}

/// Encode a DiffResponse to canonical CSIL CBOR bytes.
pub fn encode_diff_response(csil_v: &DiffResponse) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_diff_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a DiffResponse.
pub fn decode_diff_response(csil_data: &[u8]) -> Result<DiffResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_diff_response(&csil_root)
}

/// Build the canonical CBOR value tree for a Grant.
fn csil_enc_grant(csil_v: &Grant) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("role"), cbor_text(&csil_v.role)));
    csil_entries.push((cbor_text("grantee"), cbor_text(&csil_v.grantee)));
    csil_entries.push((cbor_text("grantee_kind"), cbor_text(&csil_v.grantee_kind)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Grant from a decoded CBOR value tree.
fn csil_dec_grant(csil_root: &CsilCborValue) -> Result<Grant, CsilCborError> {
    cbor_check_record(csil_root)?;
    let grantee_kind = {
        let csil_field = cbor_require(csil_root, "grantee_kind")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let grantee = {
        let csil_field = cbor_require(csil_root, "grantee")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let role = {
        let csil_field = cbor_require(csil_root, "role")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(Grant {
        grantee_kind,
        grantee,
        role,
    })
}

/// Encode a Grant to canonical CSIL CBOR bytes.
pub fn encode_grant(csil_v: &Grant) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_grant(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Grant.
pub fn decode_grant(csil_data: &[u8]) -> Result<Grant, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_grant(&csil_root)
}

/// Build the canonical CBOR value tree for a SetGrantRequest.
fn csil_enc_set_grant_request(csil_v: &SetGrantRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("grant"), csil_enc_grant(&csil_v.grant)?));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SetGrantRequest from a decoded CBOR value tree.
fn csil_dec_set_grant_request(csil_root: &CsilCborValue) -> Result<SetGrantRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let grant = {
        let csil_field = cbor_require(csil_root, "grant")?;
        let csil_decode = csil_dec_grant;
        csil_decode(csil_field)?
    };
    Ok(SetGrantRequest { ctx, repo, grant })
}

/// Encode a SetGrantRequest to canonical CSIL CBOR bytes.
pub fn encode_set_grant_request(csil_v: &SetGrantRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_set_grant_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SetGrantRequest.
pub fn decode_set_grant_request(csil_data: &[u8]) -> Result<SetGrantRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_set_grant_request(&csil_root)
}

/// Build the canonical CBOR value tree for a RemoveGrantRequest.
fn csil_enc_remove_grant_request(
    csil_v: &RemoveGrantRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("grantee"), cbor_text(&csil_v.grantee)));
    csil_entries.push((cbor_text("grantee_kind"), cbor_text(&csil_v.grantee_kind)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a RemoveGrantRequest from a decoded CBOR value tree.
fn csil_dec_remove_grant_request(
    csil_root: &CsilCborValue,
) -> Result<RemoveGrantRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let grantee_kind = {
        let csil_field = cbor_require(csil_root, "grantee_kind")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let grantee = {
        let csil_field = cbor_require(csil_root, "grantee")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(RemoveGrantRequest {
        ctx,
        repo,
        grantee_kind,
        grantee,
    })
}

/// Encode a RemoveGrantRequest to canonical CSIL CBOR bytes.
pub fn encode_remove_grant_request(csil_v: &RemoveGrantRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_remove_grant_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a RemoveGrantRequest.
pub fn decode_remove_grant_request(csil_data: &[u8]) -> Result<RemoveGrantRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_remove_grant_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ListGrantsResponse.
fn csil_enc_list_grants_response(
    csil_v: &ListGrantsResponse,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("grants"),
        cbor_enc_array(&csil_v.grants, csil_enc_grant)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListGrantsResponse from a decoded CBOR value tree.
fn csil_dec_list_grants_response(
    csil_root: &CsilCborValue,
) -> Result<ListGrantsResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let grants = {
        let csil_field = cbor_require(csil_root, "grants")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_grant);
        csil_decode(csil_field)?
    };
    Ok(ListGrantsResponse { grants })
}

/// Encode a ListGrantsResponse to canonical CSIL CBOR bytes.
pub fn encode_list_grants_response(csil_v: &ListGrantsResponse) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_grants_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListGrantsResponse.
pub fn decode_list_grants_response(csil_data: &[u8]) -> Result<ListGrantsResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_grants_response(&csil_root)
}

/// Build the canonical CBOR value tree for a BranchProtection.
fn csil_enc_branch_protection(csil_v: &BranchProtection) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(17);
    csil_entries.push((cbor_text("ref_pattern"), cbor_text(&csil_v.ref_pattern)));
    csil_entries.push((cbor_text("allow_delete"), cbor_bool(csil_v.allow_delete)));
    csil_entries.push((cbor_text("dismiss_stale"), cbor_bool(csil_v.dismiss_stale)));
    if let Some(csil_inner) = &csil_v.merge_authority {
        csil_entries.push((cbor_text("merge_authority"), cbor_text(csil_inner)));
    }
    csil_entries.push((
        cbor_text("required_checks"),
        cbor_enc_array(&csil_v.required_checks, |csil_elem| {
            Ok(cbor_text(csil_elem))
        })?,
    ));
    csil_entries.push((
        cbor_text("allow_force_push"),
        cbor_bool(csil_v.allow_force_push),
    ));
    if let Some(csil_inner) = &csil_v.allowed_approvers {
        csil_entries.push((
            cbor_text("allowed_approvers"),
            cbor_enc_array(csil_inner, |csil_elem| Ok(cbor_text(csil_elem)))?,
        ));
    }
    if let Some(csil_inner) = &csil_v.override_accounts {
        csil_entries.push((
            cbor_text("override_accounts"),
            cbor_enc_array(csil_inner, |csil_elem| Ok(cbor_text(csil_elem)))?,
        ));
    }
    csil_entries.push((
        cbor_text("required_approvals"),
        cbor_uint(csil_v.required_approvals),
    ));
    if let Some(csil_inner) = &csil_v.allow_self_approval {
        csil_entries.push((cbor_text("allow_self_approval"), cbor_bool(*csil_inner)));
    }
    csil_entries.push((
        cbor_text("allowed_merge_kinds"),
        cbor_enc_array(&csil_v.allowed_merge_kinds, |csil_elem| {
            Ok(cbor_text(csil_elem))
        })?,
    ));
    if let Some(csil_inner) = &csil_v.require_pull_request {
        csil_entries.push((cbor_text("require_pull_request"), cbor_bool(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.require_base_approval {
        csil_entries.push((cbor_text("require_base_approval"), cbor_bool(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.block_changes_requested {
        csil_entries.push((cbor_text("block_changes_requested"), cbor_bool(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.allow_delegated_approval {
        csil_entries.push((
            cbor_text("allow_delegated_approval"),
            cbor_bool(*csil_inner),
        ));
    }
    if let Some(csil_inner) = &csil_v.required_check_reporters {
        csil_entries.push((
            cbor_text("required_check_reporters"),
            cbor_enc_array(csil_inner, |csil_elem| Ok(cbor_text(csil_elem)))?,
        ));
    }
    csil_entries.push((
        cbor_text("required_signature_level"),
        cbor_text(&csil_v.required_signature_level),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a BranchProtection from a decoded CBOR value tree.
fn csil_dec_branch_protection(
    csil_root: &CsilCborValue,
) -> Result<BranchProtection, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ref_pattern = {
        let csil_field = cbor_require(csil_root, "ref_pattern")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let required_approvals = {
        let csil_field = cbor_require(csil_root, "required_approvals")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let dismiss_stale = {
        let csil_field = cbor_require(csil_root, "dismiss_stale")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let required_signature_level = {
        let csil_field = cbor_require(csil_root, "required_signature_level")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let required_checks = {
        let csil_field = cbor_require(csil_root, "required_checks")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let allowed_merge_kinds = {
        let csil_field = cbor_require(csil_root, "allowed_merge_kinds")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let allow_force_push = {
        let csil_field = cbor_require(csil_root, "allow_force_push")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let allow_delete = {
        let csil_field = cbor_require(csil_root, "allow_delete")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let require_pull_request = match cbor_map_get(csil_root, "require_pull_request") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let merge_authority = match cbor_map_get(csil_root, "merge_authority") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let override_accounts = match cbor_map_get(csil_root, "override_accounts") {
        Some(csil_field) => {
            let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let allow_self_approval = match cbor_map_get(csil_root, "allow_self_approval") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let require_base_approval = match cbor_map_get(csil_root, "require_base_approval") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let allowed_approvers = match cbor_map_get(csil_root, "allowed_approvers") {
        Some(csil_field) => {
            let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let required_check_reporters = match cbor_map_get(csil_root, "required_check_reporters") {
        Some(csil_field) => {
            let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let allow_delegated_approval = match cbor_map_get(csil_root, "allow_delegated_approval") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let block_changes_requested = match cbor_map_get(csil_root, "block_changes_requested") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(BranchProtection {
        ref_pattern,
        required_approvals,
        dismiss_stale,
        required_signature_level,
        required_checks,
        allowed_merge_kinds,
        allow_force_push,
        allow_delete,
        require_pull_request,
        merge_authority,
        override_accounts,
        allow_self_approval,
        require_base_approval,
        allowed_approvers,
        required_check_reporters,
        allow_delegated_approval,
        block_changes_requested,
    })
}

/// Encode a BranchProtection to canonical CSIL CBOR bytes.
pub fn encode_branch_protection(csil_v: &BranchProtection) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_branch_protection(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a BranchProtection.
pub fn decode_branch_protection(csil_data: &[u8]) -> Result<BranchProtection, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_branch_protection(&csil_root)
}

/// Build the canonical CBOR value tree for a SetProtectionRequest.
fn csil_enc_set_protection_request(
    csil_v: &SetProtectionRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((
        cbor_text("protection"),
        csil_enc_branch_protection(&csil_v.protection)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SetProtectionRequest from a decoded CBOR value tree.
fn csil_dec_set_protection_request(
    csil_root: &CsilCborValue,
) -> Result<SetProtectionRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let protection = {
        let csil_field = cbor_require(csil_root, "protection")?;
        let csil_decode = csil_dec_branch_protection;
        csil_decode(csil_field)?
    };
    Ok(SetProtectionRequest {
        ctx,
        repo,
        protection,
    })
}

/// Encode a SetProtectionRequest to canonical CSIL CBOR bytes.
pub fn encode_set_protection_request(
    csil_v: &SetProtectionRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_set_protection_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SetProtectionRequest.
pub fn decode_set_protection_request(
    csil_data: &[u8],
) -> Result<SetProtectionRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_set_protection_request(&csil_root)
}

/// Build the canonical CBOR value tree for a RemoveProtectionRequest.
fn csil_enc_remove_protection_request(
    csil_v: &RemoveProtectionRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("ref_pattern"), cbor_text(&csil_v.ref_pattern)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a RemoveProtectionRequest from a decoded CBOR value tree.
fn csil_dec_remove_protection_request(
    csil_root: &CsilCborValue,
) -> Result<RemoveProtectionRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let ref_pattern = {
        let csil_field = cbor_require(csil_root, "ref_pattern")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(RemoveProtectionRequest {
        ctx,
        repo,
        ref_pattern,
    })
}

/// Encode a RemoveProtectionRequest to canonical CSIL CBOR bytes.
pub fn encode_remove_protection_request(
    csil_v: &RemoveProtectionRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_remove_protection_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a RemoveProtectionRequest.
pub fn decode_remove_protection_request(
    csil_data: &[u8],
) -> Result<RemoveProtectionRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_remove_protection_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ListProtectionsResponse.
fn csil_enc_list_protections_response(
    csil_v: &ListProtectionsResponse,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("protections"),
        cbor_enc_array(&csil_v.protections, csil_enc_branch_protection)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListProtectionsResponse from a decoded CBOR value tree.
fn csil_dec_list_protections_response(
    csil_root: &CsilCborValue,
) -> Result<ListProtectionsResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let protections = {
        let csil_field = cbor_require(csil_root, "protections")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_branch_protection);
        csil_decode(csil_field)?
    };
    Ok(ListProtectionsResponse { protections })
}

/// Encode a ListProtectionsResponse to canonical CSIL CBOR bytes.
pub fn encode_list_protections_response(
    csil_v: &ListProtectionsResponse,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_protections_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListProtectionsResponse.
pub fn decode_list_protections_response(
    csil_data: &[u8],
) -> Result<ListProtectionsResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_protections_response(&csil_root)
}

/// Build the canonical CBOR value tree for a GetRoleRequest.
fn csil_enc_get_role_request(csil_v: &GetRoleRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("identity"), cbor_text(&csil_v.identity)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a GetRoleRequest from a decoded CBOR value tree.
fn csil_dec_get_role_request(csil_root: &CsilCborValue) -> Result<GetRoleRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let identity = {
        let csil_field = cbor_require(csil_root, "identity")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(GetRoleRequest {
        ctx,
        repo,
        identity,
    })
}

/// Encode a GetRoleRequest to canonical CSIL CBOR bytes.
pub fn encode_get_role_request(csil_v: &GetRoleRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_get_role_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a GetRoleRequest.
pub fn decode_get_role_request(csil_data: &[u8]) -> Result<GetRoleRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_get_role_request(&csil_root)
}

/// Build the canonical CBOR value tree for a RepoRoleResponse.
fn csil_enc_repo_role_response(csil_v: &RepoRoleResponse) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    if let Some(csil_inner) = &csil_v.role {
        csil_entries.push((cbor_text("role"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("identity"), cbor_text(&csil_v.identity)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a RepoRoleResponse from a decoded CBOR value tree.
fn csil_dec_repo_role_response(
    csil_root: &CsilCborValue,
) -> Result<RepoRoleResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let identity = {
        let csil_field = cbor_require(csil_root, "identity")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let role = match cbor_map_get(csil_root, "role") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(RepoRoleResponse { identity, role })
}

/// Encode a RepoRoleResponse to canonical CSIL CBOR bytes.
pub fn encode_repo_role_response(csil_v: &RepoRoleResponse) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_repo_role_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a RepoRoleResponse.
pub fn decode_repo_role_response(csil_data: &[u8]) -> Result<RepoRoleResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_repo_role_response(&csil_root)
}

/// Build the canonical CBOR value tree for a Label.
fn csil_enc_label(csil_v: &Label) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("id"), cbor_text(&csil_v.id)));
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    csil_entries.push((cbor_text("color"), cbor_text(&csil_v.color)));
    if let Some(csil_inner) = &csil_v.description {
        csil_entries.push((cbor_text("description"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Label from a decoded CBOR value tree.
fn csil_dec_label(csil_root: &CsilCborValue) -> Result<Label, CsilCborError> {
    cbor_check_record(csil_root)?;
    let id = {
        let csil_field = cbor_require(csil_root, "id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let color = {
        let csil_field = cbor_require(csil_root, "color")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let description = match cbor_map_get(csil_root, "description") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(Label {
        id,
        name,
        color,
        description,
    })
}

/// Encode a Label to canonical CSIL CBOR bytes.
pub fn encode_label(csil_v: &Label) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_label(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Label.
pub fn decode_label(csil_data: &[u8]) -> Result<Label, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_label(&csil_root)
}

/// Build the canonical CBOR value tree for a LabelList.
fn csil_enc_label_list(csil_v: &LabelList) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("labels"),
        cbor_enc_array(&csil_v.labels, csil_enc_label)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a LabelList from a decoded CBOR value tree.
fn csil_dec_label_list(csil_root: &CsilCborValue) -> Result<LabelList, CsilCborError> {
    cbor_check_record(csil_root)?;
    let labels = {
        let csil_field = cbor_require(csil_root, "labels")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_label);
        csil_decode(csil_field)?
    };
    Ok(LabelList { labels })
}

/// Encode a LabelList to canonical CSIL CBOR bytes.
pub fn encode_label_list(csil_v: &LabelList) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_label_list(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a LabelList.
pub fn decode_label_list(csil_data: &[u8]) -> Result<LabelList, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_label_list(&csil_root)
}

/// Build the canonical CBOR value tree for a CreateLabelRequest.
fn csil_enc_create_label_request(
    csil_v: &CreateLabelRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    if let Some(csil_inner) = &csil_v.color {
        csil_entries.push((cbor_text("color"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.description {
        csil_entries.push((cbor_text("description"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a CreateLabelRequest from a decoded CBOR value tree.
fn csil_dec_create_label_request(
    csil_root: &CsilCborValue,
) -> Result<CreateLabelRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let color = match cbor_map_get(csil_root, "color") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let description = match cbor_map_get(csil_root, "description") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(CreateLabelRequest {
        ctx,
        repo,
        name,
        color,
        description,
    })
}

/// Encode a CreateLabelRequest to canonical CSIL CBOR bytes.
pub fn encode_create_label_request(csil_v: &CreateLabelRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_create_label_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a CreateLabelRequest.
pub fn decode_create_label_request(csil_data: &[u8]) -> Result<CreateLabelRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_create_label_request(&csil_root)
}

/// Build the canonical CBOR value tree for a UpdateLabelRequest.
fn csil_enc_update_label_request(
    csil_v: &UpdateLabelRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(6);
    csil_entries.push((cbor_text("id"), cbor_text(&csil_v.id)));
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.name {
        csil_entries.push((cbor_text("name"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    if let Some(csil_inner) = &csil_v.color {
        csil_entries.push((cbor_text("color"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.description {
        csil_entries.push((cbor_text("description"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a UpdateLabelRequest from a decoded CBOR value tree.
fn csil_dec_update_label_request(
    csil_root: &CsilCborValue,
) -> Result<UpdateLabelRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let id = {
        let csil_field = cbor_require(csil_root, "id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let name = match cbor_map_get(csil_root, "name") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let color = match cbor_map_get(csil_root, "color") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let description = match cbor_map_get(csil_root, "description") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(UpdateLabelRequest {
        ctx,
        repo,
        id,
        name,
        color,
        description,
    })
}

/// Encode a UpdateLabelRequest to canonical CSIL CBOR bytes.
pub fn encode_update_label_request(csil_v: &UpdateLabelRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_update_label_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a UpdateLabelRequest.
pub fn decode_update_label_request(csil_data: &[u8]) -> Result<UpdateLabelRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_update_label_request(&csil_root)
}

/// Build the canonical CBOR value tree for a LabelRef.
fn csil_enc_label_ref(csil_v: &LabelRef) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("id"), cbor_text(&csil_v.id)));
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a LabelRef from a decoded CBOR value tree.
fn csil_dec_label_ref(csil_root: &CsilCborValue) -> Result<LabelRef, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let id = {
        let csil_field = cbor_require(csil_root, "id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(LabelRef { ctx, repo, id })
}

/// Encode a LabelRef to canonical CSIL CBOR bytes.
pub fn encode_label_ref(csil_v: &LabelRef) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_label_ref(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a LabelRef.
pub fn decode_label_ref(csil_data: &[u8]) -> Result<LabelRef, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_label_ref(&csil_root)
}

/// Build the canonical CBOR value tree for a SetLabelsRequest.
fn csil_enc_set_labels_request(csil_v: &SetLabelsRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((
        cbor_text("labels"),
        cbor_enc_array(&csil_v.labels, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SetLabelsRequest from a decoded CBOR value tree.
fn csil_dec_set_labels_request(
    csil_root: &CsilCborValue,
) -> Result<SetLabelsRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let labels = {
        let csil_field = cbor_require(csil_root, "labels")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    Ok(SetLabelsRequest {
        ctx,
        repo,
        number,
        labels,
    })
}

/// Encode a SetLabelsRequest to canonical CSIL CBOR bytes.
pub fn encode_set_labels_request(csil_v: &SetLabelsRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_set_labels_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SetLabelsRequest.
pub fn decode_set_labels_request(csil_data: &[u8]) -> Result<SetLabelsRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_set_labels_request(&csil_root)
}

/// Build the canonical CBOR value tree for a SetAssigneesRequest.
fn csil_enc_set_assignees_request(
    csil_v: &SetAssigneesRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    csil_entries.push((
        cbor_text("assignees"),
        cbor_enc_array(&csil_v.assignees, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SetAssigneesRequest from a decoded CBOR value tree.
fn csil_dec_set_assignees_request(
    csil_root: &CsilCborValue,
) -> Result<SetAssigneesRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let assignees = {
        let csil_field = cbor_require(csil_root, "assignees")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    Ok(SetAssigneesRequest {
        ctx,
        repo,
        number,
        assignees,
    })
}

/// Encode a SetAssigneesRequest to canonical CSIL CBOR bytes.
pub fn encode_set_assignees_request(
    csil_v: &SetAssigneesRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_set_assignees_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SetAssigneesRequest.
pub fn decode_set_assignees_request(
    csil_data: &[u8],
) -> Result<SetAssigneesRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_set_assignees_request(&csil_root)
}

/// Build the canonical CBOR value tree for a Identities.
fn csil_enc_identities(csil_v: &Identities) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("identities"),
        cbor_enc_array(&csil_v.identities, csil_enc_identity)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Identities from a decoded CBOR value tree.
fn csil_dec_identities(csil_root: &CsilCborValue) -> Result<Identities, CsilCborError> {
    cbor_check_record(csil_root)?;
    let identities = {
        let csil_field = cbor_require(csil_root, "identities")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_identity);
        csil_decode(csil_field)?
    };
    Ok(Identities { identities })
}

/// Encode a Identities to canonical CSIL CBOR bytes.
pub fn encode_identities(csil_v: &Identities) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_identities(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Identities.
pub fn decode_identities(csil_data: &[u8]) -> Result<Identities, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_identities(&csil_root)
}

/// Build the canonical CBOR value tree for a Issue.
fn csil_enc_issue(csil_v: &Issue) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(15);
    if let Some(csil_inner) = &csil_v.body {
        csil_entries.push((cbor_text("body"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("state"), cbor_text(&csil_v.state)));
    csil_entries.push((cbor_text("title"), cbor_text(&csil_v.title)));
    csil_entries.push((cbor_text("author"), csil_enc_identity(&csil_v.author)?));
    csil_entries.push((
        cbor_text("labels"),
        cbor_enc_array(&csil_v.labels, csil_enc_label)?,
    ));
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    csil_entries.push((cbor_text("comments"), cbor_uint(csil_v.comments)));
    csil_entries.push((
        cbor_text("assignees"),
        cbor_enc_array(&csil_v.assignees, csil_enc_identity)?,
    ));
    if let Some(csil_inner) = &csil_v.closed_at {
        csil_entries.push((cbor_text("closed_at"), cbor_int(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.closed_by {
        csil_entries.push((cbor_text("closed_by"), csil_enc_identity(csil_inner)?));
    }
    csil_entries.push((cbor_text("created_at"), cbor_int(csil_v.created_at)));
    if let Some(csil_inner) = &csil_v.github_url {
        csil_entries.push((cbor_text("github_url"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("updated_at"), cbor_int(csil_v.updated_at)));
    if let Some(csil_inner) = &csil_v.github_number {
        csil_entries.push((cbor_text("github_number"), cbor_uint(*csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Issue from a decoded CBOR value tree.
fn csil_dec_issue(csil_root: &CsilCborValue) -> Result<Issue, CsilCborError> {
    cbor_check_record(csil_root)?;
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let title = {
        let csil_field = cbor_require(csil_root, "title")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let body = match cbor_map_get(csil_root, "body") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let author = {
        let csil_field = cbor_require(csil_root, "author")?;
        let csil_decode = csil_dec_identity;
        csil_decode(csil_field)?
    };
    let state = {
        let csil_field = cbor_require(csil_root, "state")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let labels = {
        let csil_field = cbor_require(csil_root, "labels")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_label);
        csil_decode(csil_field)?
    };
    let assignees = {
        let csil_field = cbor_require(csil_root, "assignees")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_identity);
        csil_decode(csil_field)?
    };
    let comments = {
        let csil_field = cbor_require(csil_root, "comments")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let created_at = {
        let csil_field = cbor_require(csil_root, "created_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let updated_at = {
        let csil_field = cbor_require(csil_root, "updated_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let closed_at = match cbor_map_get(csil_root, "closed_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let closed_by = match cbor_map_get(csil_root, "closed_by") {
        Some(csil_field) => {
            let csil_decode = csil_dec_identity;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let github_number = match cbor_map_get(csil_root, "github_number") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let github_url = match cbor_map_get(csil_root, "github_url") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(Issue {
        repo,
        number,
        title,
        body,
        author,
        state,
        labels,
        assignees,
        comments,
        created_at,
        updated_at,
        closed_at,
        closed_by,
        github_number,
        github_url,
    })
}

/// Encode a Issue to canonical CSIL CBOR bytes.
pub fn encode_issue(csil_v: &Issue) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_issue(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Issue.
pub fn decode_issue(csil_data: &[u8]) -> Result<Issue, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_issue(&csil_root)
}

/// Build the canonical CBOR value tree for a IssueRef.
fn csil_enc_issue_ref(csil_v: &IssueRef) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a IssueRef from a decoded CBOR value tree.
fn csil_dec_issue_ref(csil_root: &CsilCborValue) -> Result<IssueRef, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    Ok(IssueRef { ctx, repo, number })
}

/// Encode a IssueRef to canonical CSIL CBOR bytes.
pub fn encode_issue_ref(csil_v: &IssueRef) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_issue_ref(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a IssueRef.
pub fn decode_issue_ref(csil_data: &[u8]) -> Result<IssueRef, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_issue_ref(&csil_root)
}

/// Build the canonical CBOR value tree for a OpenIssueRequest.
fn csil_enc_open_issue_request(csil_v: &OpenIssueRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(6);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.body {
        csil_entries.push((cbor_text("body"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("title"), cbor_text(&csil_v.title)));
    if let Some(csil_inner) = &csil_v.labels {
        csil_entries.push((
            cbor_text("labels"),
            cbor_enc_array(csil_inner, |csil_elem| Ok(cbor_text(csil_elem)))?,
        ));
    }
    if let Some(csil_inner) = &csil_v.assignees {
        csil_entries.push((
            cbor_text("assignees"),
            cbor_enc_array(csil_inner, |csil_elem| Ok(cbor_text(csil_elem)))?,
        ));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a OpenIssueRequest from a decoded CBOR value tree.
fn csil_dec_open_issue_request(
    csil_root: &CsilCborValue,
) -> Result<OpenIssueRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let title = {
        let csil_field = cbor_require(csil_root, "title")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let body = match cbor_map_get(csil_root, "body") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let labels = match cbor_map_get(csil_root, "labels") {
        Some(csil_field) => {
            let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let assignees = match cbor_map_get(csil_root, "assignees") {
        Some(csil_field) => {
            let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(OpenIssueRequest {
        ctx,
        repo,
        title,
        body,
        labels,
        assignees,
    })
}

/// Encode a OpenIssueRequest to canonical CSIL CBOR bytes.
pub fn encode_open_issue_request(csil_v: &OpenIssueRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_open_issue_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a OpenIssueRequest.
pub fn decode_open_issue_request(csil_data: &[u8]) -> Result<OpenIssueRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_open_issue_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ListIssuesRequest.
fn csil_enc_list_issues_request(
    csil_v: &ListIssuesRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.page {
        csil_entries.push((cbor_text("page"), csil_enc_page(csil_inner)?));
    }
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    if let Some(csil_inner) = &csil_v.label {
        csil_entries.push((cbor_text("label"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.state {
        csil_entries.push((cbor_text("state"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListIssuesRequest from a decoded CBOR value tree.
fn csil_dec_list_issues_request(
    csil_root: &CsilCborValue,
) -> Result<ListIssuesRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let state = match cbor_map_get(csil_root, "state") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let label = match cbor_map_get(csil_root, "label") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let page = match cbor_map_get(csil_root, "page") {
        Some(csil_field) => {
            let csil_decode = csil_dec_page;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(ListIssuesRequest {
        ctx,
        repo,
        state,
        label,
        page,
    })
}

/// Encode a ListIssuesRequest to canonical CSIL CBOR bytes.
pub fn encode_list_issues_request(csil_v: &ListIssuesRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_issues_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListIssuesRequest.
pub fn decode_list_issues_request(csil_data: &[u8]) -> Result<ListIssuesRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_issues_request(&csil_root)
}

/// Build the canonical CBOR value tree for a IssuePage.
fn csil_enc_issue_page(csil_v: &IssuePage) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((
        cbor_text("issues"),
        cbor_enc_array(&csil_v.issues, csil_enc_issue)?,
    ));
    if let Some(csil_inner) = &csil_v.next_cursor {
        csil_entries.push((cbor_text("next_cursor"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a IssuePage from a decoded CBOR value tree.
fn csil_dec_issue_page(csil_root: &CsilCborValue) -> Result<IssuePage, CsilCborError> {
    cbor_check_record(csil_root)?;
    let issues = {
        let csil_field = cbor_require(csil_root, "issues")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_issue);
        csil_decode(csil_field)?
    };
    let next_cursor = match cbor_map_get(csil_root, "next_cursor") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(IssuePage {
        issues,
        next_cursor,
    })
}

/// Encode a IssuePage to canonical CSIL CBOR bytes.
pub fn encode_issue_page(csil_v: &IssuePage) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_issue_page(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a IssuePage.
pub fn decode_issue_page(csil_data: &[u8]) -> Result<IssuePage, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_issue_page(&csil_root)
}

/// Build the canonical CBOR value tree for a UpdateIssueRequest.
fn csil_enc_update_issue_request(
    csil_v: &UpdateIssueRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.body {
        csil_entries.push((cbor_text("body"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    if let Some(csil_inner) = &csil_v.title {
        csil_entries.push((cbor_text("title"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a UpdateIssueRequest from a decoded CBOR value tree.
fn csil_dec_update_issue_request(
    csil_root: &CsilCborValue,
) -> Result<UpdateIssueRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let title = match cbor_map_get(csil_root, "title") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let body = match cbor_map_get(csil_root, "body") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(UpdateIssueRequest {
        ctx,
        repo,
        number,
        title,
        body,
    })
}

/// Encode a UpdateIssueRequest to canonical CSIL CBOR bytes.
pub fn encode_update_issue_request(csil_v: &UpdateIssueRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_update_issue_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a UpdateIssueRequest.
pub fn decode_update_issue_request(csil_data: &[u8]) -> Result<UpdateIssueRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_update_issue_request(&csil_root)
}

/// Build the canonical CBOR value tree for a IssueCommentRequest.
fn csil_enc_issue_comment_request(
    csil_v: &IssueCommentRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("body"), cbor_text(&csil_v.body)));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a IssueCommentRequest from a decoded CBOR value tree.
fn csil_dec_issue_comment_request(
    csil_root: &CsilCborValue,
) -> Result<IssueCommentRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let body = {
        let csil_field = cbor_require(csil_root, "body")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(IssueCommentRequest {
        ctx,
        repo,
        number,
        body,
    })
}

/// Encode a IssueCommentRequest to canonical CSIL CBOR bytes.
pub fn encode_issue_comment_request(
    csil_v: &IssueCommentRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_issue_comment_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a IssueCommentRequest.
pub fn decode_issue_comment_request(
    csil_data: &[u8],
) -> Result<IssueCommentRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_issue_comment_request(&csil_root)
}

/// Build the canonical CBOR value tree for a PrHead.
fn csil_enc_pr_head(csil_v: &PrHead) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("ref"), cbor_text(&csil_v.r#ref)));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a PrHead from a decoded CBOR value tree.
fn csil_dec_pr_head(csil_root: &CsilCborValue) -> Result<PrHead, CsilCborError> {
    cbor_check_record(csil_root)?;
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let r#ref = {
        let csil_field = cbor_require(csil_root, "ref")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(PrHead { repo, r#ref })
}

/// Encode a PrHead to canonical CSIL CBOR bytes.
pub fn encode_pr_head(csil_v: &PrHead) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_pr_head(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a PrHead.
pub fn decode_pr_head(csil_data: &[u8]) -> Result<PrHead, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_pr_head(&csil_root)
}

/// Build the canonical CBOR value tree for a PullRequest.
fn csil_enc_pull_request(csil_v: &PullRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(26);
    if let Some(csil_inner) = &csil_v.body {
        csil_entries.push((cbor_text("body"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("head"), csil_enc_pr_head(&csil_v.head)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    if let Some(csil_inner) = &csil_v.draft {
        csil_entries.push((cbor_text("draft"), cbor_bool(*csil_inner)));
    }
    csil_entries.push((cbor_text("state"), cbor_text(&csil_v.state)));
    csil_entries.push((cbor_text("title"), cbor_text(&csil_v.title)));
    csil_entries.push((cbor_text("author"), csil_enc_identity(&csil_v.author)?));
    if let Some(csil_inner) = &csil_v.labels {
        csil_entries.push((
            cbor_text("labels"),
            cbor_enc_array(csil_inner, csil_enc_label)?,
        ));
    }
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    csil_entries.push((cbor_text("base_ref"), cbor_text(&csil_v.base_ref)));
    csil_entries.push((cbor_text("base_sha"), cbor_text(&csil_v.base_sha)));
    csil_entries.push((cbor_text("head_sha"), cbor_text(&csil_v.head_sha)));
    if let Some(csil_inner) = &csil_v.assignees {
        csil_entries.push((
            cbor_text("assignees"),
            cbor_enc_array(csil_inner, csil_enc_identity)?,
        ));
    }
    if let Some(csil_inner) = &csil_v.closed_at {
        csil_entries.push((cbor_text("closed_at"), cbor_int(*csil_inner)));
    }
    csil_entries.push((cbor_text("mergeable"), cbor_text(&csil_v.mergeable)));
    if let Some(csil_inner) = &csil_v.merged_by {
        csil_entries.push((cbor_text("merged_by"), csil_enc_identity(csil_inner)?));
    }
    csil_entries.push((cbor_text("created_at"), cbor_int(csil_v.created_at)));
    if let Some(csil_inner) = &csil_v.github_url {
        csil_entries.push((cbor_text("github_url"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.merge_kind {
        csil_entries.push((cbor_text("merge_kind"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.sync_error {
        csil_entries.push((cbor_text("sync_error"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("updated_at"), cbor_int(csil_v.updated_at)));
    if let Some(csil_inner) = &csil_v.github_number {
        csil_entries.push((cbor_text("github_number"), cbor_uint(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.merged_commit {
        csil_entries.push((cbor_text("merged_commit"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.merge_base_sha {
        csil_entries.push((cbor_text("merge_base_sha"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.allowed_merge_kinds {
        csil_entries.push((
            cbor_text("allowed_merge_kinds"),
            cbor_enc_array(csil_inner, |csil_elem| Ok(cbor_text(csil_elem)))?,
        ));
    }
    if let Some(csil_inner) = &csil_v.requested_reviewers {
        csil_entries.push((
            cbor_text("requested_reviewers"),
            cbor_enc_array(csil_inner, csil_enc_identity)?,
        ));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a PullRequest from a decoded CBOR value tree.
fn csil_dec_pull_request(csil_root: &CsilCborValue) -> Result<PullRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let title = {
        let csil_field = cbor_require(csil_root, "title")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let body = match cbor_map_get(csil_root, "body") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let author = {
        let csil_field = cbor_require(csil_root, "author")?;
        let csil_decode = csil_dec_identity;
        csil_decode(csil_field)?
    };
    let state = {
        let csil_field = cbor_require(csil_root, "state")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let base_ref = {
        let csil_field = cbor_require(csil_root, "base_ref")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let head = {
        let csil_field = cbor_require(csil_root, "head")?;
        let csil_decode = csil_dec_pr_head;
        csil_decode(csil_field)?
    };
    let base_sha = {
        let csil_field = cbor_require(csil_root, "base_sha")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let head_sha = {
        let csil_field = cbor_require(csil_root, "head_sha")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let merge_base_sha = match cbor_map_get(csil_root, "merge_base_sha") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let mergeable = {
        let csil_field = cbor_require(csil_root, "mergeable")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let merge_kind = match cbor_map_get(csil_root, "merge_kind") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let merged_commit = match cbor_map_get(csil_root, "merged_commit") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let merged_by = match cbor_map_get(csil_root, "merged_by") {
        Some(csil_field) => {
            let csil_decode = csil_dec_identity;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let created_at = {
        let csil_field = cbor_require(csil_root, "created_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let updated_at = {
        let csil_field = cbor_require(csil_root, "updated_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let closed_at = match cbor_map_get(csil_root, "closed_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let github_number = match cbor_map_get(csil_root, "github_number") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let github_url = match cbor_map_get(csil_root, "github_url") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let draft = match cbor_map_get(csil_root, "draft") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let labels = match cbor_map_get(csil_root, "labels") {
        Some(csil_field) => {
            let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_label);
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let assignees = match cbor_map_get(csil_root, "assignees") {
        Some(csil_field) => {
            let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_identity);
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let requested_reviewers = match cbor_map_get(csil_root, "requested_reviewers") {
        Some(csil_field) => {
            let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_identity);
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let allowed_merge_kinds = match cbor_map_get(csil_root, "allowed_merge_kinds") {
        Some(csil_field) => {
            let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let sync_error = match cbor_map_get(csil_root, "sync_error") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(PullRequest {
        repo,
        number,
        title,
        body,
        author,
        state,
        base_ref,
        head,
        base_sha,
        head_sha,
        merge_base_sha,
        mergeable,
        merge_kind,
        merged_commit,
        merged_by,
        created_at,
        updated_at,
        closed_at,
        github_number,
        github_url,
        draft,
        labels,
        assignees,
        requested_reviewers,
        allowed_merge_kinds,
        sync_error,
    })
}

/// Encode a PullRequest to canonical CSIL CBOR bytes.
pub fn encode_pull_request(csil_v: &PullRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_pull_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a PullRequest.
pub fn decode_pull_request(csil_data: &[u8]) -> Result<PullRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_pull_request(&csil_root)
}

/// Build the canonical CBOR value tree for a PrRef.
fn csil_enc_pr_ref(csil_v: &PrRef) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a PrRef from a decoded CBOR value tree.
fn csil_dec_pr_ref(csil_root: &CsilCborValue) -> Result<PrRef, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    Ok(PrRef { ctx, repo, number })
}

/// Encode a PrRef to canonical CSIL CBOR bytes.
pub fn encode_pr_ref(csil_v: &PrRef) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_pr_ref(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a PrRef.
pub fn decode_pr_ref(csil_data: &[u8]) -> Result<PrRef, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_pr_ref(&csil_root)
}

/// Build the canonical CBOR value tree for a SetDraftRequest.
fn csil_enc_set_draft_request(csil_v: &SetDraftRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("draft"), cbor_bool(csil_v.draft)));
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SetDraftRequest from a decoded CBOR value tree.
fn csil_dec_set_draft_request(csil_root: &CsilCborValue) -> Result<SetDraftRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let draft = {
        let csil_field = cbor_require(csil_root, "draft")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    Ok(SetDraftRequest {
        ctx,
        repo,
        number,
        draft,
    })
}

/// Encode a SetDraftRequest to canonical CSIL CBOR bytes.
pub fn encode_set_draft_request(csil_v: &SetDraftRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_set_draft_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SetDraftRequest.
pub fn decode_set_draft_request(csil_data: &[u8]) -> Result<SetDraftRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_set_draft_request(&csil_root)
}

/// Build the canonical CBOR value tree for a RequestReviewersRequest.
fn csil_enc_request_reviewers_request(
    csil_v: &RequestReviewersRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    csil_entries.push((
        cbor_text("reviewers"),
        cbor_enc_array(&csil_v.reviewers, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a RequestReviewersRequest from a decoded CBOR value tree.
fn csil_dec_request_reviewers_request(
    csil_root: &CsilCborValue,
) -> Result<RequestReviewersRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let reviewers = {
        let csil_field = cbor_require(csil_root, "reviewers")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    Ok(RequestReviewersRequest {
        ctx,
        repo,
        number,
        reviewers,
    })
}

/// Encode a RequestReviewersRequest to canonical CSIL CBOR bytes.
pub fn encode_request_reviewers_request(
    csil_v: &RequestReviewersRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_request_reviewers_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a RequestReviewersRequest.
pub fn decode_request_reviewers_request(
    csil_data: &[u8],
) -> Result<RequestReviewersRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_request_reviewers_request(&csil_root)
}

/// Build the canonical CBOR value tree for a OpenPrRequest.
fn csil_enc_open_pr_request(csil_v: &OpenPrRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(7);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.body {
        csil_entries.push((cbor_text("body"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("head"), csil_enc_pr_head(&csil_v.head)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    if let Some(csil_inner) = &csil_v.draft {
        csil_entries.push((cbor_text("draft"), cbor_bool(*csil_inner)));
    }
    csil_entries.push((cbor_text("title"), cbor_text(&csil_v.title)));
    csil_entries.push((cbor_text("base_ref"), cbor_text(&csil_v.base_ref)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a OpenPrRequest from a decoded CBOR value tree.
fn csil_dec_open_pr_request(csil_root: &CsilCborValue) -> Result<OpenPrRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let title = {
        let csil_field = cbor_require(csil_root, "title")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let body = match cbor_map_get(csil_root, "body") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let base_ref = {
        let csil_field = cbor_require(csil_root, "base_ref")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let head = {
        let csil_field = cbor_require(csil_root, "head")?;
        let csil_decode = csil_dec_pr_head;
        csil_decode(csil_field)?
    };
    let draft = match cbor_map_get(csil_root, "draft") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(OpenPrRequest {
        ctx,
        repo,
        title,
        body,
        base_ref,
        head,
        draft,
    })
}

/// Encode a OpenPrRequest to canonical CSIL CBOR bytes.
pub fn encode_open_pr_request(csil_v: &OpenPrRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_open_pr_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a OpenPrRequest.
pub fn decode_open_pr_request(csil_data: &[u8]) -> Result<OpenPrRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_open_pr_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ListPrRequest.
fn csil_enc_list_pr_request(csil_v: &ListPrRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.page {
        csil_entries.push((cbor_text("page"), csil_enc_page(csil_inner)?));
    }
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    if let Some(csil_inner) = &csil_v.state {
        csil_entries.push((cbor_text("state"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListPrRequest from a decoded CBOR value tree.
fn csil_dec_list_pr_request(csil_root: &CsilCborValue) -> Result<ListPrRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let state = match cbor_map_get(csil_root, "state") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let page = match cbor_map_get(csil_root, "page") {
        Some(csil_field) => {
            let csil_decode = csil_dec_page;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(ListPrRequest {
        ctx,
        repo,
        state,
        page,
    })
}

/// Encode a ListPrRequest to canonical CSIL CBOR bytes.
pub fn encode_list_pr_request(csil_v: &ListPrRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_pr_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListPrRequest.
pub fn decode_list_pr_request(csil_data: &[u8]) -> Result<ListPrRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_pr_request(&csil_root)
}

/// Build the canonical CBOR value tree for a PrPage.
fn csil_enc_pr_page(csil_v: &PrPage) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    if let Some(csil_inner) = &csil_v.next_cursor {
        csil_entries.push((cbor_text("next_cursor"), cbor_text(csil_inner)));
    }
    csil_entries.push((
        cbor_text("pull_requests"),
        cbor_enc_array(&csil_v.pull_requests, csil_enc_pull_request)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a PrPage from a decoded CBOR value tree.
fn csil_dec_pr_page(csil_root: &CsilCborValue) -> Result<PrPage, CsilCborError> {
    cbor_check_record(csil_root)?;
    let pull_requests = {
        let csil_field = cbor_require(csil_root, "pull_requests")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_pull_request);
        csil_decode(csil_field)?
    };
    let next_cursor = match cbor_map_get(csil_root, "next_cursor") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(PrPage {
        pull_requests,
        next_cursor,
    })
}

/// Encode a PrPage to canonical CSIL CBOR bytes.
pub fn encode_pr_page(csil_v: &PrPage) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_pr_page(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a PrPage.
pub fn decode_pr_page(csil_data: &[u8]) -> Result<PrPage, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_pr_page(&csil_root)
}

/// Build the canonical CBOR value tree for a Review.
fn csil_enc_review(csil_v: &Review) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(10);
    if let Some(csil_inner) = &csil_v.id {
        csil_entries.push((cbor_text("id"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.body {
        csil_entries.push((cbor_text("body"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("state"), cbor_text(&csil_v.state)));
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    if let Some(csil_inner) = &csil_v.base_sha {
        csil_entries.push((cbor_text("base_sha"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("head_sha"), cbor_text(&csil_v.head_sha)));
    csil_entries.push((cbor_text("reviewer"), csil_enc_identity(&csil_v.reviewer)?));
    csil_entries.push((cbor_text("created_at"), cbor_int(csil_v.created_at)));
    if let Some(csil_inner) = &csil_v.invalidated {
        csil_entries.push((cbor_text("invalidated"), cbor_bool(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.approval_scope {
        csil_entries.push((cbor_text("approval_scope"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Review from a decoded CBOR value tree.
fn csil_dec_review(csil_root: &CsilCborValue) -> Result<Review, CsilCborError> {
    cbor_check_record(csil_root)?;
    let id = match cbor_map_get(csil_root, "id") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let invalidated = match cbor_map_get(csil_root, "invalidated") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let base_sha = match cbor_map_get(csil_root, "base_sha") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let approval_scope = match cbor_map_get(csil_root, "approval_scope") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let reviewer = {
        let csil_field = cbor_require(csil_root, "reviewer")?;
        let csil_decode = csil_dec_identity;
        csil_decode(csil_field)?
    };
    let state = {
        let csil_field = cbor_require(csil_root, "state")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let head_sha = {
        let csil_field = cbor_require(csil_root, "head_sha")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let body = match cbor_map_get(csil_root, "body") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let created_at = {
        let csil_field = cbor_require(csil_root, "created_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    Ok(Review {
        id,
        invalidated,
        base_sha,
        approval_scope,
        number,
        reviewer,
        state,
        head_sha,
        body,
        created_at,
    })
}

/// Encode a Review to canonical CSIL CBOR bytes.
pub fn encode_review(csil_v: &Review) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_review(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Review.
pub fn decode_review(csil_data: &[u8]) -> Result<Review, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_review(&csil_root)
}

/// Build the canonical CBOR value tree for a ReviewRequest.
fn csil_enc_review_request(csil_v: &ReviewRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(8);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.body {
        csil_entries.push((cbor_text("body"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("state"), cbor_text(&csil_v.state)));
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    if let Some(csil_inner) = &csil_v.base_sha {
        csil_entries.push((cbor_text("base_sha"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("head_sha"), cbor_text(&csil_v.head_sha)));
    if let Some(csil_inner) = &csil_v.approval_scope {
        csil_entries.push((cbor_text("approval_scope"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ReviewRequest from a decoded CBOR value tree.
fn csil_dec_review_request(csil_root: &CsilCborValue) -> Result<ReviewRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let state = {
        let csil_field = cbor_require(csil_root, "state")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let body = match cbor_map_get(csil_root, "body") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let head_sha = {
        let csil_field = cbor_require(csil_root, "head_sha")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let base_sha = match cbor_map_get(csil_root, "base_sha") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let approval_scope = match cbor_map_get(csil_root, "approval_scope") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(ReviewRequest {
        ctx,
        repo,
        number,
        state,
        body,
        head_sha,
        base_sha,
        approval_scope,
    })
}

/// Encode a ReviewRequest to canonical CSIL CBOR bytes.
pub fn encode_review_request(csil_v: &ReviewRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_review_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ReviewRequest.
pub fn decode_review_request(csil_data: &[u8]) -> Result<ReviewRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_review_request(&csil_root)
}

/// Build the canonical CBOR value tree for a Comment.
fn csil_enc_comment(csil_v: &Comment) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(9);
    csil_entries.push((cbor_text("id"), cbor_text(&csil_v.id)));
    csil_entries.push((cbor_text("body"), cbor_text(&csil_v.body)));
    if let Some(csil_inner) = &csil_v.line {
        csil_entries.push((cbor_text("line"), cbor_uint(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.path {
        csil_entries.push((cbor_text("path"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("author"), csil_enc_identity(&csil_v.author)?));
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    if let Some(csil_inner) = &csil_v.edited_at {
        csil_entries.push((cbor_text("edited_at"), cbor_int(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.commit_sha {
        csil_entries.push((cbor_text("commit_sha"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("created_at"), cbor_int(csil_v.created_at)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Comment from a decoded CBOR value tree.
fn csil_dec_comment(csil_root: &CsilCborValue) -> Result<Comment, CsilCborError> {
    cbor_check_record(csil_root)?;
    let id = {
        let csil_field = cbor_require(csil_root, "id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let author = {
        let csil_field = cbor_require(csil_root, "author")?;
        let csil_decode = csil_dec_identity;
        csil_decode(csil_field)?
    };
    let body = {
        let csil_field = cbor_require(csil_root, "body")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let path = match cbor_map_get(csil_root, "path") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let line = match cbor_map_get(csil_root, "line") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let commit_sha = match cbor_map_get(csil_root, "commit_sha") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let created_at = {
        let csil_field = cbor_require(csil_root, "created_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let edited_at = match cbor_map_get(csil_root, "edited_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(Comment {
        id,
        number,
        author,
        body,
        path,
        line,
        commit_sha,
        created_at,
        edited_at,
    })
}

/// Encode a Comment to canonical CSIL CBOR bytes.
pub fn encode_comment(csil_v: &Comment) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_comment(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Comment.
pub fn decode_comment(csil_data: &[u8]) -> Result<Comment, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_comment(&csil_root)
}

/// Build the canonical CBOR value tree for a CommentRequest.
fn csil_enc_comment_request(csil_v: &CommentRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(7);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("body"), cbor_text(&csil_v.body)));
    if let Some(csil_inner) = &csil_v.line {
        csil_entries.push((cbor_text("line"), cbor_uint(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.path {
        csil_entries.push((cbor_text("path"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    if let Some(csil_inner) = &csil_v.commit_sha {
        csil_entries.push((cbor_text("commit_sha"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a CommentRequest from a decoded CBOR value tree.
fn csil_dec_comment_request(csil_root: &CsilCborValue) -> Result<CommentRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let body = {
        let csil_field = cbor_require(csil_root, "body")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let path = match cbor_map_get(csil_root, "path") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let line = match cbor_map_get(csil_root, "line") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let commit_sha = match cbor_map_get(csil_root, "commit_sha") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(CommentRequest {
        ctx,
        repo,
        number,
        body,
        path,
        line,
        commit_sha,
    })
}

/// Encode a CommentRequest to canonical CSIL CBOR bytes.
pub fn encode_comment_request(csil_v: &CommentRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_comment_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a CommentRequest.
pub fn decode_comment_request(csil_data: &[u8]) -> Result<CommentRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_comment_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ListCommentsResponse.
fn csil_enc_list_comments_response(
    csil_v: &ListCommentsResponse,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("comments"),
        cbor_enc_array(&csil_v.comments, csil_enc_comment)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListCommentsResponse from a decoded CBOR value tree.
fn csil_dec_list_comments_response(
    csil_root: &CsilCborValue,
) -> Result<ListCommentsResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let comments = {
        let csil_field = cbor_require(csil_root, "comments")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_comment);
        csil_decode(csil_field)?
    };
    Ok(ListCommentsResponse { comments })
}

/// Encode a ListCommentsResponse to canonical CSIL CBOR bytes.
pub fn encode_list_comments_response(
    csil_v: &ListCommentsResponse,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_comments_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListCommentsResponse.
pub fn decode_list_comments_response(
    csil_data: &[u8],
) -> Result<ListCommentsResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_comments_response(&csil_root)
}

/// Build the canonical CBOR value tree for a ListReviewsResponse.
fn csil_enc_list_reviews_response(
    csil_v: &ListReviewsResponse,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("reviews"),
        cbor_enc_array(&csil_v.reviews, csil_enc_review)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListReviewsResponse from a decoded CBOR value tree.
fn csil_dec_list_reviews_response(
    csil_root: &CsilCborValue,
) -> Result<ListReviewsResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let reviews = {
        let csil_field = cbor_require(csil_root, "reviews")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_review);
        csil_decode(csil_field)?
    };
    Ok(ListReviewsResponse { reviews })
}

/// Encode a ListReviewsResponse to canonical CSIL CBOR bytes.
pub fn encode_list_reviews_response(
    csil_v: &ListReviewsResponse,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_reviews_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListReviewsResponse.
pub fn decode_list_reviews_response(
    csil_data: &[u8],
) -> Result<ListReviewsResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_reviews_response(&csil_root)
}

/// Build the canonical CBOR value tree for a MergeRequest.
fn csil_enc_merge_request(csil_v: &MergeRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(6);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    if let Some(csil_inner) = &csil_v.message {
        csil_entries.push((cbor_text("message"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("merge_kind"), cbor_text(&csil_v.merge_kind)));
    csil_entries.push((
        cbor_text("expected_head_sha"),
        cbor_text(&csil_v.expected_head_sha),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a MergeRequest from a decoded CBOR value tree.
fn csil_dec_merge_request(csil_root: &CsilCborValue) -> Result<MergeRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let expected_head_sha = {
        let csil_field = cbor_require(csil_root, "expected_head_sha")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let merge_kind = {
        let csil_field = cbor_require(csil_root, "merge_kind")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let message = match cbor_map_get(csil_root, "message") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(MergeRequest {
        ctx,
        repo,
        number,
        expected_head_sha,
        merge_kind,
        message,
    })
}

/// Encode a MergeRequest to canonical CSIL CBOR bytes.
pub fn encode_merge_request(csil_v: &MergeRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_merge_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a MergeRequest.
pub fn decode_merge_request(csil_data: &[u8]) -> Result<MergeRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_merge_request(&csil_root)
}

/// Build the canonical CBOR value tree for a MergeResult.
fn csil_enc_merge_result(csil_v: &MergeResult) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((
        cbor_text("pull_request"),
        csil_enc_pull_request(&csil_v.pull_request)?,
    ));
    csil_entries.push((cbor_text("merged_commit"), cbor_text(&csil_v.merged_commit)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a MergeResult from a decoded CBOR value tree.
fn csil_dec_merge_result(csil_root: &CsilCborValue) -> Result<MergeResult, CsilCborError> {
    cbor_check_record(csil_root)?;
    let pull_request = {
        let csil_field = cbor_require(csil_root, "pull_request")?;
        let csil_decode = csil_dec_pull_request;
        csil_decode(csil_field)?
    };
    let merged_commit = {
        let csil_field = cbor_require(csil_root, "merged_commit")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(MergeResult {
        pull_request,
        merged_commit,
    })
}

/// Encode a MergeResult to canonical CSIL CBOR bytes.
pub fn encode_merge_result(csil_v: &MergeResult) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_merge_result(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a MergeResult.
pub fn decode_merge_result(csil_data: &[u8]) -> Result<MergeResult, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_merge_result(&csil_root)
}

/// Build the canonical CBOR value tree for a RetargetRequest.
fn csil_enc_retarget_request(csil_v: &RetargetRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    csil_entries.push((cbor_text("base_ref"), cbor_text(&csil_v.base_ref)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a RetargetRequest from a decoded CBOR value tree.
fn csil_dec_retarget_request(csil_root: &CsilCborValue) -> Result<RetargetRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let base_ref = {
        let csil_field = cbor_require(csil_root, "base_ref")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(RetargetRequest {
        ctx,
        repo,
        number,
        base_ref,
    })
}

/// Encode a RetargetRequest to canonical CSIL CBOR bytes.
pub fn encode_retarget_request(csil_v: &RetargetRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_retarget_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a RetargetRequest.
pub fn decode_retarget_request(csil_data: &[u8]) -> Result<RetargetRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_retarget_request(&csil_root)
}

/// Build the canonical CBOR value tree for a UpdatePrRequest.
fn csil_enc_update_pr_request(csil_v: &UpdatePrRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.body {
        csil_entries.push((cbor_text("body"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    if let Some(csil_inner) = &csil_v.title {
        csil_entries.push((cbor_text("title"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a UpdatePrRequest from a decoded CBOR value tree.
fn csil_dec_update_pr_request(csil_root: &CsilCborValue) -> Result<UpdatePrRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let title = match cbor_map_get(csil_root, "title") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let body = match cbor_map_get(csil_root, "body") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(UpdatePrRequest {
        ctx,
        repo,
        number,
        title,
        body,
    })
}

/// Encode a UpdatePrRequest to canonical CSIL CBOR bytes.
pub fn encode_update_pr_request(csil_v: &UpdatePrRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_update_pr_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a UpdatePrRequest.
pub fn decode_update_pr_request(csil_data: &[u8]) -> Result<UpdatePrRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_update_pr_request(&csil_root)
}

/// Build the canonical CBOR value tree for a CommitStatus.
fn csil_enc_commit_status(csil_v: &CommitStatus) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(8);
    csil_entries.push((cbor_text("sha"), cbor_text(&csil_v.sha)));
    csil_entries.push((cbor_text("state"), cbor_text(&csil_v.state)));
    csil_entries.push((cbor_text("context"), cbor_text(&csil_v.context)));
    if let Some(csil_inner) = &csil_v.base_sha {
        csil_entries.push((cbor_text("base_sha"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("reporter"), csil_enc_identity(&csil_v.reporter)?));
    csil_entries.push((cbor_text("created_at"), cbor_int(csil_v.created_at)));
    if let Some(csil_inner) = &csil_v.target_url {
        csil_entries.push((cbor_text("target_url"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.description {
        csil_entries.push((cbor_text("description"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a CommitStatus from a decoded CBOR value tree.
fn csil_dec_commit_status(csil_root: &CsilCborValue) -> Result<CommitStatus, CsilCborError> {
    cbor_check_record(csil_root)?;
    let base_sha = match cbor_map_get(csil_root, "base_sha") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let sha = {
        let csil_field = cbor_require(csil_root, "sha")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let context = {
        let csil_field = cbor_require(csil_root, "context")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let state = {
        let csil_field = cbor_require(csil_root, "state")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let target_url = match cbor_map_get(csil_root, "target_url") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let description = match cbor_map_get(csil_root, "description") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let reporter = {
        let csil_field = cbor_require(csil_root, "reporter")?;
        let csil_decode = csil_dec_identity;
        csil_decode(csil_field)?
    };
    let created_at = {
        let csil_field = cbor_require(csil_root, "created_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    Ok(CommitStatus {
        base_sha,
        sha,
        context,
        state,
        target_url,
        description,
        reporter,
        created_at,
    })
}

/// Encode a CommitStatus to canonical CSIL CBOR bytes.
pub fn encode_commit_status(csil_v: &CommitStatus) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_commit_status(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a CommitStatus.
pub fn decode_commit_status(csil_data: &[u8]) -> Result<CommitStatus, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_commit_status(&csil_root)
}

/// Build the canonical CBOR value tree for a SetStatusRequest.
fn csil_enc_set_status_request(csil_v: &SetStatusRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(8);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("sha"), cbor_text(&csil_v.sha)));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("state"), cbor_text(&csil_v.state)));
    csil_entries.push((cbor_text("context"), cbor_text(&csil_v.context)));
    if let Some(csil_inner) = &csil_v.base_sha {
        csil_entries.push((cbor_text("base_sha"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.target_url {
        csil_entries.push((cbor_text("target_url"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.description {
        csil_entries.push((cbor_text("description"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SetStatusRequest from a decoded CBOR value tree.
fn csil_dec_set_status_request(
    csil_root: &CsilCborValue,
) -> Result<SetStatusRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let base_sha = match cbor_map_get(csil_root, "base_sha") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let sha = {
        let csil_field = cbor_require(csil_root, "sha")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let context = {
        let csil_field = cbor_require(csil_root, "context")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let state = {
        let csil_field = cbor_require(csil_root, "state")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let target_url = match cbor_map_get(csil_root, "target_url") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let description = match cbor_map_get(csil_root, "description") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(SetStatusRequest {
        base_sha,
        ctx,
        repo,
        sha,
        context,
        state,
        target_url,
        description,
    })
}

/// Encode a SetStatusRequest to canonical CSIL CBOR bytes.
pub fn encode_set_status_request(csil_v: &SetStatusRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_set_status_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SetStatusRequest.
pub fn decode_set_status_request(csil_data: &[u8]) -> Result<SetStatusRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_set_status_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ListStatusRequest.
fn csil_enc_list_status_request(
    csil_v: &ListStatusRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("sha"), cbor_text(&csil_v.sha)));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListStatusRequest from a decoded CBOR value tree.
fn csil_dec_list_status_request(
    csil_root: &CsilCborValue,
) -> Result<ListStatusRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let sha = {
        let csil_field = cbor_require(csil_root, "sha")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(ListStatusRequest { ctx, repo, sha })
}

/// Encode a ListStatusRequest to canonical CSIL CBOR bytes.
pub fn encode_list_status_request(csil_v: &ListStatusRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_status_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListStatusRequest.
pub fn decode_list_status_request(csil_data: &[u8]) -> Result<ListStatusRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_status_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ListStatusResponse.
fn csil_enc_list_status_response(
    csil_v: &ListStatusResponse,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("statuses"),
        cbor_enc_array(&csil_v.statuses, csil_enc_commit_status)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListStatusResponse from a decoded CBOR value tree.
fn csil_dec_list_status_response(
    csil_root: &CsilCborValue,
) -> Result<ListStatusResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let statuses = {
        let csil_field = cbor_require(csil_root, "statuses")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_commit_status);
        csil_decode(csil_field)?
    };
    Ok(ListStatusResponse { statuses })
}

/// Encode a ListStatusResponse to canonical CSIL CBOR bytes.
pub fn encode_list_status_response(csil_v: &ListStatusResponse) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_status_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListStatusResponse.
pub fn decode_list_status_response(csil_data: &[u8]) -> Result<ListStatusResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_status_response(&csil_root)
}

/// Build the canonical CBOR value tree for a Endpoint.
fn csil_enc_endpoint(csil_v: &Endpoint) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(11);
    csil_entries.push((cbor_text("id"), cbor_text(&csil_v.id)));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    if let Some(csil_inner) = &csil_v.url {
        csil_entries.push((cbor_text("url"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("kind"), cbor_text(&csil_v.kind)));
    if let Some(csil_inner) = &csil_v.repo {
        csil_entries.push((cbor_text("repo"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("active"), cbor_bool(csil_v.active)));
    csil_entries.push((cbor_text("unordered"), cbor_bool(csil_v.unordered)));
    csil_entries.push((cbor_text("created_at"), cbor_int(csil_v.created_at)));
    csil_entries.push((cbor_text("content_type"), cbor_text(&csil_v.content_type)));
    csil_entries.push((
        cbor_text("event_filter"),
        cbor_enc_array(&csil_v.event_filter, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    if let Some(csil_inner) = &csil_v.corndogs_queue {
        csil_entries.push((cbor_text("corndogs_queue"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Endpoint from a decoded CBOR value tree.
fn csil_dec_endpoint(csil_root: &CsilCborValue) -> Result<Endpoint, CsilCborError> {
    cbor_check_record(csil_root)?;
    let id = {
        let csil_field = cbor_require(csil_root, "id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let repo = match cbor_map_get(csil_root, "repo") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let kind = {
        let csil_field = cbor_require(csil_root, "kind")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let url = match cbor_map_get(csil_root, "url") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let corndogs_queue = match cbor_map_get(csil_root, "corndogs_queue") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let event_filter = {
        let csil_field = cbor_require(csil_root, "event_filter")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let content_type = {
        let csil_field = cbor_require(csil_root, "content_type")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let active = {
        let csil_field = cbor_require(csil_root, "active")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let unordered = {
        let csil_field = cbor_require(csil_root, "unordered")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let created_at = {
        let csil_field = cbor_require(csil_root, "created_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    Ok(Endpoint {
        id,
        org,
        repo,
        kind,
        url,
        corndogs_queue,
        event_filter,
        content_type,
        active,
        unordered,
        created_at,
    })
}

/// Encode a Endpoint to canonical CSIL CBOR bytes.
pub fn encode_endpoint(csil_v: &Endpoint) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_endpoint(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Endpoint.
pub fn decode_endpoint(csil_data: &[u8]) -> Result<Endpoint, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_endpoint(&csil_root)
}

/// Build the canonical CBOR value tree for a CreateEndpointRequest.
fn csil_enc_create_endpoint_request(
    csil_v: &CreateEndpointRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(10);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    if let Some(csil_inner) = &csil_v.url {
        csil_entries.push((cbor_text("url"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("kind"), cbor_text(&csil_v.kind)));
    if let Some(csil_inner) = &csil_v.repo {
        csil_entries.push((cbor_text("repo"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.secret {
        csil_entries.push((cbor_text("secret"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.unordered {
        csil_entries.push((cbor_text("unordered"), cbor_bool(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.content_type {
        csil_entries.push((cbor_text("content_type"), cbor_text(csil_inner)));
    }
    csil_entries.push((
        cbor_text("event_filter"),
        cbor_enc_array(&csil_v.event_filter, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    if let Some(csil_inner) = &csil_v.corndogs_queue {
        csil_entries.push((cbor_text("corndogs_queue"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a CreateEndpointRequest from a decoded CBOR value tree.
fn csil_dec_create_endpoint_request(
    csil_root: &CsilCborValue,
) -> Result<CreateEndpointRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let repo = match cbor_map_get(csil_root, "repo") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let kind = {
        let csil_field = cbor_require(csil_root, "kind")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let url = match cbor_map_get(csil_root, "url") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let corndogs_queue = match cbor_map_get(csil_root, "corndogs_queue") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let event_filter = {
        let csil_field = cbor_require(csil_root, "event_filter")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let content_type = match cbor_map_get(csil_root, "content_type") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let secret = match cbor_map_get(csil_root, "secret") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let unordered = match cbor_map_get(csil_root, "unordered") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(CreateEndpointRequest {
        ctx,
        org,
        repo,
        kind,
        url,
        corndogs_queue,
        event_filter,
        content_type,
        secret,
        unordered,
    })
}

/// Encode a CreateEndpointRequest to canonical CSIL CBOR bytes.
pub fn encode_create_endpoint_request(
    csil_v: &CreateEndpointRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_create_endpoint_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a CreateEndpointRequest.
pub fn decode_create_endpoint_request(
    csil_data: &[u8],
) -> Result<CreateEndpointRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_create_endpoint_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ListEndpointsRequest.
fn csil_enc_list_endpoints_request(
    csil_v: &ListEndpointsRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("target"), csil_enc_org_repo_ref(&csil_v.target)?));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListEndpointsRequest from a decoded CBOR value tree.
fn csil_dec_list_endpoints_request(
    csil_root: &CsilCborValue,
) -> Result<ListEndpointsRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let target = {
        let csil_field = cbor_require(csil_root, "target")?;
        let csil_decode = csil_dec_org_repo_ref;
        csil_decode(csil_field)?
    };
    Ok(ListEndpointsRequest { ctx, target })
}

/// Encode a ListEndpointsRequest to canonical CSIL CBOR bytes.
pub fn encode_list_endpoints_request(
    csil_v: &ListEndpointsRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_endpoints_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListEndpointsRequest.
pub fn decode_list_endpoints_request(
    csil_data: &[u8],
) -> Result<ListEndpointsRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_endpoints_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ListEndpointsResponse.
fn csil_enc_list_endpoints_response(
    csil_v: &ListEndpointsResponse,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("endpoints"),
        cbor_enc_array(&csil_v.endpoints, csil_enc_endpoint)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListEndpointsResponse from a decoded CBOR value tree.
fn csil_dec_list_endpoints_response(
    csil_root: &CsilCborValue,
) -> Result<ListEndpointsResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let endpoints = {
        let csil_field = cbor_require(csil_root, "endpoints")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_endpoint);
        csil_decode(csil_field)?
    };
    Ok(ListEndpointsResponse { endpoints })
}

/// Encode a ListEndpointsResponse to canonical CSIL CBOR bytes.
pub fn encode_list_endpoints_response(
    csil_v: &ListEndpointsResponse,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_endpoints_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListEndpointsResponse.
pub fn decode_list_endpoints_response(
    csil_data: &[u8],
) -> Result<ListEndpointsResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_endpoints_response(&csil_root)
}

/// Build the canonical CBOR value tree for a EndpointRef.
fn csil_enc_endpoint_ref(csil_v: &EndpointRef) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("endpoint_id"), cbor_text(&csil_v.endpoint_id)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a EndpointRef from a decoded CBOR value tree.
fn csil_dec_endpoint_ref(csil_root: &CsilCborValue) -> Result<EndpointRef, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let endpoint_id = {
        let csil_field = cbor_require(csil_root, "endpoint_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(EndpointRef { ctx, endpoint_id })
}

/// Encode a EndpointRef to canonical CSIL CBOR bytes.
pub fn encode_endpoint_ref(csil_v: &EndpointRef) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_endpoint_ref(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a EndpointRef.
pub fn decode_endpoint_ref(csil_data: &[u8]) -> Result<EndpointRef, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_endpoint_ref(&csil_root)
}

/// Build the canonical CBOR value tree for a UpdateEndpointRequest.
fn csil_enc_update_endpoint_request(
    csil_v: &UpdateEndpointRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(7);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.url {
        csil_entries.push((cbor_text("url"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.active {
        csil_entries.push((cbor_text("active"), cbor_bool(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.secret {
        csil_entries.push((cbor_text("secret"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.unordered {
        csil_entries.push((cbor_text("unordered"), cbor_bool(*csil_inner)));
    }
    csil_entries.push((cbor_text("endpoint_id"), cbor_text(&csil_v.endpoint_id)));
    if let Some(csil_inner) = &csil_v.event_filter {
        csil_entries.push((
            cbor_text("event_filter"),
            cbor_enc_array(csil_inner, |csil_elem| Ok(cbor_text(csil_elem)))?,
        ));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a UpdateEndpointRequest from a decoded CBOR value tree.
fn csil_dec_update_endpoint_request(
    csil_root: &CsilCborValue,
) -> Result<UpdateEndpointRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let endpoint_id = {
        let csil_field = cbor_require(csil_root, "endpoint_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let url = match cbor_map_get(csil_root, "url") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let event_filter = match cbor_map_get(csil_root, "event_filter") {
        Some(csil_field) => {
            let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let active = match cbor_map_get(csil_root, "active") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let secret = match cbor_map_get(csil_root, "secret") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let unordered = match cbor_map_get(csil_root, "unordered") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(UpdateEndpointRequest {
        ctx,
        endpoint_id,
        url,
        event_filter,
        active,
        secret,
        unordered,
    })
}

/// Encode a UpdateEndpointRequest to canonical CSIL CBOR bytes.
pub fn encode_update_endpoint_request(
    csil_v: &UpdateEndpointRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_update_endpoint_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a UpdateEndpointRequest.
pub fn decode_update_endpoint_request(
    csil_data: &[u8],
) -> Result<UpdateEndpointRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_update_endpoint_request(&csil_root)
}

/// Build the canonical CBOR value tree for a Delivery.
fn csil_enc_delivery(csil_v: &Delivery) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(11);
    csil_entries.push((cbor_text("id"), cbor_text(&csil_v.id)));
    csil_entries.push((cbor_text("state"), cbor_text(&csil_v.state)));
    csil_entries.push((cbor_text("attempts"), cbor_uint(csil_v.attempts)));
    csil_entries.push((cbor_text("event_seq"), cbor_uint(csil_v.event_seq)));
    csil_entries.push((cbor_text("event_kind"), cbor_text(&csil_v.event_kind)));
    csil_entries.push((cbor_text("event_lane"), cbor_text(&csil_v.event_lane)));
    if let Some(csil_inner) = &csil_v.last_error {
        csil_entries.push((cbor_text("last_error"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("endpoint_id"), cbor_text(&csil_v.endpoint_id)));
    if let Some(csil_inner) = &csil_v.last_status {
        csil_entries.push((cbor_text("last_status"), cbor_uint(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.delivered_at {
        csil_entries.push((cbor_text("delivered_at"), cbor_int(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.next_attempt_at {
        csil_entries.push((cbor_text("next_attempt_at"), cbor_int(*csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Delivery from a decoded CBOR value tree.
fn csil_dec_delivery(csil_root: &CsilCborValue) -> Result<Delivery, CsilCborError> {
    cbor_check_record(csil_root)?;
    let id = {
        let csil_field = cbor_require(csil_root, "id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let endpoint_id = {
        let csil_field = cbor_require(csil_root, "endpoint_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let event_lane = {
        let csil_field = cbor_require(csil_root, "event_lane")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let event_seq = {
        let csil_field = cbor_require(csil_root, "event_seq")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let event_kind = {
        let csil_field = cbor_require(csil_root, "event_kind")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let state = {
        let csil_field = cbor_require(csil_root, "state")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let attempts = {
        let csil_field = cbor_require(csil_root, "attempts")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let next_attempt_at = match cbor_map_get(csil_root, "next_attempt_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let last_status = match cbor_map_get(csil_root, "last_status") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let last_error = match cbor_map_get(csil_root, "last_error") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let delivered_at = match cbor_map_get(csil_root, "delivered_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(Delivery {
        id,
        endpoint_id,
        event_lane,
        event_seq,
        event_kind,
        state,
        attempts,
        next_attempt_at,
        last_status,
        last_error,
        delivered_at,
    })
}

/// Encode a Delivery to canonical CSIL CBOR bytes.
pub fn encode_delivery(csil_v: &Delivery) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_delivery(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Delivery.
pub fn decode_delivery(csil_data: &[u8]) -> Result<Delivery, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_delivery(&csil_root)
}

/// Build the canonical CBOR value tree for a DeliveryQuery.
fn csil_enc_delivery_query(csil_v: &DeliveryQuery) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.page {
        csil_entries.push((cbor_text("page"), csil_enc_page(csil_inner)?));
    }
    if let Some(csil_inner) = &csil_v.state {
        csil_entries.push((cbor_text("state"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("endpoint_id"), cbor_text(&csil_v.endpoint_id)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a DeliveryQuery from a decoded CBOR value tree.
fn csil_dec_delivery_query(csil_root: &CsilCborValue) -> Result<DeliveryQuery, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let endpoint_id = {
        let csil_field = cbor_require(csil_root, "endpoint_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let state = match cbor_map_get(csil_root, "state") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let page = match cbor_map_get(csil_root, "page") {
        Some(csil_field) => {
            let csil_decode = csil_dec_page;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(DeliveryQuery {
        ctx,
        endpoint_id,
        state,
        page,
    })
}

/// Encode a DeliveryQuery to canonical CSIL CBOR bytes.
pub fn encode_delivery_query(csil_v: &DeliveryQuery) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_delivery_query(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a DeliveryQuery.
pub fn decode_delivery_query(csil_data: &[u8]) -> Result<DeliveryQuery, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_delivery_query(&csil_root)
}

/// Build the canonical CBOR value tree for a DeliveryPage.
fn csil_enc_delivery_page(csil_v: &DeliveryPage) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((
        cbor_text("deliveries"),
        cbor_enc_array(&csil_v.deliveries, csil_enc_delivery)?,
    ));
    if let Some(csil_inner) = &csil_v.next_cursor {
        csil_entries.push((cbor_text("next_cursor"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a DeliveryPage from a decoded CBOR value tree.
fn csil_dec_delivery_page(csil_root: &CsilCborValue) -> Result<DeliveryPage, CsilCborError> {
    cbor_check_record(csil_root)?;
    let deliveries = {
        let csil_field = cbor_require(csil_root, "deliveries")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_delivery);
        csil_decode(csil_field)?
    };
    let next_cursor = match cbor_map_get(csil_root, "next_cursor") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(DeliveryPage {
        deliveries,
        next_cursor,
    })
}

/// Encode a DeliveryPage to canonical CSIL CBOR bytes.
pub fn encode_delivery_page(csil_v: &DeliveryPage) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_delivery_page(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a DeliveryPage.
pub fn decode_delivery_page(csil_data: &[u8]) -> Result<DeliveryPage, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_delivery_page(&csil_root)
}

/// Build the canonical CBOR value tree for a DeliveryRef.
fn csil_enc_delivery_ref(csil_v: &DeliveryRef) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("delivery_id"), cbor_text(&csil_v.delivery_id)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a DeliveryRef from a decoded CBOR value tree.
fn csil_dec_delivery_ref(csil_root: &CsilCborValue) -> Result<DeliveryRef, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let delivery_id = {
        let csil_field = cbor_require(csil_root, "delivery_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(DeliveryRef { ctx, delivery_id })
}

/// Encode a DeliveryRef to canonical CSIL CBOR bytes.
pub fn encode_delivery_ref(csil_v: &DeliveryRef) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_delivery_ref(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a DeliveryRef.
pub fn decode_delivery_ref(csil_data: &[u8]) -> Result<DeliveryRef, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_delivery_ref(&csil_root)
}

/// Build the canonical CBOR value tree for a MirrorStatus.
fn csil_enc_mirror_status(csil_v: &MirrorStatus) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(20);
    if let Some(csil_inner) = &csil_v.host {
        csil_entries.push((cbor_text("host"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("mode"), cbor_text(&csil_v.mode)));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("paused"), cbor_bool(csil_v.paused)));
    csil_entries.push((cbor_text("blocked"), cbor_uint(csil_v.blocked)));
    csil_entries.push((cbor_text("pending"), cbor_uint(csil_v.pending)));
    if let Some(csil_inner) = &csil_v.provider {
        csil_entries.push((cbor_text("provider"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("cursor_seq"), cbor_uint(csil_v.cursor_seq)));
    if let Some(csil_inner) = &csil_v.last_error {
        csil_entries.push((cbor_text("last_error"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.github_repo {
        csil_entries.push((cbor_text("github_repo"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.import_state {
        csil_entries.push((cbor_text("import_state"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.backfill_pulls {
        csil_entries.push((cbor_text("backfill_pulls"), cbor_uint(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.backfill_state {
        csil_entries.push((cbor_text("backfill_state"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.last_success_at {
        csil_entries.push((cbor_text("last_success_at"), cbor_int(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.backfill_done_at {
        csil_entries.push((cbor_text("backfill_done_at"), cbor_int(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.last_pull_sync_at {
        csil_entries.push((cbor_text("last_pull_sync_at"), cbor_int(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.backfill_started_at {
        csil_entries.push((cbor_text("backfill_started_at"), cbor_int(*csil_inner)));
    }
    csil_entries.push((
        cbor_text("pull_sync_interval_s"),
        cbor_uint(csil_v.pull_sync_interval_s),
    ));
    if let Some(csil_inner) = &csil_v.last_full_reconcile_at {
        csil_entries.push((cbor_text("last_full_reconcile_at"), cbor_int(*csil_inner)));
    }
    csil_entries.push((
        cbor_text("ref_reconcile_interval_s"),
        cbor_uint(csil_v.ref_reconcile_interval_s),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a MirrorStatus from a decoded CBOR value tree.
fn csil_dec_mirror_status(csil_root: &CsilCborValue) -> Result<MirrorStatus, CsilCborError> {
    cbor_check_record(csil_root)?;
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let provider = match cbor_map_get(csil_root, "provider") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let host = match cbor_map_get(csil_root, "host") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let github_repo = match cbor_map_get(csil_root, "github_repo") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let mode = {
        let csil_field = cbor_require(csil_root, "mode")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let paused = {
        let csil_field = cbor_require(csil_root, "paused")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let cursor_seq = {
        let csil_field = cbor_require(csil_root, "cursor_seq")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let pending = {
        let csil_field = cbor_require(csil_root, "pending")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let blocked = {
        let csil_field = cbor_require(csil_root, "blocked")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let last_success_at = match cbor_map_get(csil_root, "last_success_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let last_error = match cbor_map_get(csil_root, "last_error") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let last_full_reconcile_at = match cbor_map_get(csil_root, "last_full_reconcile_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let last_pull_sync_at = match cbor_map_get(csil_root, "last_pull_sync_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let backfill_state = match cbor_map_get(csil_root, "backfill_state") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let backfill_pulls = match cbor_map_get(csil_root, "backfill_pulls") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let backfill_started_at = match cbor_map_get(csil_root, "backfill_started_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let backfill_done_at = match cbor_map_get(csil_root, "backfill_done_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let import_state = match cbor_map_get(csil_root, "import_state") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let pull_sync_interval_s = {
        let csil_field = cbor_require(csil_root, "pull_sync_interval_s")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let ref_reconcile_interval_s = {
        let csil_field = cbor_require(csil_root, "ref_reconcile_interval_s")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    Ok(MirrorStatus {
        repo,
        provider,
        host,
        github_repo,
        mode,
        paused,
        cursor_seq,
        pending,
        blocked,
        last_success_at,
        last_error,
        last_full_reconcile_at,
        last_pull_sync_at,
        backfill_state,
        backfill_pulls,
        backfill_started_at,
        backfill_done_at,
        import_state,
        pull_sync_interval_s,
        ref_reconcile_interval_s,
    })
}

/// Encode a MirrorStatus to canonical CSIL CBOR bytes.
pub fn encode_mirror_status(csil_v: &MirrorStatus) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_mirror_status(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a MirrorStatus.
pub fn decode_mirror_status(csil_data: &[u8]) -> Result<MirrorStatus, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_mirror_status(&csil_root)
}

/// Build the canonical CBOR value tree for a SetMirrorScheduleRequest.
fn csil_enc_set_mirror_schedule_request(
    csil_v: &SetMirrorScheduleRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    if let Some(csil_inner) = &csil_v.pull_sync_interval_s {
        csil_entries.push((cbor_text("pull_sync_interval_s"), cbor_uint(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.ref_reconcile_interval_s {
        csil_entries.push((
            cbor_text("ref_reconcile_interval_s"),
            cbor_uint(*csil_inner),
        ));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SetMirrorScheduleRequest from a decoded CBOR value tree.
fn csil_dec_set_mirror_schedule_request(
    csil_root: &CsilCborValue,
) -> Result<SetMirrorScheduleRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let pull_sync_interval_s = match cbor_map_get(csil_root, "pull_sync_interval_s") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let ref_reconcile_interval_s = match cbor_map_get(csil_root, "ref_reconcile_interval_s") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(SetMirrorScheduleRequest {
        ctx,
        repo,
        pull_sync_interval_s,
        ref_reconcile_interval_s,
    })
}

/// Encode a SetMirrorScheduleRequest to canonical CSIL CBOR bytes.
pub fn encode_set_mirror_schedule_request(
    csil_v: &SetMirrorScheduleRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_set_mirror_schedule_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SetMirrorScheduleRequest.
pub fn decode_set_mirror_schedule_request(
    csil_data: &[u8],
) -> Result<SetMirrorScheduleRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_set_mirror_schedule_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ImportAllRequest.
fn csil_enc_import_all_request(csil_v: &ImportAllRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    if let Some(csil_inner) = &csil_v.mode {
        csil_entries.push((cbor_text("mode"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.skip_archived {
        csil_entries.push((cbor_text("skip_archived"), cbor_bool(*csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ImportAllRequest from a decoded CBOR value tree.
fn csil_dec_import_all_request(
    csil_root: &CsilCborValue,
) -> Result<ImportAllRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let mode = match cbor_map_get(csil_root, "mode") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let skip_archived = match cbor_map_get(csil_root, "skip_archived") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(ImportAllRequest {
        ctx,
        org,
        mode,
        skip_archived,
    })
}

/// Encode a ImportAllRequest to canonical CSIL CBOR bytes.
pub fn encode_import_all_request(csil_v: &ImportAllRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_import_all_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ImportAllRequest.
pub fn decode_import_all_request(csil_data: &[u8]) -> Result<ImportAllRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_import_all_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ImportAllResult.
fn csil_enc_import_all_result(csil_v: &ImportAllResult) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((
        cbor_text("queued"),
        cbor_enc_array(&csil_v.queued, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    csil_entries.push((
        cbor_text("skipped"),
        cbor_enc_array(&csil_v.skipped, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ImportAllResult from a decoded CBOR value tree.
fn csil_dec_import_all_result(csil_root: &CsilCborValue) -> Result<ImportAllResult, CsilCborError> {
    cbor_check_record(csil_root)?;
    let queued = {
        let csil_field = cbor_require(csil_root, "queued")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let skipped = {
        let csil_field = cbor_require(csil_root, "skipped")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    Ok(ImportAllResult { queued, skipped })
}

/// Encode a ImportAllResult to canonical CSIL CBOR bytes.
pub fn encode_import_all_result(csil_v: &ImportAllResult) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_import_all_result(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ImportAllResult.
pub fn decode_import_all_result(csil_data: &[u8]) -> Result<ImportAllResult, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_import_all_result(&csil_root)
}

/// Build the canonical CBOR value tree for a BlockedAction.
fn csil_enc_blocked_action(csil_v: &BlockedAction) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(7);
    csil_entries.push((cbor_text("id"), cbor_text(&csil_v.id)));
    csil_entries.push((cbor_text("error"), cbor_text(&csil_v.error)));
    csil_entries.push((cbor_text("event_seq"), cbor_uint(csil_v.event_seq)));
    csil_entries.push((cbor_text("blocked_at"), cbor_int(csil_v.blocked_at)));
    csil_entries.push((cbor_text("object_key"), cbor_text(&csil_v.object_key)));
    csil_entries.push((cbor_text("action_kind"), cbor_text(&csil_v.action_kind)));
    csil_entries.push((
        cbor_text("credential_purpose"),
        cbor_text(&csil_v.credential_purpose),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a BlockedAction from a decoded CBOR value tree.
fn csil_dec_blocked_action(csil_root: &CsilCborValue) -> Result<BlockedAction, CsilCborError> {
    cbor_check_record(csil_root)?;
    let id = {
        let csil_field = cbor_require(csil_root, "id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let event_seq = {
        let csil_field = cbor_require(csil_root, "event_seq")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let action_kind = {
        let csil_field = cbor_require(csil_root, "action_kind")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let object_key = {
        let csil_field = cbor_require(csil_root, "object_key")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let error = {
        let csil_field = cbor_require(csil_root, "error")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let blocked_at = {
        let csil_field = cbor_require(csil_root, "blocked_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let credential_purpose = {
        let csil_field = cbor_require(csil_root, "credential_purpose")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(BlockedAction {
        id,
        event_seq,
        action_kind,
        object_key,
        error,
        blocked_at,
        credential_purpose,
    })
}

/// Encode a BlockedAction to canonical CSIL CBOR bytes.
pub fn encode_blocked_action(csil_v: &BlockedAction) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_blocked_action(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a BlockedAction.
pub fn decode_blocked_action(csil_data: &[u8]) -> Result<BlockedAction, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_blocked_action(&csil_root)
}

/// Build the canonical CBOR value tree for a ListBlockedResponse.
fn csil_enc_list_blocked_response(
    csil_v: &ListBlockedResponse,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("actions"),
        cbor_enc_array(&csil_v.actions, csil_enc_blocked_action)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListBlockedResponse from a decoded CBOR value tree.
fn csil_dec_list_blocked_response(
    csil_root: &CsilCborValue,
) -> Result<ListBlockedResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let actions = {
        let csil_field = cbor_require(csil_root, "actions")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_blocked_action);
        csil_decode(csil_field)?
    };
    Ok(ListBlockedResponse { actions })
}

/// Encode a ListBlockedResponse to canonical CSIL CBOR bytes.
pub fn encode_list_blocked_response(
    csil_v: &ListBlockedResponse,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_blocked_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListBlockedResponse.
pub fn decode_list_blocked_response(
    csil_data: &[u8],
) -> Result<ListBlockedResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_blocked_response(&csil_root)
}

/// Build the canonical CBOR value tree for a ReplayRequest.
fn csil_enc_replay_request(csil_v: &ReplayRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((
        cbor_text("action_ids"),
        cbor_enc_array(&csil_v.action_ids, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ReplayRequest from a decoded CBOR value tree.
fn csil_dec_replay_request(csil_root: &CsilCborValue) -> Result<ReplayRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let action_ids = {
        let csil_field = cbor_require(csil_root, "action_ids")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    Ok(ReplayRequest {
        ctx,
        repo,
        action_ids,
    })
}

/// Encode a ReplayRequest to canonical CSIL CBOR bytes.
pub fn encode_replay_request(csil_v: &ReplayRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_replay_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ReplayRequest.
pub fn decode_replay_request(csil_data: &[u8]) -> Result<ReplayRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_replay_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ReplayResult.
fn csil_enc_replay_result(csil_v: &ReplayResult) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((cbor_text("requeued"), cbor_uint(csil_v.requeued)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ReplayResult from a decoded CBOR value tree.
fn csil_dec_replay_result(csil_root: &CsilCborValue) -> Result<ReplayResult, CsilCborError> {
    cbor_check_record(csil_root)?;
    let requeued = {
        let csil_field = cbor_require(csil_root, "requeued")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    Ok(ReplayResult { requeued })
}

/// Encode a ReplayResult to canonical CSIL CBOR bytes.
pub fn encode_replay_result(csil_v: &ReplayResult) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_replay_result(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ReplayResult.
pub fn decode_replay_result(csil_data: &[u8]) -> Result<ReplayResult, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_replay_result(&csil_root)
}

/// Build the canonical CBOR value tree for a Credential.
fn csil_enc_credential(csil_v: &Credential) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(9);
    csil_entries.push((cbor_text("id"), cbor_text(&csil_v.id)));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    csil_entries.push((cbor_text("host"), cbor_text(&csil_v.host)));
    if let Some(csil_inner) = &csil_v.repo {
        csil_entries.push((cbor_text("repo"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("enabled"), cbor_bool(csil_v.enabled)));
    csil_entries.push((cbor_text("purpose"), cbor_text(&csil_v.purpose)));
    csil_entries.push((cbor_text("provider"), cbor_text(&csil_v.provider)));
    csil_entries.push((cbor_text("secret_ref"), cbor_text(&csil_v.secret_ref)));
    csil_entries.push((cbor_text("auth_method"), cbor_text(&csil_v.auth_method)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Credential from a decoded CBOR value tree.
fn csil_dec_credential(csil_root: &CsilCborValue) -> Result<Credential, CsilCborError> {
    cbor_check_record(csil_root)?;
    let id = {
        let csil_field = cbor_require(csil_root, "id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let repo = match cbor_map_get(csil_root, "repo") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let provider = {
        let csil_field = cbor_require(csil_root, "provider")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let purpose = {
        let csil_field = cbor_require(csil_root, "purpose")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let auth_method = {
        let csil_field = cbor_require(csil_root, "auth_method")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let host = {
        let csil_field = cbor_require(csil_root, "host")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let secret_ref = {
        let csil_field = cbor_require(csil_root, "secret_ref")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let enabled = {
        let csil_field = cbor_require(csil_root, "enabled")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    Ok(Credential {
        id,
        org,
        repo,
        provider,
        purpose,
        auth_method,
        host,
        secret_ref,
        enabled,
    })
}

/// Encode a Credential to canonical CSIL CBOR bytes.
pub fn encode_credential(csil_v: &Credential) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_credential(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Credential.
pub fn decode_credential(csil_data: &[u8]) -> Result<Credential, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_credential(&csil_root)
}

/// Build the canonical CBOR value tree for a SetCredentialRequest.
fn csil_enc_set_credential_request(
    csil_v: &SetCredentialRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(10);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    csil_entries.push((cbor_text("host"), cbor_text(&csil_v.host)));
    if let Some(csil_inner) = &csil_v.repo {
        csil_entries.push((cbor_text("repo"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.secret {
        csil_entries.push((cbor_text("secret"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.enabled {
        csil_entries.push((cbor_text("enabled"), cbor_bool(*csil_inner)));
    }
    csil_entries.push((cbor_text("purpose"), cbor_text(&csil_v.purpose)));
    csil_entries.push((cbor_text("provider"), cbor_text(&csil_v.provider)));
    csil_entries.push((cbor_text("secret_ref"), cbor_text(&csil_v.secret_ref)));
    csil_entries.push((cbor_text("auth_method"), cbor_text(&csil_v.auth_method)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SetCredentialRequest from a decoded CBOR value tree.
fn csil_dec_set_credential_request(
    csil_root: &CsilCborValue,
) -> Result<SetCredentialRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let repo = match cbor_map_get(csil_root, "repo") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let provider = {
        let csil_field = cbor_require(csil_root, "provider")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let purpose = {
        let csil_field = cbor_require(csil_root, "purpose")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let auth_method = {
        let csil_field = cbor_require(csil_root, "auth_method")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let host = {
        let csil_field = cbor_require(csil_root, "host")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let secret_ref = {
        let csil_field = cbor_require(csil_root, "secret_ref")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let secret = match cbor_map_get(csil_root, "secret") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let enabled = match cbor_map_get(csil_root, "enabled") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(SetCredentialRequest {
        ctx,
        org,
        repo,
        provider,
        purpose,
        auth_method,
        host,
        secret_ref,
        secret,
        enabled,
    })
}

/// Encode a SetCredentialRequest to canonical CSIL CBOR bytes.
pub fn encode_set_credential_request(
    csil_v: &SetCredentialRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_set_credential_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SetCredentialRequest.
pub fn decode_set_credential_request(
    csil_data: &[u8],
) -> Result<SetCredentialRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_set_credential_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ListCredentialsRequest.
fn csil_enc_list_credentials_request(
    csil_v: &ListCredentialsRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("target"), csil_enc_org_repo_ref(&csil_v.target)?));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListCredentialsRequest from a decoded CBOR value tree.
fn csil_dec_list_credentials_request(
    csil_root: &CsilCborValue,
) -> Result<ListCredentialsRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let target = {
        let csil_field = cbor_require(csil_root, "target")?;
        let csil_decode = csil_dec_org_repo_ref;
        csil_decode(csil_field)?
    };
    Ok(ListCredentialsRequest { ctx, target })
}

/// Encode a ListCredentialsRequest to canonical CSIL CBOR bytes.
pub fn encode_list_credentials_request(
    csil_v: &ListCredentialsRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_credentials_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListCredentialsRequest.
pub fn decode_list_credentials_request(
    csil_data: &[u8],
) -> Result<ListCredentialsRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_credentials_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ListCredentialsResponse.
fn csil_enc_list_credentials_response(
    csil_v: &ListCredentialsResponse,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("credentials"),
        cbor_enc_array(&csil_v.credentials, csil_enc_credential)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListCredentialsResponse from a decoded CBOR value tree.
fn csil_dec_list_credentials_response(
    csil_root: &CsilCborValue,
) -> Result<ListCredentialsResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let credentials = {
        let csil_field = cbor_require(csil_root, "credentials")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_credential);
        csil_decode(csil_field)?
    };
    Ok(ListCredentialsResponse { credentials })
}

/// Encode a ListCredentialsResponse to canonical CSIL CBOR bytes.
pub fn encode_list_credentials_response(
    csil_v: &ListCredentialsResponse,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_credentials_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListCredentialsResponse.
pub fn decode_list_credentials_response(
    csil_data: &[u8],
) -> Result<ListCredentialsResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_credentials_response(&csil_root)
}

/// Build the canonical CBOR value tree for a CredentialRef.
fn csil_enc_credential_ref(csil_v: &CredentialRef) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("credential_id"), cbor_text(&csil_v.credential_id)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a CredentialRef from a decoded CBOR value tree.
fn csil_dec_credential_ref(csil_root: &CsilCborValue) -> Result<CredentialRef, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let credential_id = {
        let csil_field = cbor_require(csil_root, "credential_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(CredentialRef { ctx, credential_id })
}

/// Encode a CredentialRef to canonical CSIL CBOR bytes.
pub fn encode_credential_ref(csil_v: &CredentialRef) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_credential_ref(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a CredentialRef.
pub fn decode_credential_ref(csil_data: &[u8]) -> Result<CredentialRef, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_credential_ref(&csil_root)
}

/// Build the canonical CBOR value tree for a ConfigureMirrorRequest.
fn csil_enc_configure_mirror_request(
    csil_v: &ConfigureMirrorRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(7);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.host {
        csil_entries.push((cbor_text("host"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.mode {
        csil_entries.push((cbor_text("mode"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    if let Some(csil_inner) = &csil_v.enabled {
        csil_entries.push((cbor_text("enabled"), cbor_bool(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.provider {
        csil_entries.push((cbor_text("provider"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("github_repo"), cbor_text(&csil_v.github_repo)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ConfigureMirrorRequest from a decoded CBOR value tree.
fn csil_dec_configure_mirror_request(
    csil_root: &CsilCborValue,
) -> Result<ConfigureMirrorRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let provider = match cbor_map_get(csil_root, "provider") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let host = match cbor_map_get(csil_root, "host") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let github_repo = {
        let csil_field = cbor_require(csil_root, "github_repo")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let mode = match cbor_map_get(csil_root, "mode") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let enabled = match cbor_map_get(csil_root, "enabled") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(ConfigureMirrorRequest {
        ctx,
        repo,
        provider,
        host,
        github_repo,
        mode,
        enabled,
    })
}

/// Encode a ConfigureMirrorRequest to canonical CSIL CBOR bytes.
pub fn encode_configure_mirror_request(
    csil_v: &ConfigureMirrorRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_configure_mirror_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ConfigureMirrorRequest.
pub fn decode_configure_mirror_request(
    csil_data: &[u8],
) -> Result<ConfigureMirrorRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_configure_mirror_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ReconcileReport.
fn csil_enc_reconcile_report(csil_v: &ReconcileReport) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(10);
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    if let Some(csil_inner) = &csil_v.error {
        csil_entries.push((cbor_text("error"), cbor_text(csil_inner)));
    }
    csil_entries.push((
        cbor_text("drift_refs"),
        cbor_enc_array(&csil_v.drift_refs, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    csil_entries.push((cbor_text("started_at"), cbor_int(csil_v.started_at)));
    csil_entries.push((cbor_text("finished_at"), cbor_int(csil_v.finished_at)));
    csil_entries.push((cbor_text("refs_pushed"), cbor_uint(csil_v.refs_pushed)));
    csil_entries.push((cbor_text("refs_checked"), cbor_uint(csil_v.refs_checked)));
    if let Some(csil_inner) = &csil_v.pulls_changed {
        csil_entries.push((cbor_text("pulls_changed"), cbor_uint(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.pulls_checked {
        csil_entries.push((cbor_text("pulls_checked"), cbor_uint(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.pulls_complete {
        csil_entries.push((cbor_text("pulls_complete"), cbor_bool(*csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ReconcileReport from a decoded CBOR value tree.
fn csil_dec_reconcile_report(csil_root: &CsilCborValue) -> Result<ReconcileReport, CsilCborError> {
    cbor_check_record(csil_root)?;
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let started_at = {
        let csil_field = cbor_require(csil_root, "started_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let finished_at = {
        let csil_field = cbor_require(csil_root, "finished_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let refs_checked = {
        let csil_field = cbor_require(csil_root, "refs_checked")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let refs_pushed = {
        let csil_field = cbor_require(csil_root, "refs_pushed")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let drift_refs = {
        let csil_field = cbor_require(csil_root, "drift_refs")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let error = match cbor_map_get(csil_root, "error") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let pulls_checked = match cbor_map_get(csil_root, "pulls_checked") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let pulls_changed = match cbor_map_get(csil_root, "pulls_changed") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let pulls_complete = match cbor_map_get(csil_root, "pulls_complete") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(ReconcileReport {
        repo,
        started_at,
        finished_at,
        refs_checked,
        refs_pushed,
        drift_refs,
        error,
        pulls_checked,
        pulls_changed,
        pulls_complete,
    })
}

/// Encode a ReconcileReport to canonical CSIL CBOR bytes.
pub fn encode_reconcile_report(csil_v: &ReconcileReport) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_reconcile_report(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ReconcileReport.
pub fn decode_reconcile_report(csil_data: &[u8]) -> Result<ReconcileReport, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_reconcile_report(&csil_root)
}

/// Build the canonical CBOR value tree for a ImportRequest.
fn csil_enc_import_request(csil_v: &ImportRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(8);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    if let Some(csil_inner) = &csil_v.host {
        csil_entries.push((cbor_text("host"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.mode {
        csil_entries.push((cbor_text("mode"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    if let Some(csil_inner) = &csil_v.provider {
        csil_entries.push((cbor_text("provider"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.visibility {
        csil_entries.push((cbor_text("visibility"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("github_repo"), cbor_text(&csil_v.github_repo)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ImportRequest from a decoded CBOR value tree.
fn csil_dec_import_request(csil_root: &CsilCborValue) -> Result<ImportRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let provider = match cbor_map_get(csil_root, "provider") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let host = match cbor_map_get(csil_root, "host") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let github_repo = {
        let csil_field = cbor_require(csil_root, "github_repo")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let mode = match cbor_map_get(csil_root, "mode") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let visibility = match cbor_map_get(csil_root, "visibility") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(ImportRequest {
        ctx,
        org,
        name,
        provider,
        host,
        github_repo,
        mode,
        visibility,
    })
}

/// Encode a ImportRequest to canonical CSIL CBOR bytes.
pub fn encode_import_request(csil_v: &ImportRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_import_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ImportRequest.
pub fn decode_import_request(csil_data: &[u8]) -> Result<ImportRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_import_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ListGithubReposRequest.
fn csil_enc_list_github_repos_request(
    csil_v: &ListGithubReposRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    if let Some(csil_inner) = &csil_v.page {
        csil_entries.push((cbor_text("page"), csil_enc_page(csil_inner)?));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListGithubReposRequest from a decoded CBOR value tree.
fn csil_dec_list_github_repos_request(
    csil_root: &CsilCborValue,
) -> Result<ListGithubReposRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let page = match cbor_map_get(csil_root, "page") {
        Some(csil_field) => {
            let csil_decode = csil_dec_page;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(ListGithubReposRequest { ctx, org, page })
}

/// Encode a ListGithubReposRequest to canonical CSIL CBOR bytes.
pub fn encode_list_github_repos_request(
    csil_v: &ListGithubReposRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_github_repos_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListGithubReposRequest.
pub fn decode_list_github_repos_request(
    csil_data: &[u8],
) -> Result<ListGithubReposRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_github_repos_request(&csil_root)
}

/// Build the canonical CBOR value tree for a GithubRepoInfo.
fn csil_enc_github_repo_info(csil_v: &GithubRepoInfo) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(10);
    csil_entries.push((cbor_text("fork"), cbor_bool(csil_v.fork)));
    csil_entries.push((cbor_text("private"), cbor_bool(csil_v.private)));
    csil_entries.push((cbor_text("archived"), cbor_bool(csil_v.archived)));
    csil_entries.push((cbor_text("html_url"), cbor_text(&csil_v.html_url)));
    csil_entries.push((cbor_text("full_name"), cbor_text(&csil_v.full_name)));
    if let Some(csil_inner) = &csil_v.pushed_at {
        csil_entries.push((cbor_text("pushed_at"), cbor_int(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.description {
        csil_entries.push((cbor_text("description"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.mirrored_as {
        csil_entries.push((cbor_text("mirrored_as"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.import_state {
        csil_entries.push((cbor_text("import_state"), cbor_text(csil_inner)));
    }
    csil_entries.push((
        cbor_text("default_branch"),
        cbor_text(&csil_v.default_branch),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a GithubRepoInfo from a decoded CBOR value tree.
fn csil_dec_github_repo_info(csil_root: &CsilCborValue) -> Result<GithubRepoInfo, CsilCborError> {
    cbor_check_record(csil_root)?;
    let full_name = {
        let csil_field = cbor_require(csil_root, "full_name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let description = match cbor_map_get(csil_root, "description") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let private = {
        let csil_field = cbor_require(csil_root, "private")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let archived = {
        let csil_field = cbor_require(csil_root, "archived")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let fork = {
        let csil_field = cbor_require(csil_root, "fork")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let default_branch = {
        let csil_field = cbor_require(csil_root, "default_branch")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let html_url = {
        let csil_field = cbor_require(csil_root, "html_url")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let pushed_at = match cbor_map_get(csil_root, "pushed_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let mirrored_as = match cbor_map_get(csil_root, "mirrored_as") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let import_state = match cbor_map_get(csil_root, "import_state") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(GithubRepoInfo {
        full_name,
        description,
        private,
        archived,
        fork,
        default_branch,
        html_url,
        pushed_at,
        mirrored_as,
        import_state,
    })
}

/// Encode a GithubRepoInfo to canonical CSIL CBOR bytes.
pub fn encode_github_repo_info(csil_v: &GithubRepoInfo) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_github_repo_info(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a GithubRepoInfo.
pub fn decode_github_repo_info(csil_data: &[u8]) -> Result<GithubRepoInfo, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_github_repo_info(&csil_root)
}

/// Build the canonical CBOR value tree for a GithubInstallation.
fn csil_enc_github_installation(
    csil_v: &GithubInstallation,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(7);
    csil_entries.push((cbor_text("owner"), cbor_text(&csil_v.owner)));
    csil_entries.push((cbor_text("app_id"), cbor_text(&csil_v.app_id)));
    if let Some(csil_inner) = &csil_v.app_slug {
        csil_entries.push((cbor_text("app_slug"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("owner_type"), cbor_text(&csil_v.owner_type)));
    csil_entries.push((
        cbor_text("vcsstar_orgs"),
        cbor_enc_array(&csil_v.vcsstar_orgs, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    csil_entries.push((
        cbor_text("installation_id"),
        cbor_uint(csil_v.installation_id),
    ));
    csil_entries.push((
        cbor_text("repository_selection"),
        cbor_text(&csil_v.repository_selection),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a GithubInstallation from a decoded CBOR value tree.
fn csil_dec_github_installation(
    csil_root: &CsilCborValue,
) -> Result<GithubInstallation, CsilCborError> {
    cbor_check_record(csil_root)?;
    let app_id = {
        let csil_field = cbor_require(csil_root, "app_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let app_slug = match cbor_map_get(csil_root, "app_slug") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let installation_id = {
        let csil_field = cbor_require(csil_root, "installation_id")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let owner = {
        let csil_field = cbor_require(csil_root, "owner")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let owner_type = {
        let csil_field = cbor_require(csil_root, "owner_type")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let repository_selection = {
        let csil_field = cbor_require(csil_root, "repository_selection")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let vcsstar_orgs = {
        let csil_field = cbor_require(csil_root, "vcsstar_orgs")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    Ok(GithubInstallation {
        app_id,
        app_slug,
        installation_id,
        owner,
        owner_type,
        repository_selection,
        vcsstar_orgs,
    })
}

/// Encode a GithubInstallation to canonical CSIL CBOR bytes.
pub fn encode_github_installation(csil_v: &GithubInstallation) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_github_installation(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a GithubInstallation.
pub fn decode_github_installation(csil_data: &[u8]) -> Result<GithubInstallation, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_github_installation(&csil_root)
}

/// Build the canonical CBOR value tree for a GithubInstallationList.
fn csil_enc_github_installation_list(
    csil_v: &GithubInstallationList,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((
        cbor_text("errors"),
        cbor_enc_array(&csil_v.errors, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    csil_entries.push((
        cbor_text("installations"),
        cbor_enc_array(&csil_v.installations, csil_enc_github_installation)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a GithubInstallationList from a decoded CBOR value tree.
fn csil_dec_github_installation_list(
    csil_root: &CsilCborValue,
) -> Result<GithubInstallationList, CsilCborError> {
    cbor_check_record(csil_root)?;
    let installations = {
        let csil_field = cbor_require(csil_root, "installations")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_github_installation);
        csil_decode(csil_field)?
    };
    let errors = {
        let csil_field = cbor_require(csil_root, "errors")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    Ok(GithubInstallationList {
        installations,
        errors,
    })
}

/// Encode a GithubInstallationList to canonical CSIL CBOR bytes.
pub fn encode_github_installation_list(
    csil_v: &GithubInstallationList,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_github_installation_list(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a GithubInstallationList.
pub fn decode_github_installation_list(
    csil_data: &[u8],
) -> Result<GithubInstallationList, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_github_installation_list(&csil_root)
}

/// Build the canonical CBOR value tree for a GithubRepoPage.
fn csil_enc_github_repo_page(csil_v: &GithubRepoPage) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((
        cbor_text("repos"),
        cbor_enc_array(&csil_v.repos, csil_enc_github_repo_info)?,
    ));
    csil_entries.push((cbor_text("source"), cbor_text(&csil_v.source)));
    if let Some(csil_inner) = &csil_v.next_cursor {
        csil_entries.push((cbor_text("next_cursor"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.installation_id {
        csil_entries.push((cbor_text("installation_id"), cbor_uint(*csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a GithubRepoPage from a decoded CBOR value tree.
fn csil_dec_github_repo_page(csil_root: &CsilCborValue) -> Result<GithubRepoPage, CsilCborError> {
    cbor_check_record(csil_root)?;
    let repos = {
        let csil_field = cbor_require(csil_root, "repos")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_github_repo_info);
        csil_decode(csil_field)?
    };
    let next_cursor = match cbor_map_get(csil_root, "next_cursor") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let source = {
        let csil_field = cbor_require(csil_root, "source")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let installation_id = match cbor_map_get(csil_root, "installation_id") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(GithubRepoPage {
        repos,
        next_cursor,
        source,
        installation_id,
    })
}

/// Encode a GithubRepoPage to canonical CSIL CBOR bytes.
pub fn encode_github_repo_page(csil_v: &GithubRepoPage) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_github_repo_page(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a GithubRepoPage.
pub fn decode_github_repo_page(csil_data: &[u8]) -> Result<GithubRepoPage, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_github_repo_page(&csil_root)
}

/// Build the canonical CBOR value tree for a LaneHealth.
fn csil_enc_lane_health(csil_v: &LaneHealth) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(8);
    csil_entries.push((cbor_text("lane"), cbor_text(&csil_v.lane)));
    csil_entries.push((cbor_text("state"), cbor_text(&csil_v.state)));
    if let Some(csil_inner) = &csil_v.last_error {
        csil_entries.push((cbor_text("last_error"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.open_until {
        csil_entries.push((cbor_text("open_until"), cbor_int(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.recovered_at {
        csil_entries.push((cbor_text("recovered_at"), cbor_int(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.last_failure_at {
        csil_entries.push((cbor_text("last_failure_at"), cbor_int(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.last_success_at {
        csil_entries.push((cbor_text("last_success_at"), cbor_int(*csil_inner)));
    }
    csil_entries.push((
        cbor_text("consecutive_failures"),
        cbor_uint(csil_v.consecutive_failures),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a LaneHealth from a decoded CBOR value tree.
fn csil_dec_lane_health(csil_root: &CsilCborValue) -> Result<LaneHealth, CsilCborError> {
    cbor_check_record(csil_root)?;
    let lane = {
        let csil_field = cbor_require(csil_root, "lane")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let state = {
        let csil_field = cbor_require(csil_root, "state")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let consecutive_failures = {
        let csil_field = cbor_require(csil_root, "consecutive_failures")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let open_until = match cbor_map_get(csil_root, "open_until") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let last_error = match cbor_map_get(csil_root, "last_error") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let last_failure_at = match cbor_map_get(csil_root, "last_failure_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let last_success_at = match cbor_map_get(csil_root, "last_success_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let recovered_at = match cbor_map_get(csil_root, "recovered_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(LaneHealth {
        lane,
        state,
        consecutive_failures,
        open_until,
        last_error,
        last_failure_at,
        last_success_at,
        recovered_at,
    })
}

/// Encode a LaneHealth to canonical CSIL CBOR bytes.
pub fn encode_lane_health(csil_v: &LaneHealth) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_lane_health(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a LaneHealth.
pub fn decode_lane_health(csil_data: &[u8]) -> Result<LaneHealth, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_lane_health(&csil_root)
}

/// Build the canonical CBOR value tree for a RateLimitInfo.
fn csil_enc_rate_limit_info(csil_v: &RateLimitInfo) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("held"), cbor_bool(csil_v.held)));
    csil_entries.push((cbor_text("limit"), cbor_uint(csil_v.limit)));
    csil_entries.push((cbor_text("token"), cbor_text(&csil_v.token)));
    csil_entries.push((cbor_text("reset_at"), cbor_int(csil_v.reset_at)));
    csil_entries.push((cbor_text("remaining"), cbor_uint(csil_v.remaining)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a RateLimitInfo from a decoded CBOR value tree.
fn csil_dec_rate_limit_info(csil_root: &CsilCborValue) -> Result<RateLimitInfo, CsilCborError> {
    cbor_check_record(csil_root)?;
    let token = {
        let csil_field = cbor_require(csil_root, "token")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let remaining = {
        let csil_field = cbor_require(csil_root, "remaining")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let limit = {
        let csil_field = cbor_require(csil_root, "limit")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let reset_at = {
        let csil_field = cbor_require(csil_root, "reset_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let held = {
        let csil_field = cbor_require(csil_root, "held")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    Ok(RateLimitInfo {
        token,
        remaining,
        limit,
        reset_at,
        held,
    })
}

/// Encode a RateLimitInfo to canonical CSIL CBOR bytes.
pub fn encode_rate_limit_info(csil_v: &RateLimitInfo) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_rate_limit_info(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a RateLimitInfo.
pub fn decode_rate_limit_info(csil_data: &[u8]) -> Result<RateLimitInfo, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_rate_limit_info(&csil_root)
}

/// Build the canonical CBOR value tree for a GithubHealth.
fn csil_enc_github_health(csil_v: &GithubHealth) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((
        cbor_text("lanes"),
        cbor_enc_array(&csil_v.lanes, csil_enc_lane_health)?,
    ));
    csil_entries.push((
        cbor_text("rate_limits"),
        cbor_enc_array(&csil_v.rate_limits, csil_enc_rate_limit_info)?,
    ));
    csil_entries.push((
        cbor_text("blocked_actions"),
        cbor_uint(csil_v.blocked_actions),
    ));
    csil_entries.push((
        cbor_text("pending_actions"),
        cbor_uint(csil_v.pending_actions),
    ));
    if let Some(csil_inner) = &csil_v.oldest_pending_at {
        csil_entries.push((cbor_text("oldest_pending_at"), cbor_int(*csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a GithubHealth from a decoded CBOR value tree.
fn csil_dec_github_health(csil_root: &CsilCborValue) -> Result<GithubHealth, CsilCborError> {
    cbor_check_record(csil_root)?;
    let lanes = {
        let csil_field = cbor_require(csil_root, "lanes")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_lane_health);
        csil_decode(csil_field)?
    };
    let rate_limits = {
        let csil_field = cbor_require(csil_root, "rate_limits")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_rate_limit_info);
        csil_decode(csil_field)?
    };
    let pending_actions = {
        let csil_field = cbor_require(csil_root, "pending_actions")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let blocked_actions = {
        let csil_field = cbor_require(csil_root, "blocked_actions")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let oldest_pending_at = match cbor_map_get(csil_root, "oldest_pending_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(GithubHealth {
        lanes,
        rate_limits,
        pending_actions,
        blocked_actions,
        oldest_pending_at,
    })
}

/// Encode a GithubHealth to canonical CSIL CBOR bytes.
pub fn encode_github_health(csil_v: &GithubHealth) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_github_health(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a GithubHealth.
pub fn decode_github_health(csil_data: &[u8]) -> Result<GithubHealth, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_github_health(&csil_root)
}

/// Build the canonical CBOR value tree for a SyncConnection.
fn csil_enc_sync_connection(csil_v: &SyncConnection) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(15);
    csil_entries.push((cbor_text("id"), cbor_text(&csil_v.id)));
    csil_entries.push((cbor_text("host"), cbor_text(&csil_v.host)));
    csil_entries.push((cbor_text("paused"), cbor_bool(csil_v.paused)));
    csil_entries.push((cbor_text("blocked"), cbor_uint(csil_v.blocked)));
    csil_entries.push((cbor_text("pending"), cbor_uint(csil_v.pending)));
    csil_entries.push((cbor_text("project"), cbor_text(&csil_v.project)));
    csil_entries.push((cbor_text("skipped"), cbor_uint(csil_v.skipped)));
    csil_entries.push((cbor_text("provider"), cbor_text(&csil_v.provider)));
    if let Some(csil_inner) = &csil_v.last_error {
        csil_entries.push((cbor_text("last_error"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("setup_done"), cbor_bool(csil_v.setup_done)));
    csil_entries.push((cbor_text("webhook_url"), cbor_text(&csil_v.webhook_url)));
    csil_entries.push((
        cbor_text("inbound_enabled"),
        cbor_bool(csil_v.inbound_enabled),
    ));
    if let Some(csil_inner) = &csil_v.last_success_at {
        csil_entries.push((cbor_text("last_success_at"), cbor_int(*csil_inner)));
    }
    csil_entries.push((
        cbor_text("outbound_enabled"),
        cbor_bool(csil_v.outbound_enabled),
    ));
    csil_entries.push((
        cbor_text("automatic_webhook"),
        cbor_bool(csil_v.automatic_webhook),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SyncConnection from a decoded CBOR value tree.
fn csil_dec_sync_connection(csil_root: &CsilCborValue) -> Result<SyncConnection, CsilCborError> {
    cbor_check_record(csil_root)?;
    let id = {
        let csil_field = cbor_require(csil_root, "id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let provider = {
        let csil_field = cbor_require(csil_root, "provider")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let host = {
        let csil_field = cbor_require(csil_root, "host")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let project = {
        let csil_field = cbor_require(csil_root, "project")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let paused = {
        let csil_field = cbor_require(csil_root, "paused")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let inbound_enabled = {
        let csil_field = cbor_require(csil_root, "inbound_enabled")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let outbound_enabled = {
        let csil_field = cbor_require(csil_root, "outbound_enabled")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let automatic_webhook = {
        let csil_field = cbor_require(csil_root, "automatic_webhook")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let setup_done = {
        let csil_field = cbor_require(csil_root, "setup_done")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let webhook_url = {
        let csil_field = cbor_require(csil_root, "webhook_url")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let last_success_at = match cbor_map_get(csil_root, "last_success_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let last_error = match cbor_map_get(csil_root, "last_error") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let pending = {
        let csil_field = cbor_require(csil_root, "pending")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let blocked = {
        let csil_field = cbor_require(csil_root, "blocked")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let skipped = {
        let csil_field = cbor_require(csil_root, "skipped")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    Ok(SyncConnection {
        id,
        provider,
        host,
        project,
        paused,
        inbound_enabled,
        outbound_enabled,
        automatic_webhook,
        setup_done,
        webhook_url,
        last_success_at,
        last_error,
        pending,
        blocked,
        skipped,
    })
}

/// Encode a SyncConnection to canonical CSIL CBOR bytes.
pub fn encode_sync_connection(csil_v: &SyncConnection) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_sync_connection(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SyncConnection.
pub fn decode_sync_connection(csil_data: &[u8]) -> Result<SyncConnection, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_sync_connection(&csil_root)
}

/// Build the canonical CBOR value tree for a SyncConnections.
fn csil_enc_sync_connections(csil_v: &SyncConnections) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("connections"),
        cbor_enc_array(&csil_v.connections, csil_enc_sync_connection)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SyncConnections from a decoded CBOR value tree.
fn csil_dec_sync_connections(csil_root: &CsilCborValue) -> Result<SyncConnections, CsilCborError> {
    cbor_check_record(csil_root)?;
    let connections = {
        let csil_field = cbor_require(csil_root, "connections")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_sync_connection);
        csil_decode(csil_field)?
    };
    Ok(SyncConnections { connections })
}

/// Encode a SyncConnections to canonical CSIL CBOR bytes.
pub fn encode_sync_connections(csil_v: &SyncConnections) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_sync_connections(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SyncConnections.
pub fn decode_sync_connections(csil_data: &[u8]) -> Result<SyncConnections, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_sync_connections(&csil_root)
}

/// Build the canonical CBOR value tree for a ConnectRemoteRequest.
fn csil_enc_connect_remote_request(
    csil_v: &ConnectRemoteRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(9);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("host"), cbor_text(&csil_v.host)));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("project"), cbor_text(&csil_v.project)));
    csil_entries.push((cbor_text("provider"), cbor_text(&csil_v.provider)));
    if let Some(csil_inner) = &csil_v.create_remote {
        csil_entries.push((cbor_text("create_remote"), cbor_bool(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.inbound_enabled {
        csil_entries.push((cbor_text("inbound_enabled"), cbor_bool(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.outbound_enabled {
        csil_entries.push((cbor_text("outbound_enabled"), cbor_bool(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.automatic_webhook {
        csil_entries.push((cbor_text("automatic_webhook"), cbor_bool(*csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ConnectRemoteRequest from a decoded CBOR value tree.
fn csil_dec_connect_remote_request(
    csil_root: &CsilCborValue,
) -> Result<ConnectRemoteRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let provider = {
        let csil_field = cbor_require(csil_root, "provider")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let host = {
        let csil_field = cbor_require(csil_root, "host")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let project = {
        let csil_field = cbor_require(csil_root, "project")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let create_remote = match cbor_map_get(csil_root, "create_remote") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let automatic_webhook = match cbor_map_get(csil_root, "automatic_webhook") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let inbound_enabled = match cbor_map_get(csil_root, "inbound_enabled") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let outbound_enabled = match cbor_map_get(csil_root, "outbound_enabled") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(ConnectRemoteRequest {
        ctx,
        repo,
        provider,
        host,
        project,
        create_remote,
        automatic_webhook,
        inbound_enabled,
        outbound_enabled,
    })
}

/// Encode a ConnectRemoteRequest to canonical CSIL CBOR bytes.
pub fn encode_connect_remote_request(
    csil_v: &ConnectRemoteRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_connect_remote_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ConnectRemoteRequest.
pub fn decode_connect_remote_request(
    csil_data: &[u8],
) -> Result<ConnectRemoteRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_connect_remote_request(&csil_root)
}

/// Build the canonical CBOR value tree for a SyncConnectionRef.
fn csil_enc_sync_connection_ref(
    csil_v: &SyncConnectionRef,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("connection_id"), cbor_text(&csil_v.connection_id)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SyncConnectionRef from a decoded CBOR value tree.
fn csil_dec_sync_connection_ref(
    csil_root: &CsilCborValue,
) -> Result<SyncConnectionRef, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let connection_id = {
        let csil_field = cbor_require(csil_root, "connection_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(SyncConnectionRef {
        ctx,
        repo,
        connection_id,
    })
}

/// Encode a SyncConnectionRef to canonical CSIL CBOR bytes.
pub fn encode_sync_connection_ref(csil_v: &SyncConnectionRef) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_sync_connection_ref(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SyncConnectionRef.
pub fn decode_sync_connection_ref(csil_data: &[u8]) -> Result<SyncConnectionRef, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_sync_connection_ref(&csil_root)
}

/// Build the canonical CBOR value tree for a UpdateConnectionRequest.
fn csil_enc_update_connection_request(
    csil_v: &UpdateConnectionRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(7);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    if let Some(csil_inner) = &csil_v.paused {
        csil_entries.push((cbor_text("paused"), cbor_bool(*csil_inner)));
    }
    csil_entries.push((cbor_text("connection_id"), cbor_text(&csil_v.connection_id)));
    if let Some(csil_inner) = &csil_v.inbound_enabled {
        csil_entries.push((cbor_text("inbound_enabled"), cbor_bool(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.outbound_enabled {
        csil_entries.push((cbor_text("outbound_enabled"), cbor_bool(*csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.automatic_webhook {
        csil_entries.push((cbor_text("automatic_webhook"), cbor_bool(*csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a UpdateConnectionRequest from a decoded CBOR value tree.
fn csil_dec_update_connection_request(
    csil_root: &CsilCborValue,
) -> Result<UpdateConnectionRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let connection_id = {
        let csil_field = cbor_require(csil_root, "connection_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let paused = match cbor_map_get(csil_root, "paused") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let automatic_webhook = match cbor_map_get(csil_root, "automatic_webhook") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let inbound_enabled = match cbor_map_get(csil_root, "inbound_enabled") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let outbound_enabled = match cbor_map_get(csil_root, "outbound_enabled") {
        Some(csil_field) => {
            let csil_decode = cbor_as_bool;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(UpdateConnectionRequest {
        ctx,
        repo,
        connection_id,
        paused,
        automatic_webhook,
        inbound_enabled,
        outbound_enabled,
    })
}

/// Encode a UpdateConnectionRequest to canonical CSIL CBOR bytes.
pub fn encode_update_connection_request(
    csil_v: &UpdateConnectionRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_update_connection_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a UpdateConnectionRequest.
pub fn decode_update_connection_request(
    csil_data: &[u8],
) -> Result<UpdateConnectionRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_update_connection_request(&csil_root)
}

/// Build the canonical CBOR value tree for a SyncWebhookSecret.
fn csil_enc_sync_webhook_secret(
    csil_v: &SyncWebhookSecret,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("url"), cbor_text(&csil_v.url)));
    csil_entries.push((cbor_text("secret"), cbor_text(&csil_v.secret)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SyncWebhookSecret from a decoded CBOR value tree.
fn csil_dec_sync_webhook_secret(
    csil_root: &CsilCborValue,
) -> Result<SyncWebhookSecret, CsilCborError> {
    cbor_check_record(csil_root)?;
    let url = {
        let csil_field = cbor_require(csil_root, "url")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let secret = {
        let csil_field = cbor_require(csil_root, "secret")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(SyncWebhookSecret { url, secret })
}

/// Encode a SyncWebhookSecret to canonical CSIL CBOR bytes.
pub fn encode_sync_webhook_secret(csil_v: &SyncWebhookSecret) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_sync_webhook_secret(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SyncWebhookSecret.
pub fn decode_sync_webhook_secret(csil_data: &[u8]) -> Result<SyncWebhookSecret, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_sync_webhook_secret(&csil_root)
}

/// Build the canonical CBOR value tree for a SyncPolicy.
fn csil_enc_sync_policy(csil_v: &SyncPolicy) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    if let Some(csil_inner) = &csil_v.resolver_team {
        csil_entries.push((cbor_text("resolver_team"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.preferred_source {
        csil_entries.push((cbor_text("preferred_source"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.resolver_identity {
        csil_entries.push((cbor_text("resolver_identity"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SyncPolicy from a decoded CBOR value tree.
fn csil_dec_sync_policy(csil_root: &CsilCborValue) -> Result<SyncPolicy, CsilCborError> {
    cbor_check_record(csil_root)?;
    let preferred_source = match cbor_map_get(csil_root, "preferred_source") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let resolver_identity = match cbor_map_get(csil_root, "resolver_identity") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let resolver_team = match cbor_map_get(csil_root, "resolver_team") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(SyncPolicy {
        preferred_source,
        resolver_identity,
        resolver_team,
    })
}

/// Encode a SyncPolicy to canonical CSIL CBOR bytes.
pub fn encode_sync_policy(csil_v: &SyncPolicy) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_sync_policy(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SyncPolicy.
pub fn decode_sync_policy(csil_data: &[u8]) -> Result<SyncPolicy, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_sync_policy(&csil_root)
}

/// Build the canonical CBOR value tree for a SetSyncPolicyRequest.
fn csil_enc_set_sync_policy_request(
    csil_v: &SetSyncPolicyRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("policy"), csil_enc_sync_policy(&csil_v.policy)?));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SetSyncPolicyRequest from a decoded CBOR value tree.
fn csil_dec_set_sync_policy_request(
    csil_root: &CsilCborValue,
) -> Result<SetSyncPolicyRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let policy = {
        let csil_field = cbor_require(csil_root, "policy")?;
        let csil_decode = csil_dec_sync_policy;
        csil_decode(csil_field)?
    };
    Ok(SetSyncPolicyRequest { ctx, repo, policy })
}

/// Encode a SetSyncPolicyRequest to canonical CSIL CBOR bytes.
pub fn encode_set_sync_policy_request(
    csil_v: &SetSyncPolicyRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_set_sync_policy_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SetSyncPolicyRequest.
pub fn decode_set_sync_policy_request(
    csil_data: &[u8],
) -> Result<SetSyncPolicyRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_set_sync_policy_request(&csil_root)
}

/// Build the canonical CBOR value tree for a SyncConflict.
fn csil_enc_sync_conflict(csil_v: &SyncConflict) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(6);
    csil_entries.push((cbor_text("id"), cbor_text(&csil_v.id)));
    csil_entries.push((cbor_text("created_at"), cbor_int(csil_v.created_at)));
    csil_entries.push((cbor_text("local_json"), cbor_text(&csil_v.local_json)));
    csil_entries.push((cbor_text("object_key"), cbor_text(&csil_v.object_key)));
    csil_entries.push((cbor_text("remote_json"), cbor_text(&csil_v.remote_json)));
    csil_entries.push((cbor_text("connection_id"), cbor_text(&csil_v.connection_id)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SyncConflict from a decoded CBOR value tree.
fn csil_dec_sync_conflict(csil_root: &CsilCborValue) -> Result<SyncConflict, CsilCborError> {
    cbor_check_record(csil_root)?;
    let id = {
        let csil_field = cbor_require(csil_root, "id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let connection_id = {
        let csil_field = cbor_require(csil_root, "connection_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let object_key = {
        let csil_field = cbor_require(csil_root, "object_key")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let local_json = {
        let csil_field = cbor_require(csil_root, "local_json")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let remote_json = {
        let csil_field = cbor_require(csil_root, "remote_json")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let created_at = {
        let csil_field = cbor_require(csil_root, "created_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    Ok(SyncConflict {
        id,
        connection_id,
        object_key,
        local_json,
        remote_json,
        created_at,
    })
}

/// Encode a SyncConflict to canonical CSIL CBOR bytes.
pub fn encode_sync_conflict(csil_v: &SyncConflict) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_sync_conflict(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SyncConflict.
pub fn decode_sync_conflict(csil_data: &[u8]) -> Result<SyncConflict, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_sync_conflict(&csil_root)
}

/// Build the canonical CBOR value tree for a SyncConflicts.
fn csil_enc_sync_conflicts(csil_v: &SyncConflicts) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("conflicts"),
        cbor_enc_array(&csil_v.conflicts, csil_enc_sync_conflict)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SyncConflicts from a decoded CBOR value tree.
fn csil_dec_sync_conflicts(csil_root: &CsilCborValue) -> Result<SyncConflicts, CsilCborError> {
    cbor_check_record(csil_root)?;
    let conflicts = {
        let csil_field = cbor_require(csil_root, "conflicts")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_sync_conflict);
        csil_decode(csil_field)?
    };
    Ok(SyncConflicts { conflicts })
}

/// Encode a SyncConflicts to canonical CSIL CBOR bytes.
pub fn encode_sync_conflicts(csil_v: &SyncConflicts) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_sync_conflicts(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SyncConflicts.
pub fn decode_sync_conflicts(csil_data: &[u8]) -> Result<SyncConflicts, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_sync_conflicts(&csil_root)
}

/// Build the canonical CBOR value tree for a ResolveSyncConflictRequest.
fn csil_enc_resolve_sync_conflict_request(
    csil_v: &ResolveSyncConflictRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("choice"), cbor_text(&csil_v.choice)));
    csil_entries.push((cbor_text("conflict_id"), cbor_text(&csil_v.conflict_id)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ResolveSyncConflictRequest from a decoded CBOR value tree.
fn csil_dec_resolve_sync_conflict_request(
    csil_root: &CsilCborValue,
) -> Result<ResolveSyncConflictRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let conflict_id = {
        let csil_field = cbor_require(csil_root, "conflict_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let choice = {
        let csil_field = cbor_require(csil_root, "choice")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(ResolveSyncConflictRequest {
        ctx,
        repo,
        conflict_id,
        choice,
    })
}

/// Encode a ResolveSyncConflictRequest to canonical CSIL CBOR bytes.
pub fn encode_resolve_sync_conflict_request(
    csil_v: &ResolveSyncConflictRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_resolve_sync_conflict_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ResolveSyncConflictRequest.
pub fn decode_resolve_sync_conflict_request(
    csil_data: &[u8],
) -> Result<ResolveSyncConflictRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_resolve_sync_conflict_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ProviderLink.
fn csil_enc_provider_link(csil_v: &ProviderLink) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("host"), cbor_text(&csil_v.host)));
    csil_entries.push((cbor_text("login"), cbor_text(&csil_v.login)));
    csil_entries.push((cbor_text("provider"), cbor_text(&csil_v.provider)));
    if let Some(csil_inner) = &csil_v.broken_reason {
        csil_entries.push((cbor_text("broken_reason"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ProviderLink from a decoded CBOR value tree.
fn csil_dec_provider_link(csil_root: &CsilCborValue) -> Result<ProviderLink, CsilCborError> {
    cbor_check_record(csil_root)?;
    let provider = {
        let csil_field = cbor_require(csil_root, "provider")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let host = {
        let csil_field = cbor_require(csil_root, "host")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let login = {
        let csil_field = cbor_require(csil_root, "login")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let broken_reason = match cbor_map_get(csil_root, "broken_reason") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(ProviderLink {
        provider,
        host,
        login,
        broken_reason,
    })
}

/// Encode a ProviderLink to canonical CSIL CBOR bytes.
pub fn encode_provider_link(csil_v: &ProviderLink) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_provider_link(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ProviderLink.
pub fn decode_provider_link(csil_data: &[u8]) -> Result<ProviderLink, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_provider_link(&csil_root)
}

/// Build the canonical CBOR value tree for a ProviderLinks.
fn csil_enc_provider_links(csil_v: &ProviderLinks) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("links"),
        cbor_enc_array(&csil_v.links, csil_enc_provider_link)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ProviderLinks from a decoded CBOR value tree.
fn csil_dec_provider_links(csil_root: &CsilCborValue) -> Result<ProviderLinks, CsilCborError> {
    cbor_check_record(csil_root)?;
    let links = {
        let csil_field = cbor_require(csil_root, "links")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_provider_link);
        csil_decode(csil_field)?
    };
    Ok(ProviderLinks { links })
}

/// Encode a ProviderLinks to canonical CSIL CBOR bytes.
pub fn encode_provider_links(csil_v: &ProviderLinks) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_provider_links(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ProviderLinks.
pub fn decode_provider_links(csil_data: &[u8]) -> Result<ProviderLinks, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_provider_links(&csil_root)
}

/// Build the canonical CBOR value tree for a LinkProviderRequest.
fn csil_enc_link_provider_request(
    csil_v: &LinkProviderRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("host"), cbor_text(&csil_v.host)));
    csil_entries.push((cbor_text("token"), cbor_text(&csil_v.token)));
    csil_entries.push((cbor_text("provider"), cbor_text(&csil_v.provider)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a LinkProviderRequest from a decoded CBOR value tree.
fn csil_dec_link_provider_request(
    csil_root: &CsilCborValue,
) -> Result<LinkProviderRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let provider = {
        let csil_field = cbor_require(csil_root, "provider")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let host = {
        let csil_field = cbor_require(csil_root, "host")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let token = {
        let csil_field = cbor_require(csil_root, "token")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(LinkProviderRequest {
        ctx,
        provider,
        host,
        token,
    })
}

/// Encode a LinkProviderRequest to canonical CSIL CBOR bytes.
pub fn encode_link_provider_request(
    csil_v: &LinkProviderRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_link_provider_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a LinkProviderRequest.
pub fn decode_link_provider_request(
    csil_data: &[u8],
) -> Result<LinkProviderRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_link_provider_request(&csil_root)
}

/// Build the canonical CBOR value tree for a UnlinkProviderRequest.
fn csil_enc_unlink_provider_request(
    csil_v: &UnlinkProviderRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("host"), cbor_text(&csil_v.host)));
    csil_entries.push((cbor_text("provider"), cbor_text(&csil_v.provider)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a UnlinkProviderRequest from a decoded CBOR value tree.
fn csil_dec_unlink_provider_request(
    csil_root: &CsilCborValue,
) -> Result<UnlinkProviderRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let provider = {
        let csil_field = cbor_require(csil_root, "provider")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let host = {
        let csil_field = cbor_require(csil_root, "host")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(UnlinkProviderRequest {
        ctx,
        provider,
        host,
    })
}

/// Encode a UnlinkProviderRequest to canonical CSIL CBOR bytes.
pub fn encode_unlink_provider_request(
    csil_v: &UnlinkProviderRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_unlink_provider_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a UnlinkProviderRequest.
pub fn decode_unlink_provider_request(
    csil_data: &[u8],
) -> Result<UnlinkProviderRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_unlink_provider_request(&csil_root)
}

/// Build the canonical CBOR value tree for a SyncRecord.
fn csil_enc_sync_record(csil_v: &SyncRecord) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("source"), cbor_text(&csil_v.source)));
    csil_entries.push((cbor_text("deleted"), cbor_bool(csil_v.deleted)));
    csil_entries.push((cbor_text("object_key"), cbor_text(&csil_v.object_key)));
    csil_entries.push((cbor_text("payload_json"), cbor_text(&csil_v.payload_json)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SyncRecord from a decoded CBOR value tree.
fn csil_dec_sync_record(csil_root: &CsilCborValue) -> Result<SyncRecord, CsilCborError> {
    cbor_check_record(csil_root)?;
    let object_key = {
        let csil_field = cbor_require(csil_root, "object_key")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let payload_json = {
        let csil_field = cbor_require(csil_root, "payload_json")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let deleted = {
        let csil_field = cbor_require(csil_root, "deleted")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let source = {
        let csil_field = cbor_require(csil_root, "source")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(SyncRecord {
        object_key,
        payload_json,
        deleted,
        source,
    })
}

/// Encode a SyncRecord to canonical CSIL CBOR bytes.
pub fn encode_sync_record(csil_v: &SyncRecord) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_sync_record(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SyncRecord.
pub fn decode_sync_record(csil_data: &[u8]) -> Result<SyncRecord, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_sync_record(&csil_root)
}

/// Build the canonical CBOR value tree for a SyncRecords.
fn csil_enc_sync_records(csil_v: &SyncRecords) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((
        cbor_text("records"),
        cbor_enc_array(&csil_v.records, csil_enc_sync_record)?,
    ));
    if let Some(csil_inner) = &csil_v.next_cursor {
        csil_entries.push((cbor_text("next_cursor"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SyncRecords from a decoded CBOR value tree.
fn csil_dec_sync_records(csil_root: &CsilCborValue) -> Result<SyncRecords, CsilCborError> {
    cbor_check_record(csil_root)?;
    let records = {
        let csil_field = cbor_require(csil_root, "records")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_sync_record);
        csil_decode(csil_field)?
    };
    let next_cursor = match cbor_map_get(csil_root, "next_cursor") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(SyncRecords {
        records,
        next_cursor,
    })
}

/// Encode a SyncRecords to canonical CSIL CBOR bytes.
pub fn encode_sync_records(csil_v: &SyncRecords) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_sync_records(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SyncRecords.
pub fn decode_sync_records(csil_data: &[u8]) -> Result<SyncRecords, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_sync_records(&csil_root)
}

/// Build the canonical CBOR value tree for a SyncRecordsRequest.
fn csil_enc_sync_records_request(
    csil_v: &SyncRecordsRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.page {
        csil_entries.push((cbor_text("page"), csil_enc_page(csil_inner)?));
    }
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SyncRecordsRequest from a decoded CBOR value tree.
fn csil_dec_sync_records_request(
    csil_root: &CsilCborValue,
) -> Result<SyncRecordsRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let page = match cbor_map_get(csil_root, "page") {
        Some(csil_field) => {
            let csil_decode = csil_dec_page;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(SyncRecordsRequest { ctx, repo, page })
}

/// Encode a SyncRecordsRequest to canonical CSIL CBOR bytes.
pub fn encode_sync_records_request(csil_v: &SyncRecordsRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_sync_records_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SyncRecordsRequest.
pub fn decode_sync_records_request(csil_data: &[u8]) -> Result<SyncRecordsRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_sync_records_request(&csil_root)
}

/// Build the canonical CBOR value tree for a EditCommentRequest.
fn csil_enc_edit_comment_request(
    csil_v: &EditCommentRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("body"), cbor_text(&csil_v.body)));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    csil_entries.push((cbor_text("comment_id"), cbor_text(&csil_v.comment_id)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a EditCommentRequest from a decoded CBOR value tree.
fn csil_dec_edit_comment_request(
    csil_root: &CsilCborValue,
) -> Result<EditCommentRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let comment_id = {
        let csil_field = cbor_require(csil_root, "comment_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let body = {
        let csil_field = cbor_require(csil_root, "body")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(EditCommentRequest {
        ctx,
        repo,
        number,
        comment_id,
        body,
    })
}

/// Encode a EditCommentRequest to canonical CSIL CBOR bytes.
pub fn encode_edit_comment_request(csil_v: &EditCommentRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_edit_comment_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a EditCommentRequest.
pub fn decode_edit_comment_request(csil_data: &[u8]) -> Result<EditCommentRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_edit_comment_request(&csil_root)
}

/// Build the canonical CBOR value tree for a DeleteCommentRequest.
fn csil_enc_delete_comment_request(
    csil_v: &DeleteCommentRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    csil_entries.push((cbor_text("comment_id"), cbor_text(&csil_v.comment_id)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a DeleteCommentRequest from a decoded CBOR value tree.
fn csil_dec_delete_comment_request(
    csil_root: &CsilCborValue,
) -> Result<DeleteCommentRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let comment_id = {
        let csil_field = cbor_require(csil_root, "comment_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(DeleteCommentRequest {
        ctx,
        repo,
        number,
        comment_id,
    })
}

/// Encode a DeleteCommentRequest to canonical CSIL CBOR bytes.
pub fn encode_delete_comment_request(
    csil_v: &DeleteCommentRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_delete_comment_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a DeleteCommentRequest.
pub fn decode_delete_comment_request(
    csil_data: &[u8],
) -> Result<DeleteCommentRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_delete_comment_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ServiceAccount.
fn csil_enc_service_account(csil_v: &ServiceAccount) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(7);
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    csil_entries.push((cbor_text("identity"), csil_enc_identity(&csil_v.identity)?));
    csil_entries.push((cbor_text("created_at"), cbor_int(csil_v.created_at)));
    if let Some(csil_inner) = &csil_v.description {
        csil_entries.push((cbor_text("description"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.disabled_at {
        csil_entries.push((cbor_text("disabled_at"), cbor_int(*csil_inner)));
    }
    csil_entries.push((cbor_text("active_tokens"), cbor_uint(csil_v.active_tokens)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ServiceAccount from a decoded CBOR value tree.
fn csil_dec_service_account(csil_root: &CsilCborValue) -> Result<ServiceAccount, CsilCborError> {
    cbor_check_record(csil_root)?;
    let identity = {
        let csil_field = cbor_require(csil_root, "identity")?;
        let csil_decode = csil_dec_identity;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let description = match cbor_map_get(csil_root, "description") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let created_at = {
        let csil_field = cbor_require(csil_root, "created_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let disabled_at = match cbor_map_get(csil_root, "disabled_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let active_tokens = {
        let csil_field = cbor_require(csil_root, "active_tokens")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    Ok(ServiceAccount {
        identity,
        org,
        name,
        description,
        created_at,
        disabled_at,
        active_tokens,
    })
}

/// Encode a ServiceAccount to canonical CSIL CBOR bytes.
pub fn encode_service_account(csil_v: &ServiceAccount) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_service_account(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ServiceAccount.
pub fn decode_service_account(csil_data: &[u8]) -> Result<ServiceAccount, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_service_account(&csil_root)
}

/// Build the canonical CBOR value tree for a CreateServiceAccountRequest.
fn csil_enc_create_service_account_request(
    csil_v: &CreateServiceAccountRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    if let Some(csil_inner) = &csil_v.description {
        csil_entries.push((cbor_text("description"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a CreateServiceAccountRequest from a decoded CBOR value tree.
fn csil_dec_create_service_account_request(
    csil_root: &CsilCborValue,
) -> Result<CreateServiceAccountRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let description = match cbor_map_get(csil_root, "description") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(CreateServiceAccountRequest {
        ctx,
        org,
        name,
        description,
    })
}

/// Encode a CreateServiceAccountRequest to canonical CSIL CBOR bytes.
pub fn encode_create_service_account_request(
    csil_v: &CreateServiceAccountRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_create_service_account_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a CreateServiceAccountRequest.
pub fn decode_create_service_account_request(
    csil_data: &[u8],
) -> Result<CreateServiceAccountRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_create_service_account_request(&csil_root)
}

/// Build the canonical CBOR value tree for a ServiceAccountRef.
fn csil_enc_service_account_ref(
    csil_v: &ServiceAccountRef,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ServiceAccountRef from a decoded CBOR value tree.
fn csil_dec_service_account_ref(
    csil_root: &CsilCborValue,
) -> Result<ServiceAccountRef, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(ServiceAccountRef { ctx, org, name })
}

/// Encode a ServiceAccountRef to canonical CSIL CBOR bytes.
pub fn encode_service_account_ref(csil_v: &ServiceAccountRef) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_service_account_ref(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ServiceAccountRef.
pub fn decode_service_account_ref(csil_data: &[u8]) -> Result<ServiceAccountRef, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_service_account_ref(&csil_root)
}

/// Build the canonical CBOR value tree for a ListServiceAccountsResponse.
fn csil_enc_list_service_accounts_response(
    csil_v: &ListServiceAccountsResponse,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("accounts"),
        cbor_enc_array(&csil_v.accounts, csil_enc_service_account)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ListServiceAccountsResponse from a decoded CBOR value tree.
fn csil_dec_list_service_accounts_response(
    csil_root: &CsilCborValue,
) -> Result<ListServiceAccountsResponse, CsilCborError> {
    cbor_check_record(csil_root)?;
    let accounts = {
        let csil_field = cbor_require(csil_root, "accounts")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_service_account);
        csil_decode(csil_field)?
    };
    Ok(ListServiceAccountsResponse { accounts })
}

/// Encode a ListServiceAccountsResponse to canonical CSIL CBOR bytes.
pub fn encode_list_service_accounts_response(
    csil_v: &ListServiceAccountsResponse,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_list_service_accounts_response(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ListServiceAccountsResponse.
pub fn decode_list_service_accounts_response(
    csil_data: &[u8],
) -> Result<ListServiceAccountsResponse, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_list_service_accounts_response(&csil_root)
}

/// Build the canonical CBOR value tree for a CreateServiceAccountTokenRequest.
fn csil_enc_create_service_account_token_request(
    csil_v: &CreateServiceAccountTokenRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(7);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    csil_entries.push((
        cbor_text("scopes"),
        cbor_enc_array(&csil_v.scopes, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    if let Some(csil_inner) = &csil_v.expires_at {
        csil_entries.push((cbor_text("expires_at"), cbor_int(*csil_inner)));
    }
    csil_entries.push((cbor_text("token_name"), cbor_text(&csil_v.token_name)));
    if let Some(csil_inner) = &csil_v.client_label {
        csil_entries.push((cbor_text("client_label"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a CreateServiceAccountTokenRequest from a decoded CBOR value tree.
fn csil_dec_create_service_account_token_request(
    csil_root: &CsilCborValue,
) -> Result<CreateServiceAccountTokenRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let token_name = {
        let csil_field = cbor_require(csil_root, "token_name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let scopes = {
        let csil_field = cbor_require(csil_root, "scopes")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let client_label = match cbor_map_get(csil_root, "client_label") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let expires_at = match cbor_map_get(csil_root, "expires_at") {
        Some(csil_field) => {
            let csil_decode = cbor_as_i64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(CreateServiceAccountTokenRequest {
        ctx,
        org,
        name,
        token_name,
        scopes,
        client_label,
        expires_at,
    })
}

/// Encode a CreateServiceAccountTokenRequest to canonical CSIL CBOR bytes.
pub fn encode_create_service_account_token_request(
    csil_v: &CreateServiceAccountTokenRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_create_service_account_token_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a CreateServiceAccountTokenRequest.
pub fn decode_create_service_account_token_request(
    csil_data: &[u8],
) -> Result<CreateServiceAccountTokenRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_create_service_account_token_request(&csil_root)
}

/// Build the canonical CBOR value tree for a RevokeServiceAccountTokenRequest.
fn csil_enc_revoke_service_account_token_request(
    csil_v: &RevokeServiceAccountTokenRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("org"), cbor_text(&csil_v.org)));
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    csil_entries.push((cbor_text("token_id"), cbor_text(&csil_v.token_id)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a RevokeServiceAccountTokenRequest from a decoded CBOR value tree.
fn csil_dec_revoke_service_account_token_request(
    csil_root: &CsilCborValue,
) -> Result<RevokeServiceAccountTokenRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let org = {
        let csil_field = cbor_require(csil_root, "org")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let token_id = {
        let csil_field = cbor_require(csil_root, "token_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(RevokeServiceAccountTokenRequest {
        ctx,
        org,
        name,
        token_id,
    })
}

/// Encode a RevokeServiceAccountTokenRequest to canonical CSIL CBOR bytes.
pub fn encode_revoke_service_account_token_request(
    csil_v: &RevokeServiceAccountTokenRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_revoke_service_account_token_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a RevokeServiceAccountTokenRequest.
pub fn decode_revoke_service_account_token_request(
    csil_data: &[u8],
) -> Result<RevokeServiceAccountTokenRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_revoke_service_account_token_request(&csil_root)
}

/// Build the canonical CBOR value tree for a InstanceRoleGrant.
fn csil_enc_instance_role_grant(
    csil_v: &InstanceRoleGrant,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("role"), cbor_text(&csil_v.role)));
    csil_entries.push((cbor_text("source"), cbor_text(&csil_v.source)));
    csil_entries.push((cbor_text("identity"), csil_enc_identity(&csil_v.identity)?));
    csil_entries.push((cbor_text("granted_at"), cbor_int(csil_v.granted_at)));
    if let Some(csil_inner) = &csil_v.granted_by {
        csil_entries.push((cbor_text("granted_by"), csil_enc_identity(csil_inner)?));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a InstanceRoleGrant from a decoded CBOR value tree.
fn csil_dec_instance_role_grant(
    csil_root: &CsilCborValue,
) -> Result<InstanceRoleGrant, CsilCborError> {
    cbor_check_record(csil_root)?;
    let identity = {
        let csil_field = cbor_require(csil_root, "identity")?;
        let csil_decode = csil_dec_identity;
        csil_decode(csil_field)?
    };
    let role = {
        let csil_field = cbor_require(csil_root, "role")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let source = {
        let csil_field = cbor_require(csil_root, "source")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let granted_by = match cbor_map_get(csil_root, "granted_by") {
        Some(csil_field) => {
            let csil_decode = csil_dec_identity;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let granted_at = {
        let csil_field = cbor_require(csil_root, "granted_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    Ok(InstanceRoleGrant {
        identity,
        role,
        source,
        granted_by,
        granted_at,
    })
}

/// Encode a InstanceRoleGrant to canonical CSIL CBOR bytes.
pub fn encode_instance_role_grant(csil_v: &InstanceRoleGrant) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_instance_role_grant(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a InstanceRoleGrant.
pub fn decode_instance_role_grant(csil_data: &[u8]) -> Result<InstanceRoleGrant, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_instance_role_grant(&csil_root)
}

/// Build the canonical CBOR value tree for a InstanceRoleList.
fn csil_enc_instance_role_list(csil_v: &InstanceRoleList) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((
        cbor_text("grants"),
        cbor_enc_array(&csil_v.grants, csil_enc_instance_role_grant)?,
    ));
    csil_entries.push((
        cbor_text("configured_admins"),
        cbor_enc_array(&csil_v.configured_admins, |csil_elem| {
            Ok(cbor_text(csil_elem))
        })?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a InstanceRoleList from a decoded CBOR value tree.
fn csil_dec_instance_role_list(
    csil_root: &CsilCborValue,
) -> Result<InstanceRoleList, CsilCborError> {
    cbor_check_record(csil_root)?;
    let grants = {
        let csil_field = cbor_require(csil_root, "grants")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_instance_role_grant);
        csil_decode(csil_field)?
    };
    let configured_admins = {
        let csil_field = cbor_require(csil_root, "configured_admins")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    Ok(InstanceRoleList {
        grants,
        configured_admins,
    })
}

/// Encode a InstanceRoleList to canonical CSIL CBOR bytes.
pub fn encode_instance_role_list(csil_v: &InstanceRoleList) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_instance_role_list(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a InstanceRoleList.
pub fn decode_instance_role_list(csil_data: &[u8]) -> Result<InstanceRoleList, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_instance_role_list(&csil_root)
}

/// Build the canonical CBOR value tree for a SetInstanceRoleRequest.
fn csil_enc_set_instance_role_request(
    csil_v: &SetInstanceRoleRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("role"), cbor_text(&csil_v.role)));
    csil_entries.push((cbor_text("identity"), cbor_text(&csil_v.identity)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SetInstanceRoleRequest from a decoded CBOR value tree.
fn csil_dec_set_instance_role_request(
    csil_root: &CsilCborValue,
) -> Result<SetInstanceRoleRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let identity = {
        let csil_field = cbor_require(csil_root, "identity")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let role = {
        let csil_field = cbor_require(csil_root, "role")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(SetInstanceRoleRequest {
        ctx,
        identity,
        role,
    })
}

/// Encode a SetInstanceRoleRequest to canonical CSIL CBOR bytes.
pub fn encode_set_instance_role_request(
    csil_v: &SetInstanceRoleRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_set_instance_role_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SetInstanceRoleRequest.
pub fn decode_set_instance_role_request(
    csil_data: &[u8],
) -> Result<SetInstanceRoleRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_set_instance_role_request(&csil_root)
}

/// Build the canonical CBOR value tree for a RemoveInstanceRoleRequest.
fn csil_enc_remove_instance_role_request(
    csil_v: &RemoveInstanceRoleRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("identity"), cbor_text(&csil_v.identity)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a RemoveInstanceRoleRequest from a decoded CBOR value tree.
fn csil_dec_remove_instance_role_request(
    csil_root: &CsilCborValue,
) -> Result<RemoveInstanceRoleRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let identity = {
        let csil_field = cbor_require(csil_root, "identity")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(RemoveInstanceRoleRequest { ctx, identity })
}

/// Encode a RemoveInstanceRoleRequest to canonical CSIL CBOR bytes.
pub fn encode_remove_instance_role_request(
    csil_v: &RemoveInstanceRoleRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_remove_instance_role_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a RemoveInstanceRoleRequest.
pub fn decode_remove_instance_role_request(
    csil_data: &[u8],
) -> Result<RemoveInstanceRoleRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_remove_instance_role_request(&csil_root)
}

/// Build the canonical CBOR value tree for a AuditSettings.
fn csil_enc_audit_settings(csil_v: &AuditSettings) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("schedule"), cbor_text(&csil_v.schedule)));
    csil_entries.push((
        cbor_text("parallelism_multiplier"),
        cbor_uint(csil_v.parallelism_multiplier),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a AuditSettings from a decoded CBOR value tree.
fn csil_dec_audit_settings(csil_root: &CsilCborValue) -> Result<AuditSettings, CsilCborError> {
    cbor_check_record(csil_root)?;
    let schedule = {
        let csil_field = cbor_require(csil_root, "schedule")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let parallelism_multiplier = {
        let csil_field = cbor_require(csil_root, "parallelism_multiplier")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    Ok(AuditSettings {
        schedule,
        parallelism_multiplier,
    })
}

/// Encode a AuditSettings to canonical CSIL CBOR bytes.
pub fn encode_audit_settings(csil_v: &AuditSettings) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_audit_settings(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a AuditSettings.
pub fn decode_audit_settings(csil_data: &[u8]) -> Result<AuditSettings, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_audit_settings(&csil_root)
}

/// Build the canonical CBOR value tree for a SetAuditSettingsRequest.
fn csil_enc_set_audit_settings_request(
    csil_v: &SetAuditSettingsRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    if let Some(csil_inner) = &csil_v.schedule {
        csil_entries.push((cbor_text("schedule"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.parallelism_multiplier {
        csil_entries.push((cbor_text("parallelism_multiplier"), cbor_uint(*csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SetAuditSettingsRequest from a decoded CBOR value tree.
fn csil_dec_set_audit_settings_request(
    csil_root: &CsilCborValue,
) -> Result<SetAuditSettingsRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let schedule = match cbor_map_get(csil_root, "schedule") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let parallelism_multiplier = match cbor_map_get(csil_root, "parallelism_multiplier") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(SetAuditSettingsRequest {
        ctx,
        schedule,
        parallelism_multiplier,
    })
}

/// Encode a SetAuditSettingsRequest to canonical CSIL CBOR bytes.
pub fn encode_set_audit_settings_request(
    csil_v: &SetAuditSettingsRequest,
) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_set_audit_settings_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SetAuditSettingsRequest.
pub fn decode_set_audit_settings_request(
    csil_data: &[u8],
) -> Result<SetAuditSettingsRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_set_audit_settings_request(&csil_root)
}

/// Build the canonical CBOR value tree for a FedHello.
fn csil_enc_fed_hello(csil_v: &FedHello) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(9);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("nonce"), cbor_bytes(&csil_v.nonce)));
    csil_entries.push((cbor_text("key_id"), cbor_text(&csil_v.key_id)));
    csil_entries.push((cbor_text("instance"), cbor_text(&csil_v.instance)));
    csil_entries.push((cbor_text("signature"), cbor_bytes(&csil_v.signature)));
    csil_entries.push((cbor_text("timestamp"), cbor_int(csil_v.timestamp)));
    csil_entries.push((cbor_text("instance_id"), cbor_text(&csil_v.instance_id)));
    csil_entries.push((
        cbor_text("capabilities"),
        csil_enc_fed_capabilities(&csil_v.capabilities)?,
    ));
    csil_entries.push((
        cbor_text("instance_identity"),
        cbor_text(&csil_v.instance_identity),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a FedHello from a decoded CBOR value tree.
fn csil_dec_fed_hello(csil_root: &CsilCborValue) -> Result<FedHello, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let instance = {
        let csil_field = cbor_require(csil_root, "instance")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let instance_identity = {
        let csil_field = cbor_require(csil_root, "instance_identity")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let instance_id = {
        let csil_field = cbor_require(csil_root, "instance_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let key_id = {
        let csil_field = cbor_require(csil_root, "key_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let nonce = {
        let csil_field = cbor_require(csil_root, "nonce")?;
        let csil_decode = cbor_as_bytes;
        csil_decode(csil_field)?
    };
    let timestamp = {
        let csil_field = cbor_require(csil_root, "timestamp")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let signature = {
        let csil_field = cbor_require(csil_root, "signature")?;
        let csil_decode = cbor_as_bytes;
        csil_decode(csil_field)?
    };
    let capabilities = {
        let csil_field = cbor_require(csil_root, "capabilities")?;
        let csil_decode = csil_dec_fed_capabilities;
        csil_decode(csil_field)?
    };
    Ok(FedHello {
        ctx,
        instance,
        instance_identity,
        instance_id,
        key_id,
        nonce,
        timestamp,
        signature,
        capabilities,
    })
}

/// Encode a FedHello to canonical CSIL CBOR bytes.
pub fn encode_fed_hello(csil_v: &FedHello) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_fed_hello(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a FedHello.
pub fn decode_fed_hello(csil_data: &[u8]) -> Result<FedHello, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_fed_hello(&csil_root)
}

/// Build the canonical CBOR value tree for a FedCapabilities.
fn csil_enc_fed_capabilities(csil_v: &FedCapabilities) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(4);
    csil_entries.push((
        cbor_text("vcs_types"),
        cbor_enc_array(&csil_v.vcs_types, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    csil_entries.push((
        cbor_text("event_kinds"),
        cbor_enc_array(&csil_v.event_kinds, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    csil_entries.push((
        cbor_text("max_frame_bytes"),
        cbor_uint(csil_v.max_frame_bytes),
    ));
    csil_entries.push((
        cbor_text("protocol_versions"),
        cbor_enc_array(&csil_v.protocol_versions, |csil_elem| {
            Ok(cbor_text(csil_elem))
        })?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a FedCapabilities from a decoded CBOR value tree.
fn csil_dec_fed_capabilities(csil_root: &CsilCborValue) -> Result<FedCapabilities, CsilCborError> {
    cbor_check_record(csil_root)?;
    let protocol_versions = {
        let csil_field = cbor_require(csil_root, "protocol_versions")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let vcs_types = {
        let csil_field = cbor_require(csil_root, "vcs_types")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let event_kinds = {
        let csil_field = cbor_require(csil_root, "event_kinds")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let max_frame_bytes = {
        let csil_field = cbor_require(csil_root, "max_frame_bytes")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    Ok(FedCapabilities {
        protocol_versions,
        vcs_types,
        event_kinds,
        max_frame_bytes,
    })
}

/// Encode a FedCapabilities to canonical CSIL CBOR bytes.
pub fn encode_fed_capabilities(csil_v: &FedCapabilities) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_fed_capabilities(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a FedCapabilities.
pub fn decode_fed_capabilities(csil_data: &[u8]) -> Result<FedCapabilities, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_fed_capabilities(&csil_root)
}

/// Build the canonical CBOR value tree for a FedHelloAck.
fn csil_enc_fed_hello_ack(csil_v: &FedHelloAck) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(10);
    csil_entries.push((cbor_text("nonce"), cbor_bytes(&csil_v.nonce)));
    csil_entries.push((cbor_text("key_id"), cbor_text(&csil_v.key_id)));
    csil_entries.push((cbor_text("instance"), cbor_text(&csil_v.instance)));
    csil_entries.push((cbor_text("signature"), cbor_bytes(&csil_v.signature)));
    csil_entries.push((cbor_text("timestamp"), cbor_int(csil_v.timestamp)));
    csil_entries.push((cbor_text("expires_at"), cbor_int(csil_v.expires_at)));
    csil_entries.push((cbor_text("instance_id"), cbor_text(&csil_v.instance_id)));
    csil_entries.push((
        cbor_text("capabilities"),
        csil_enc_fed_capabilities(&csil_v.capabilities)?,
    ));
    csil_entries.push((
        cbor_text("instance_identity"),
        cbor_text(&csil_v.instance_identity),
    ));
    csil_entries.push((
        cbor_text("peer_session_token"),
        cbor_text(&csil_v.peer_session_token),
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a FedHelloAck from a decoded CBOR value tree.
fn csil_dec_fed_hello_ack(csil_root: &CsilCborValue) -> Result<FedHelloAck, CsilCborError> {
    cbor_check_record(csil_root)?;
    let instance = {
        let csil_field = cbor_require(csil_root, "instance")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let instance_identity = {
        let csil_field = cbor_require(csil_root, "instance_identity")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let instance_id = {
        let csil_field = cbor_require(csil_root, "instance_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let key_id = {
        let csil_field = cbor_require(csil_root, "key_id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let nonce = {
        let csil_field = cbor_require(csil_root, "nonce")?;
        let csil_decode = cbor_as_bytes;
        csil_decode(csil_field)?
    };
    let timestamp = {
        let csil_field = cbor_require(csil_root, "timestamp")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let signature = {
        let csil_field = cbor_require(csil_root, "signature")?;
        let csil_decode = cbor_as_bytes;
        csil_decode(csil_field)?
    };
    let capabilities = {
        let csil_field = cbor_require(csil_root, "capabilities")?;
        let csil_decode = csil_dec_fed_capabilities;
        csil_decode(csil_field)?
    };
    let peer_session_token = {
        let csil_field = cbor_require(csil_root, "peer_session_token")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let expires_at = {
        let csil_field = cbor_require(csil_root, "expires_at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    Ok(FedHelloAck {
        instance,
        instance_identity,
        instance_id,
        key_id,
        nonce,
        timestamp,
        signature,
        capabilities,
        peer_session_token,
        expires_at,
    })
}

/// Encode a FedHelloAck to canonical CSIL CBOR bytes.
pub fn encode_fed_hello_ack(csil_v: &FedHelloAck) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_fed_hello_ack(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a FedHelloAck.
pub fn decode_fed_hello_ack(csil_data: &[u8]) -> Result<FedHelloAck, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_fed_hello_ack(&csil_root)
}

/// Build the canonical CBOR value tree for a VerifyHeadRequest.
fn csil_enc_verify_head_request(
    csil_v: &VerifyHeadRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("ref"), cbor_text(&csil_v.r#ref)));
    csil_entries.push((cbor_text("sha"), cbor_text(&csil_v.sha)));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("on_behalf_of"), cbor_text(&csil_v.on_behalf_of)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a VerifyHeadRequest from a decoded CBOR value tree.
fn csil_dec_verify_head_request(
    csil_root: &CsilCborValue,
) -> Result<VerifyHeadRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let r#ref = {
        let csil_field = cbor_require(csil_root, "ref")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let sha = {
        let csil_field = cbor_require(csil_root, "sha")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let on_behalf_of = {
        let csil_field = cbor_require(csil_root, "on_behalf_of")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(VerifyHeadRequest {
        ctx,
        repo,
        r#ref,
        sha,
        on_behalf_of,
    })
}

/// Encode a VerifyHeadRequest to canonical CSIL CBOR bytes.
pub fn encode_verify_head_request(csil_v: &VerifyHeadRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_verify_head_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a VerifyHeadRequest.
pub fn decode_verify_head_request(csil_data: &[u8]) -> Result<VerifyHeadRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_verify_head_request(&csil_root)
}

/// Build the canonical CBOR value tree for a HeadQuery.
fn csil_enc_head_query(csil_v: &HeadQuery) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ctx"), csil_enc_ctx(&csil_v.ctx)?));
    csil_entries.push((cbor_text("ref"), cbor_text(&csil_v.r#ref)));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a HeadQuery from a decoded CBOR value tree.
fn csil_dec_head_query(csil_root: &CsilCborValue) -> Result<HeadQuery, CsilCborError> {
    cbor_check_record(csil_root)?;
    let ctx = {
        let csil_field = cbor_require(csil_root, "ctx")?;
        let csil_decode = csil_dec_ctx;
        csil_decode(csil_field)?
    };
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let r#ref = {
        let csil_field = cbor_require(csil_root, "ref")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(HeadQuery { ctx, repo, r#ref })
}

/// Encode a HeadQuery to canonical CSIL CBOR bytes.
pub fn encode_head_query(csil_v: &HeadQuery) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_head_query(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a HeadQuery.
pub fn decode_head_query(csil_data: &[u8]) -> Result<HeadQuery, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_head_query(&csil_root)
}

/// Build the canonical CBOR value tree for a HeadInfo.
fn csil_enc_head_info(csil_v: &HeadInfo) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(6);
    csil_entries.push((cbor_text("ref"), cbor_text(&csil_v.r#ref)));
    csil_entries.push((cbor_text("sha"), cbor_text(&csil_v.sha)));
    csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(&csil_v.repo)?));
    csil_entries.push((cbor_text("as_of"), cbor_int(csil_v.as_of)));
    csil_entries.push((cbor_text("exists"), cbor_bool(csil_v.exists)));
    csil_entries.push((cbor_text("readable"), cbor_bool(csil_v.readable)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a HeadInfo from a decoded CBOR value tree.
fn csil_dec_head_info(csil_root: &CsilCborValue) -> Result<HeadInfo, CsilCborError> {
    cbor_check_record(csil_root)?;
    let repo = {
        let csil_field = cbor_require(csil_root, "repo")?;
        let csil_decode = csil_dec_repo_ref;
        csil_decode(csil_field)?
    };
    let r#ref = {
        let csil_field = cbor_require(csil_root, "ref")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let sha = {
        let csil_field = cbor_require(csil_root, "sha")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let exists = {
        let csil_field = cbor_require(csil_root, "exists")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let readable = {
        let csil_field = cbor_require(csil_root, "readable")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let as_of = {
        let csil_field = cbor_require(csil_root, "as_of")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    Ok(HeadInfo {
        repo,
        r#ref,
        sha,
        exists,
        readable,
        as_of,
    })
}

/// Encode a HeadInfo to canonical CSIL CBOR bytes.
pub fn encode_head_info(csil_v: &HeadInfo) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_head_info(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a HeadInfo.
pub fn decode_head_info(csil_data: &[u8]) -> Result<HeadInfo, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_head_info(&csil_root)
}

/// Build the canonical CBOR value tree for a CommitSummary.
fn csil_enc_commit_summary(csil_v: &CommitSummary) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("id"), cbor_text(&csil_v.id)));
    csil_entries.push((cbor_text("signature"), cbor_text(&csil_v.signature)));
    csil_entries.push((cbor_text("author_name"), cbor_text(&csil_v.author_name)));
    csil_entries.push((cbor_text("author_email"), cbor_text(&csil_v.author_email)));
    csil_entries.push((cbor_text("message_head"), cbor_text(&csil_v.message_head)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a CommitSummary from a decoded CBOR value tree.
fn csil_dec_commit_summary(csil_root: &CsilCborValue) -> Result<CommitSummary, CsilCborError> {
    cbor_check_record(csil_root)?;
    let id = {
        let csil_field = cbor_require(csil_root, "id")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let author_name = {
        let csil_field = cbor_require(csil_root, "author_name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let author_email = {
        let csil_field = cbor_require(csil_root, "author_email")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let message_head = {
        let csil_field = cbor_require(csil_root, "message_head")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let signature = {
        let csil_field = cbor_require(csil_root, "signature")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(CommitSummary {
        id,
        author_name,
        author_email,
        message_head,
        signature,
    })
}

/// Encode a CommitSummary to canonical CSIL CBOR bytes.
pub fn encode_commit_summary(csil_v: &CommitSummary) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_commit_summary(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a CommitSummary.
pub fn decode_commit_summary(csil_data: &[u8]) -> Result<CommitSummary, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_commit_summary(&csil_root)
}

/// Build the canonical CBOR value tree for a PushPayload.
fn csil_enc_push_payload(csil_v: &PushPayload) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("ref"), cbor_text(&csil_v.r#ref)));
    csil_entries.push((cbor_text("after"), cbor_text(&csil_v.after)));
    csil_entries.push((cbor_text("before"), cbor_text(&csil_v.before)));
    csil_entries.push((cbor_text("forced"), cbor_bool(csil_v.forced)));
    csil_entries.push((
        cbor_text("commits"),
        cbor_enc_array(&csil_v.commits, csil_enc_commit_summary)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a PushPayload from a decoded CBOR value tree.
fn csil_dec_push_payload(csil_root: &CsilCborValue) -> Result<PushPayload, CsilCborError> {
    cbor_check_record(csil_root)?;
    let r#ref = {
        let csil_field = cbor_require(csil_root, "ref")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let before = {
        let csil_field = cbor_require(csil_root, "before")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let after = {
        let csil_field = cbor_require(csil_root, "after")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let forced = {
        let csil_field = cbor_require(csil_root, "forced")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let commits = {
        let csil_field = cbor_require(csil_root, "commits")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, csil_dec_commit_summary);
        csil_decode(csil_field)?
    };
    Ok(PushPayload {
        r#ref,
        before,
        after,
        forced,
        commits,
    })
}

/// Encode a PushPayload to canonical CSIL CBOR bytes.
pub fn encode_push_payload(csil_v: &PushPayload) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_push_payload(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a PushPayload.
pub fn decode_push_payload(csil_data: &[u8]) -> Result<PushPayload, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_push_payload(&csil_root)
}

/// Build the canonical CBOR value tree for a RefPayload.
fn csil_enc_ref_payload(csil_v: &RefPayload) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    csil_entries.push((cbor_text("ref"), cbor_text(&csil_v.r#ref)));
    if let Some(csil_inner) = &csil_v.after {
        csil_entries.push((cbor_text("after"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.before {
        csil_entries.push((cbor_text("before"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a RefPayload from a decoded CBOR value tree.
fn csil_dec_ref_payload(csil_root: &CsilCborValue) -> Result<RefPayload, CsilCborError> {
    cbor_check_record(csil_root)?;
    let r#ref = {
        let csil_field = cbor_require(csil_root, "ref")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let before = match cbor_map_get(csil_root, "before") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let after = match cbor_map_get(csil_root, "after") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(RefPayload {
        r#ref,
        before,
        after,
    })
}

/// Encode a RefPayload to canonical CSIL CBOR bytes.
pub fn encode_ref_payload(csil_v: &RefPayload) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_ref_payload(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a RefPayload.
pub fn decode_ref_payload(csil_data: &[u8]) -> Result<RefPayload, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_ref_payload(&csil_root)
}

/// Build the canonical CBOR value tree for a PrPayload.
fn csil_enc_pr_payload(csil_v: &PrPayload) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(15);
    if let Some(csil_inner) = &csil_v.label {
        csil_entries.push((cbor_text("label"), csil_enc_label(csil_inner)?));
    }
    if let Some(csil_inner) = &csil_v.state {
        csil_entries.push((cbor_text("state"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    if let Some(csil_inner) = &csil_v.review {
        csil_entries.push((cbor_text("review"), csil_enc_review(csil_inner)?));
    }
    if let Some(csil_inner) = &csil_v.comment {
        csil_entries.push((cbor_text("comment"), csil_enc_comment(csil_inner)?));
    }
    if let Some(csil_inner) = &csil_v.assignee {
        csil_entries.push((cbor_text("assignee"), csil_enc_identity(csil_inner)?));
    }
    if let Some(csil_inner) = &csil_v.base_ref {
        csil_entries.push((cbor_text("base_ref"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.base_sha {
        csil_entries.push((cbor_text("base_sha"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.head_sha {
        csil_entries.push((cbor_text("head_sha"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.merge_sha {
        csil_entries.push((cbor_text("merge_sha"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.review_id {
        csil_entries.push((cbor_text("review_id"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.comment_id {
        csil_entries.push((cbor_text("comment_id"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.merge_kind {
        csil_entries.push((cbor_text("merge_kind"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.pull_request {
        csil_entries.push((
            cbor_text("pull_request"),
            csil_enc_pull_request(csil_inner)?,
        ));
    }
    if let Some(csil_inner) = &csil_v.requested_reviewer {
        csil_entries.push((
            cbor_text("requested_reviewer"),
            csil_enc_identity(csil_inner)?,
        ));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a PrPayload from a decoded CBOR value tree.
fn csil_dec_pr_payload(csil_root: &CsilCborValue) -> Result<PrPayload, CsilCborError> {
    cbor_check_record(csil_root)?;
    let base_sha = match cbor_map_get(csil_root, "base_sha") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let merge_sha = match cbor_map_get(csil_root, "merge_sha") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let head_sha = match cbor_map_get(csil_root, "head_sha") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let base_ref = match cbor_map_get(csil_root, "base_ref") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let state = match cbor_map_get(csil_root, "state") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let merge_kind = match cbor_map_get(csil_root, "merge_kind") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let comment_id = match cbor_map_get(csil_root, "comment_id") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let review_id = match cbor_map_get(csil_root, "review_id") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let pull_request = match cbor_map_get(csil_root, "pull_request") {
        Some(csil_field) => {
            let csil_decode = csil_dec_pull_request;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let review = match cbor_map_get(csil_root, "review") {
        Some(csil_field) => {
            let csil_decode = csil_dec_review;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let comment = match cbor_map_get(csil_root, "comment") {
        Some(csil_field) => {
            let csil_decode = csil_dec_comment;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let label = match cbor_map_get(csil_root, "label") {
        Some(csil_field) => {
            let csil_decode = csil_dec_label;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let assignee = match cbor_map_get(csil_root, "assignee") {
        Some(csil_field) => {
            let csil_decode = csil_dec_identity;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let requested_reviewer = match cbor_map_get(csil_root, "requested_reviewer") {
        Some(csil_field) => {
            let csil_decode = csil_dec_identity;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(PrPayload {
        base_sha,
        merge_sha,
        number,
        head_sha,
        base_ref,
        state,
        merge_kind,
        comment_id,
        review_id,
        pull_request,
        review,
        comment,
        label,
        assignee,
        requested_reviewer,
    })
}

/// Encode a PrPayload to canonical CSIL CBOR bytes.
pub fn encode_pr_payload(csil_v: &PrPayload) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_pr_payload(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a PrPayload.
pub fn decode_pr_payload(csil_data: &[u8]) -> Result<PrPayload, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_pr_payload(&csil_root)
}

/// Build the canonical CBOR value tree for a IssuePayload.
fn csil_enc_issue_payload(csil_v: &IssuePayload) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(6);
    if let Some(csil_inner) = &csil_v.issue {
        csil_entries.push((cbor_text("issue"), csil_enc_issue(csil_inner)?));
    }
    if let Some(csil_inner) = &csil_v.label {
        csil_entries.push((cbor_text("label"), csil_enc_label(csil_inner)?));
    }
    csil_entries.push((cbor_text("number"), cbor_uint(csil_v.number)));
    if let Some(csil_inner) = &csil_v.comment {
        csil_entries.push((cbor_text("comment"), csil_enc_comment(csil_inner)?));
    }
    if let Some(csil_inner) = &csil_v.assignee {
        csil_entries.push((cbor_text("assignee"), csil_enc_identity(csil_inner)?));
    }
    if let Some(csil_inner) = &csil_v.comment_id {
        csil_entries.push((cbor_text("comment_id"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a IssuePayload from a decoded CBOR value tree.
fn csil_dec_issue_payload(csil_root: &CsilCborValue) -> Result<IssuePayload, CsilCborError> {
    cbor_check_record(csil_root)?;
    let number = {
        let csil_field = cbor_require(csil_root, "number")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let issue = match cbor_map_get(csil_root, "issue") {
        Some(csil_field) => {
            let csil_decode = csil_dec_issue;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let comment_id = match cbor_map_get(csil_root, "comment_id") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let comment = match cbor_map_get(csil_root, "comment") {
        Some(csil_field) => {
            let csil_decode = csil_dec_comment;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let label = match cbor_map_get(csil_root, "label") {
        Some(csil_field) => {
            let csil_decode = csil_dec_label;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let assignee = match cbor_map_get(csil_root, "assignee") {
        Some(csil_field) => {
            let csil_decode = csil_dec_identity;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(IssuePayload {
        number,
        issue,
        comment_id,
        comment,
        label,
        assignee,
    })
}

/// Encode a IssuePayload to canonical CSIL CBOR bytes.
pub fn encode_issue_payload(csil_v: &IssuePayload) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_issue_payload(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a IssuePayload.
pub fn decode_issue_payload(csil_data: &[u8]) -> Result<IssuePayload, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_issue_payload(&csil_root)
}

/// Build the canonical CBOR value tree for a LabelPayload.
fn csil_enc_label_payload(csil_v: &LabelPayload) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(2);
    csil_entries.push((cbor_text("label"), csil_enc_label(&csil_v.label)?));
    if let Some(csil_inner) = &csil_v.old_name {
        csil_entries.push((cbor_text("old_name"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a LabelPayload from a decoded CBOR value tree.
fn csil_dec_label_payload(csil_root: &CsilCborValue) -> Result<LabelPayload, CsilCborError> {
    cbor_check_record(csil_root)?;
    let label = {
        let csil_field = cbor_require(csil_root, "label")?;
        let csil_decode = csil_dec_label;
        csil_decode(csil_field)?
    };
    let old_name = match cbor_map_get(csil_root, "old_name") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(LabelPayload { label, old_name })
}

/// Encode a LabelPayload to canonical CSIL CBOR bytes.
pub fn encode_label_payload(csil_v: &LabelPayload) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_label_payload(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a LabelPayload.
pub fn decode_label_payload(csil_data: &[u8]) -> Result<LabelPayload, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_label_payload(&csil_root)
}

/// Build the canonical CBOR value tree for a ReleasePayload.
fn csil_enc_release_payload(csil_v: &ReleasePayload) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("tag"), cbor_text(&csil_v.tag)));
    if let Some(csil_inner) = &csil_v.body {
        csil_entries.push((cbor_text("body"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("name"), cbor_text(&csil_v.name)));
    csil_entries.push((cbor_text("draft"), cbor_bool(csil_v.draft)));
    csil_entries.push((cbor_text("prerelease"), cbor_bool(csil_v.prerelease)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a ReleasePayload from a decoded CBOR value tree.
fn csil_dec_release_payload(csil_root: &CsilCborValue) -> Result<ReleasePayload, CsilCborError> {
    cbor_check_record(csil_root)?;
    let tag = {
        let csil_field = cbor_require(csil_root, "tag")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let name = {
        let csil_field = cbor_require(csil_root, "name")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let body = match cbor_map_get(csil_root, "body") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let draft = {
        let csil_field = cbor_require(csil_root, "draft")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    let prerelease = {
        let csil_field = cbor_require(csil_root, "prerelease")?;
        let csil_decode = cbor_as_bool;
        csil_decode(csil_field)?
    };
    Ok(ReleasePayload {
        tag,
        name,
        body,
        draft,
        prerelease,
    })
}

/// Encode a ReleasePayload to canonical CSIL CBOR bytes.
pub fn encode_release_payload(csil_v: &ReleasePayload) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_release_payload(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a ReleasePayload.
pub fn decode_release_payload(csil_data: &[u8]) -> Result<ReleasePayload, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_release_payload(&csil_root)
}

/// Build the canonical CBOR value tree for a MirrorPayload.
fn csil_enc_mirror_payload(csil_v: &MirrorPayload) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    if let Some(csil_inner) = &csil_v.error {
        csil_entries.push((cbor_text("error"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("object_key"), cbor_text(&csil_v.object_key)));
    csil_entries.push((cbor_text("action_kind"), cbor_text(&csil_v.action_kind)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a MirrorPayload from a decoded CBOR value tree.
fn csil_dec_mirror_payload(csil_root: &CsilCborValue) -> Result<MirrorPayload, CsilCborError> {
    cbor_check_record(csil_root)?;
    let object_key = {
        let csil_field = cbor_require(csil_root, "object_key")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let error = match cbor_map_get(csil_root, "error") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let action_kind = {
        let csil_field = cbor_require(csil_root, "action_kind")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    Ok(MirrorPayload {
        object_key,
        error,
        action_kind,
    })
}

/// Encode a MirrorPayload to canonical CSIL CBOR bytes.
pub fn encode_mirror_payload(csil_v: &MirrorPayload) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_mirror_payload(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a MirrorPayload.
pub fn decode_mirror_payload(csil_data: &[u8]) -> Result<MirrorPayload, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_mirror_payload(&csil_root)
}

/// Build the canonical CBOR value tree for a SettingsPayload.
fn csil_enc_settings_payload(csil_v: &SettingsPayload) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("changed"),
        cbor_enc_array(&csil_v.changed, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SettingsPayload from a decoded CBOR value tree.
fn csil_dec_settings_payload(csil_root: &CsilCborValue) -> Result<SettingsPayload, CsilCborError> {
    cbor_check_record(csil_root)?;
    let changed = {
        let csil_field = cbor_require(csil_root, "changed")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    Ok(SettingsPayload { changed })
}

/// Encode a SettingsPayload to canonical CSIL CBOR bytes.
pub fn encode_settings_payload(csil_v: &SettingsPayload) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_settings_payload(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SettingsPayload.
pub fn decode_settings_payload(csil_data: &[u8]) -> Result<SettingsPayload, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_settings_payload(&csil_root)
}

/// Build the canonical CBOR value tree for a StatusPayload.
fn csil_enc_status_payload(csil_v: &StatusPayload) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(5);
    csil_entries.push((cbor_text("sha"), cbor_text(&csil_v.sha)));
    csil_entries.push((cbor_text("state"), cbor_text(&csil_v.state)));
    csil_entries.push((cbor_text("context"), cbor_text(&csil_v.context)));
    if let Some(csil_inner) = &csil_v.target_url {
        csil_entries.push((cbor_text("target_url"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.description {
        csil_entries.push((cbor_text("description"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a StatusPayload from a decoded CBOR value tree.
fn csil_dec_status_payload(csil_root: &CsilCborValue) -> Result<StatusPayload, CsilCborError> {
    cbor_check_record(csil_root)?;
    let sha = {
        let csil_field = cbor_require(csil_root, "sha")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let context = {
        let csil_field = cbor_require(csil_root, "context")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let state = {
        let csil_field = cbor_require(csil_root, "state")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let target_url = match cbor_map_get(csil_root, "target_url") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let description = match cbor_map_get(csil_root, "description") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(StatusPayload {
        sha,
        context,
        state,
        target_url,
        description,
    })
}

/// Encode a StatusPayload to canonical CSIL CBOR bytes.
pub fn encode_status_payload(csil_v: &StatusPayload) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_status_payload(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a StatusPayload.
pub fn decode_status_payload(csil_data: &[u8]) -> Result<StatusPayload, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_status_payload(&csil_root)
}

/// Build the canonical CBOR value tree for a MembershipPayload.
fn csil_enc_membership_payload(csil_v: &MembershipPayload) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    if let Some(csil_inner) = &csil_v.role {
        csil_entries.push((cbor_text("role"), cbor_text(csil_inner)));
    }
    if let Some(csil_inner) = &csil_v.team {
        csil_entries.push((cbor_text("team"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("identity"), cbor_text(&csil_v.identity)));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a MembershipPayload from a decoded CBOR value tree.
fn csil_dec_membership_payload(
    csil_root: &CsilCborValue,
) -> Result<MembershipPayload, CsilCborError> {
    cbor_check_record(csil_root)?;
    let identity = {
        let csil_field = cbor_require(csil_root, "identity")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let role = match cbor_map_get(csil_root, "role") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let team = match cbor_map_get(csil_root, "team") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(MembershipPayload {
        identity,
        role,
        team,
    })
}

/// Encode a MembershipPayload to canonical CSIL CBOR bytes.
pub fn encode_membership_payload(csil_v: &MembershipPayload) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_membership_payload(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a MembershipPayload.
pub fn decode_membership_payload(csil_data: &[u8]) -> Result<MembershipPayload, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_membership_payload(&csil_root)
}

/// Build the canonical CBOR value tree for a Event.
fn csil_enc_event(csil_v: &Event) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(9);
    csil_entries.push((cbor_text("at"), cbor_int(csil_v.at)));
    if let Some(csil_inner) = &csil_v.org {
        csil_entries.push((cbor_text("org"), cbor_text(csil_inner)));
    }
    csil_entries.push((cbor_text("seq"), cbor_uint(csil_v.seq)));
    csil_entries.push((cbor_text("kind"), cbor_text(&csil_v.kind)));
    csil_entries.push((cbor_text("lane"), cbor_text(&csil_v.lane)));
    if let Some(csil_inner) = &csil_v.repo {
        csil_entries.push((cbor_text("repo"), csil_enc_repo_ref(csil_inner)?));
    }
    if let Some(csil_inner) = &csil_v.actor {
        csil_entries.push((cbor_text("actor"), csil_enc_identity(csil_inner)?));
    }
    csil_entries.push((
        cbor_text("payload"),
        csil_enc_event_payload(&csil_v.payload)?,
    ));
    if let Some(csil_inner) = &csil_v.subject {
        csil_entries.push((cbor_text("subject"), cbor_text(csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a Event from a decoded CBOR value tree.
fn csil_dec_event(csil_root: &CsilCborValue) -> Result<Event, CsilCborError> {
    cbor_check_record(csil_root)?;
    let lane = {
        let csil_field = cbor_require(csil_root, "lane")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let seq = {
        let csil_field = cbor_require(csil_root, "seq")?;
        let csil_decode = cbor_as_u64;
        csil_decode(csil_field)?
    };
    let kind = {
        let csil_field = cbor_require(csil_root, "kind")?;
        let csil_decode = cbor_as_text;
        csil_decode(csil_field)?
    };
    let actor = match cbor_map_get(csil_root, "actor") {
        Some(csil_field) => {
            let csil_decode = csil_dec_identity;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let repo = match cbor_map_get(csil_root, "repo") {
        Some(csil_field) => {
            let csil_decode = csil_dec_repo_ref;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let org = match cbor_map_get(csil_root, "org") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let subject = match cbor_map_get(csil_root, "subject") {
        Some(csil_field) => {
            let csil_decode = cbor_as_text;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let at = {
        let csil_field = cbor_require(csil_root, "at")?;
        let csil_decode = cbor_as_i64;
        csil_decode(csil_field)?
    };
    let payload = {
        let csil_field = cbor_require(csil_root, "payload")?;
        let csil_decode = csil_dec_event_payload;
        csil_decode(csil_field)?
    };
    Ok(Event {
        lane,
        seq,
        kind,
        actor,
        repo,
        org,
        subject,
        at,
        payload,
    })
}

/// Encode a Event to canonical CSIL CBOR bytes.
pub fn encode_event(csil_v: &Event) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_event(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a Event.
pub fn decode_event(csil_data: &[u8]) -> Result<Event, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_event(&csil_root)
}

/// Build the canonical CBOR value tree for a SubscribeRequest.
fn csil_enc_subscribe_request(csil_v: &SubscribeRequest) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(3);
    if let Some(csil_inner) = &csil_v.kinds {
        csil_entries.push((
            cbor_text("kinds"),
            cbor_enc_array(csil_inner, |csil_elem| Ok(cbor_text(csil_elem)))?,
        ));
    }
    csil_entries.push((
        cbor_text("lanes"),
        cbor_enc_array(&csil_v.lanes, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    if let Some(csil_inner) = &csil_v.after_seq {
        csil_entries.push((cbor_text("after_seq"), cbor_uint(*csil_inner)));
    }
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a SubscribeRequest from a decoded CBOR value tree.
fn csil_dec_subscribe_request(
    csil_root: &CsilCborValue,
) -> Result<SubscribeRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let lanes = {
        let csil_field = cbor_require(csil_root, "lanes")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    let kinds = match cbor_map_get(csil_root, "kinds") {
        Some(csil_field) => {
            let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    let after_seq = match cbor_map_get(csil_root, "after_seq") {
        Some(csil_field) => {
            let csil_decode = cbor_as_u64;
            Some(csil_decode(csil_field)?)
        }
        None => None,
    };
    Ok(SubscribeRequest {
        lanes,
        kinds,
        after_seq,
    })
}

/// Encode a SubscribeRequest to canonical CSIL CBOR bytes.
pub fn encode_subscribe_request(csil_v: &SubscribeRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_subscribe_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a SubscribeRequest.
pub fn decode_subscribe_request(csil_data: &[u8]) -> Result<SubscribeRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_subscribe_request(&csil_root)
}

/// Build the canonical CBOR value tree for a UnsubscribeRequest.
fn csil_enc_unsubscribe_request(
    csil_v: &UnsubscribeRequest,
) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("lanes"),
        cbor_enc_array(&csil_v.lanes, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a UnsubscribeRequest from a decoded CBOR value tree.
fn csil_dec_unsubscribe_request(
    csil_root: &CsilCborValue,
) -> Result<UnsubscribeRequest, CsilCborError> {
    cbor_check_record(csil_root)?;
    let lanes = {
        let csil_field = cbor_require(csil_root, "lanes")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    Ok(UnsubscribeRequest { lanes })
}

/// Encode a UnsubscribeRequest to canonical CSIL CBOR bytes.
pub fn encode_unsubscribe_request(csil_v: &UnsubscribeRequest) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_unsubscribe_request(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a UnsubscribeRequest.
pub fn decode_unsubscribe_request(csil_data: &[u8]) -> Result<UnsubscribeRequest, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_unsubscribe_request(&csil_root)
}

/// Build the canonical CBOR value tree for a UnsribeMarker.
fn csil_enc_unsribe_marker(csil_v: &UnsribeMarker) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("unsubscribe"),
        csil_enc_unsubscribe_request(&csil_v.unsubscribe)?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a UnsribeMarker from a decoded CBOR value tree.
fn csil_dec_unsribe_marker(csil_root: &CsilCborValue) -> Result<UnsribeMarker, CsilCborError> {
    cbor_check_record(csil_root)?;
    let unsubscribe = {
        let csil_field = cbor_require(csil_root, "unsubscribe")?;
        let csil_decode = csil_dec_unsubscribe_request;
        csil_decode(csil_field)?
    };
    Ok(UnsribeMarker { unsubscribe })
}

/// Encode a UnsribeMarker to canonical CSIL CBOR bytes.
pub fn encode_unsribe_marker(csil_v: &UnsribeMarker) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_unsribe_marker(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a UnsribeMarker.
pub fn decode_unsribe_marker(csil_data: &[u8]) -> Result<UnsribeMarker, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_unsribe_marker(&csil_root)
}

/// Build the canonical CBOR value tree for a StreamAck.
fn csil_enc_stream_ack(csil_v: &StreamAck) -> Result<CsilCborValue, CsilCborError> {
    let mut csil_entries: Vec<(CsilCborValue, CsilCborValue)> = Vec::with_capacity(1);
    csil_entries.push((
        cbor_text("subscribed"),
        cbor_enc_array(&csil_v.subscribed, |csil_elem| Ok(cbor_text(csil_elem)))?,
    ));
    Ok(CsilCborValue::Map(csil_entries))
}

/// Reconstruct a StreamAck from a decoded CBOR value tree.
fn csil_dec_stream_ack(csil_root: &CsilCborValue) -> Result<StreamAck, CsilCborError> {
    cbor_check_record(csil_root)?;
    let subscribed = {
        let csil_field = cbor_require(csil_root, "subscribed")?;
        let csil_decode = |csil_v| cbor_dec_array(csil_v, cbor_as_text);
        csil_decode(csil_field)?
    };
    Ok(StreamAck { subscribed })
}

/// Encode a StreamAck to canonical CSIL CBOR bytes.
pub fn encode_stream_ack(csil_v: &StreamAck) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_stream_ack(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a StreamAck.
pub fn decode_stream_ack(csil_data: &[u8]) -> Result<StreamAck, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_stream_ack(&csil_root)
}

/// Encode a EventPayload union as a tagged sum `[variant_index, value]`.
fn csil_enc_event_payload(csil_v: &EventPayload) -> Result<CsilCborValue, CsilCborError> {
    Ok(match csil_v {
        EventPayload::Variant0(csil_x) => {
            CsilCborValue::Array(vec![CsilCborValue::Uint(0), csil_enc_push_payload(csil_x)?])
        }
        EventPayload::Variant1(csil_x) => {
            CsilCborValue::Array(vec![CsilCborValue::Uint(1), csil_enc_ref_payload(csil_x)?])
        }
        EventPayload::Variant2(csil_x) => {
            CsilCborValue::Array(vec![CsilCborValue::Uint(2), csil_enc_pr_payload(csil_x)?])
        }
        EventPayload::Variant3(csil_x) => CsilCborValue::Array(vec![
            CsilCborValue::Uint(3),
            csil_enc_release_payload(csil_x)?,
        ]),
        EventPayload::Variant4(csil_x) => CsilCborValue::Array(vec![
            CsilCborValue::Uint(4),
            csil_enc_mirror_payload(csil_x)?,
        ]),
        EventPayload::Variant5(csil_x) => CsilCborValue::Array(vec![
            CsilCborValue::Uint(5),
            csil_enc_settings_payload(csil_x)?,
        ]),
        EventPayload::Variant6(csil_x) => CsilCborValue::Array(vec![
            CsilCborValue::Uint(6),
            csil_enc_status_payload(csil_x)?,
        ]),
        EventPayload::Variant7(csil_x) => CsilCborValue::Array(vec![
            CsilCborValue::Uint(7),
            csil_enc_membership_payload(csil_x)?,
        ]),
        EventPayload::Variant8(csil_x) => CsilCborValue::Array(vec![
            CsilCborValue::Uint(8),
            csil_enc_issue_payload(csil_x)?,
        ]),
        EventPayload::Variant9(csil_x) => CsilCborValue::Array(vec![
            CsilCborValue::Uint(9),
            csil_enc_label_payload(csil_x)?,
        ]),
    })
}

/// Decode a tagged sum `[variant_index, value]` into a EventPayload union.
fn csil_dec_event_payload(csil_v: &CsilCborValue) -> Result<EventPayload, CsilCborError> {
    let CsilCborValue::Array(csil_arr) = csil_v else {
        return Err(CsilCborError(
            "csil cbor: union expects a 2-element array".to_string(),
        ));
    };
    let [csil_tag, csil_payload] = csil_arr.as_slice() else {
        return Err(CsilCborError(format!(
            "csil cbor: union array has {} elements, expected 2",
            csil_arr.len()
        )));
    };
    let csil_idx = cbor_as_u64(csil_tag)?;
    match csil_idx {
        0 => {
            let csil_decode = csil_dec_push_payload;
            Ok(EventPayload::Variant0(csil_decode(csil_payload)?))
        }
        1 => {
            let csil_decode = csil_dec_ref_payload;
            Ok(EventPayload::Variant1(csil_decode(csil_payload)?))
        }
        2 => {
            let csil_decode = csil_dec_pr_payload;
            Ok(EventPayload::Variant2(csil_decode(csil_payload)?))
        }
        3 => {
            let csil_decode = csil_dec_release_payload;
            Ok(EventPayload::Variant3(csil_decode(csil_payload)?))
        }
        4 => {
            let csil_decode = csil_dec_mirror_payload;
            Ok(EventPayload::Variant4(csil_decode(csil_payload)?))
        }
        5 => {
            let csil_decode = csil_dec_settings_payload;
            Ok(EventPayload::Variant5(csil_decode(csil_payload)?))
        }
        6 => {
            let csil_decode = csil_dec_status_payload;
            Ok(EventPayload::Variant6(csil_decode(csil_payload)?))
        }
        7 => {
            let csil_decode = csil_dec_membership_payload;
            Ok(EventPayload::Variant7(csil_decode(csil_payload)?))
        }
        8 => {
            let csil_decode = csil_dec_issue_payload;
            Ok(EventPayload::Variant8(csil_decode(csil_payload)?))
        }
        9 => {
            let csil_decode = csil_dec_label_payload;
            Ok(EventPayload::Variant9(csil_decode(csil_payload)?))
        }
        csil_other => Err(CsilCborError(format!(
            "csil cbor: unknown EventPayload variant {csil_other}"
        ))),
    }
}

/// Encode a EventPayload to canonical CSIL CBOR bytes.
pub fn encode_event_payload(csil_v: &EventPayload) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_event_payload(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a EventPayload.
pub fn decode_event_payload(csil_data: &[u8]) -> Result<EventPayload, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_event_payload(&csil_root)
}

/// Encode a StreamControl union as a tagged sum `[variant_index, value]`.
fn csil_enc_stream_control(csil_v: &StreamControl) -> Result<CsilCborValue, CsilCborError> {
    Ok(match csil_v {
        StreamControl::Variant0(csil_x) => CsilCborValue::Array(vec![
            CsilCborValue::Uint(0),
            csil_enc_subscribe_request(csil_x)?,
        ]),
        StreamControl::Variant1(csil_x) => CsilCborValue::Array(vec![
            CsilCborValue::Uint(1),
            csil_enc_unsribe_marker(csil_x)?,
        ]),
    })
}

/// Decode a tagged sum `[variant_index, value]` into a StreamControl union.
fn csil_dec_stream_control(csil_v: &CsilCborValue) -> Result<StreamControl, CsilCborError> {
    let CsilCborValue::Array(csil_arr) = csil_v else {
        return Err(CsilCborError(
            "csil cbor: union expects a 2-element array".to_string(),
        ));
    };
    let [csil_tag, csil_payload] = csil_arr.as_slice() else {
        return Err(CsilCborError(format!(
            "csil cbor: union array has {} elements, expected 2",
            csil_arr.len()
        )));
    };
    let csil_idx = cbor_as_u64(csil_tag)?;
    match csil_idx {
        0 => {
            let csil_decode = csil_dec_subscribe_request;
            Ok(StreamControl::Variant0(csil_decode(csil_payload)?))
        }
        1 => {
            let csil_decode = csil_dec_unsribe_marker;
            Ok(StreamControl::Variant1(csil_decode(csil_payload)?))
        }
        csil_other => Err(CsilCborError(format!(
            "csil cbor: unknown StreamControl variant {csil_other}"
        ))),
    }
}

/// Encode a StreamControl to canonical CSIL CBOR bytes.
pub fn encode_stream_control(csil_v: &StreamControl) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_stream_control(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a StreamControl.
pub fn decode_stream_control(csil_data: &[u8]) -> Result<StreamControl, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_stream_control(&csil_root)
}

/// Encode a StreamMessage union as a tagged sum `[variant_index, value]`.
fn csil_enc_stream_message(csil_v: &StreamMessage) -> Result<CsilCborValue, CsilCborError> {
    Ok(match csil_v {
        StreamMessage::Variant0(csil_x) => {
            CsilCborValue::Array(vec![CsilCborValue::Uint(0), csil_enc_event(csil_x)?])
        }
        StreamMessage::Variant1(csil_x) => {
            CsilCborValue::Array(vec![CsilCborValue::Uint(1), csil_enc_stream_ack(csil_x)?])
        }
    })
}

/// Decode a tagged sum `[variant_index, value]` into a StreamMessage union.
fn csil_dec_stream_message(csil_v: &CsilCborValue) -> Result<StreamMessage, CsilCborError> {
    let CsilCborValue::Array(csil_arr) = csil_v else {
        return Err(CsilCborError(
            "csil cbor: union expects a 2-element array".to_string(),
        ));
    };
    let [csil_tag, csil_payload] = csil_arr.as_slice() else {
        return Err(CsilCborError(format!(
            "csil cbor: union array has {} elements, expected 2",
            csil_arr.len()
        )));
    };
    let csil_idx = cbor_as_u64(csil_tag)?;
    match csil_idx {
        0 => {
            let csil_decode = csil_dec_event;
            Ok(StreamMessage::Variant0(csil_decode(csil_payload)?))
        }
        1 => {
            let csil_decode = csil_dec_stream_ack;
            Ok(StreamMessage::Variant1(csil_decode(csil_payload)?))
        }
        csil_other => Err(CsilCborError(format!(
            "csil cbor: unknown StreamMessage variant {csil_other}"
        ))),
    }
}

/// Encode a StreamMessage to canonical CSIL CBOR bytes.
pub fn encode_stream_message(csil_v: &StreamMessage) -> Result<Vec<u8>, CsilCborError> {
    let csil_tree = csil_enc_stream_message(csil_v)?;
    Ok(cbor_encode(&csil_tree))
}

/// Decode canonical CSIL CBOR bytes into a StreamMessage.
pub fn decode_stream_message(csil_data: &[u8]) -> Result<StreamMessage, CsilCborError> {
    let csil_root = cbor_decode(csil_data)?;
    csil_dec_stream_message(&csil_root)
}

pub fn encode_meta_server_info_reply(
    reply: Result<ServerInfo, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ServerInfo", encode_server_info(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_begin_login_reply(
    reply: Result<BeginLoginResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("BeginLoginResponse", encode_begin_login_response(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_complete_login_reply(
    reply: Result<Session, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Session", encode_session(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_create_token_reply(
    reply: Result<ApiToken, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ApiToken", encode_api_token(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_revoke_token_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_whoami_reply(
    reply: Result<WhoAmI, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("WhoAmI", encode_who_am_i(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_begin_device_login_reply(
    reply: Result<DeviceCode, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("DeviceCode", encode_device_code(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_poll_device_login_reply(
    reply: Result<DevicePollResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("DevicePollResponse", encode_device_poll_response(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_exchange_act_as_credential_reply(
    reply: Result<ScopedBearer, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ScopedBearer", encode_scoped_bearer(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_scope_set_reply(
    reply: Result<SignedActAsScopeSet, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => (
            "SignedActAsScopeSet",
            encode_signed_act_as_scope_set(&value)?,
        ),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_approve_device_login_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_register_key_reply(
    reply: Result<SshKeyInfo, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("SshKeyInfo", encode_ssh_key_info(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_list_keys_reply(
    reply: Result<ListKeysResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ListKeysResponse", encode_list_keys_response(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_revoke_key_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_list_tokens_reply(
    reply: Result<ListTokensResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ListTokensResponse", encode_list_tokens_response(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_logout_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_github_link_status_reply(
    reply: Result<GithubLink, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("GithubLink", encode_github_link(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_set_github_token_reply(
    reply: Result<GithubLink, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("GithubLink", encode_github_link(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_unlink_github_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_get_preferences_reply(
    reply: Result<Preferences, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Preferences", encode_preferences(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_set_preferences_reply(
    reply: Result<Preferences, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Preferences", encode_preferences(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_local_login_reply(
    reply: Result<Session, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Session", encode_session(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_local_account_reply(
    reply: Result<LocalAccount, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("LocalAccount", encode_local_account(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_auth_change_local_password_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_orgs_create_reply(
    reply: Result<Org, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Org", encode_org(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_orgs_get_reply(
    reply: Result<Org, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Org", encode_org(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_orgs_list_reply(
    reply: Result<OrgPage, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("OrgPage", encode_org_page(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_orgs_update_reply(
    reply: Result<Org, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Org", encode_org(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_orgs_set_member_reply(
    reply: Result<OrgMember, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("OrgMember", encode_org_member(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_orgs_remove_member_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_orgs_list_members_reply(
    reply: Result<OrgMemberPage, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("OrgMemberPage", encode_org_member_page(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_orgs_create_team_reply(
    reply: Result<Team, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Team", encode_team(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_orgs_delete_team_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_orgs_set_team_member_reply(
    reply: Result<Team, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Team", encode_team(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_orgs_list_teams_reply(
    reply: Result<ListTeamsResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ListTeamsResponse", encode_list_teams_response(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_orgs_create_personal_reply(
    reply: Result<Org, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Org", encode_org(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_create_reply(
    reply: Result<Repo, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Repo", encode_repo(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_get_reply(
    reply: Result<Repo, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Repo", encode_repo(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_list_reply(
    reply: Result<RepoPage, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("RepoPage", encode_repo_page(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_update_reply(
    reply: Result<Repo, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Repo", encode_repo(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_fork_reply(
    reply: Result<Repo, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Repo", encode_repo(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_list_refs_reply(
    reply: Result<ListRefsResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ListRefsResponse", encode_list_refs_response(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_log_reply(
    reply: Result<CommitPage, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("CommitPage", encode_commit_page(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_tree_reply(
    reply: Result<TreeResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("TreeResponse", encode_tree_response(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_blob_reply(
    reply: Result<BlobResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("BlobResponse", encode_blob_response(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_diff_reply(
    reply: Result<DiffResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("DiffResponse", encode_diff_response(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_delete_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_update_ref_reply(
    reply: Result<RefInfo, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("RefInfo", encode_ref_info(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_get_commit_reply(
    reply: Result<Commit, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Commit", encode_commit(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_set_grant_reply(
    reply: Result<Grant, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Grant", encode_grant(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_remove_grant_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_list_grants_reply(
    reply: Result<ListGrantsResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ListGrantsResponse", encode_list_grants_response(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_set_protection_reply(
    reply: Result<BranchProtection, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("BranchProtection", encode_branch_protection(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_remove_protection_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_list_protections_reply(
    reply: Result<ListProtectionsResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => (
            "ListProtectionsResponse",
            encode_list_protections_response(&value)?,
        ),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_capture_history_reply(
    reply: Result<CaptureReport, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("CaptureReport", encode_capture_report(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_list_forks_reply(
    reply: Result<RepoPage, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("RepoPage", encode_repo_page(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_repos_get_role_reply(
    reply: Result<RepoRoleResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("RepoRoleResponse", encode_repo_role_response(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_labels_list_reply(
    reply: Result<LabelList, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("LabelList", encode_label_list(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_labels_create_reply(
    reply: Result<Label, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Label", encode_label(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_labels_update_reply(
    reply: Result<Label, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Label", encode_label(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_labels_delete_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_labels_set_labels_reply(
    reply: Result<LabelList, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("LabelList", encode_label_list(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_labels_set_assignees_reply(
    reply: Result<Identities, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Identities", encode_identities(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_issues_open_reply(
    reply: Result<Issue, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Issue", encode_issue(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_issues_get_reply(
    reply: Result<Issue, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Issue", encode_issue(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_issues_list_reply(
    reply: Result<IssuePage, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("IssuePage", encode_issue_page(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_issues_update_reply(
    reply: Result<Issue, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Issue", encode_issue(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_issues_close_reply(
    reply: Result<Issue, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Issue", encode_issue(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_issues_reopen_reply(
    reply: Result<Issue, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Issue", encode_issue(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_issues_comment_reply(
    reply: Result<Comment, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Comment", encode_comment(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_issues_list_comments_reply(
    reply: Result<ListCommentsResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => (
            "ListCommentsResponse",
            encode_list_comments_response(&value)?,
        ),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_issues_edit_comment_reply(
    reply: Result<Comment, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Comment", encode_comment(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_issues_delete_comment_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_pull_requests_open_reply(
    reply: Result<PullRequest, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("PullRequest", encode_pull_request(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_pull_requests_get_reply(
    reply: Result<PullRequest, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("PullRequest", encode_pull_request(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_pull_requests_list_reply(
    reply: Result<PrPage, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("PrPage", encode_pr_page(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_pull_requests_review_reply(
    reply: Result<Review, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Review", encode_review(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_pull_requests_comment_reply(
    reply: Result<Comment, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Comment", encode_comment(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_pull_requests_merge_reply(
    reply: Result<MergeResult, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("MergeResult", encode_merge_result(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_pull_requests_close_reply(
    reply: Result<PullRequest, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("PullRequest", encode_pull_request(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_pull_requests_reopen_reply(
    reply: Result<PullRequest, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("PullRequest", encode_pull_request(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_pull_requests_retarget_reply(
    reply: Result<PullRequest, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("PullRequest", encode_pull_request(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_pull_requests_update_reply(
    reply: Result<PullRequest, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("PullRequest", encode_pull_request(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_pull_requests_list_reviews_reply(
    reply: Result<ListReviewsResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ListReviewsResponse", encode_list_reviews_response(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_pull_requests_list_comments_reply(
    reply: Result<ListCommentsResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => (
            "ListCommentsResponse",
            encode_list_comments_response(&value)?,
        ),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_pull_requests_edit_comment_reply(
    reply: Result<Comment, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Comment", encode_comment(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_pull_requests_delete_comment_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_pull_requests_set_draft_reply(
    reply: Result<PullRequest, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("PullRequest", encode_pull_request(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_pull_requests_request_reviewers_reply(
    reply: Result<PullRequest, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("PullRequest", encode_pull_request(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_statuses_set_reply(
    reply: Result<CommitStatus, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("CommitStatus", encode_commit_status(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_statuses_list_reply(
    reply: Result<ListStatusResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ListStatusResponse", encode_list_status_response(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_hooks_create_endpoint_reply(
    reply: Result<Endpoint, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Endpoint", encode_endpoint(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_hooks_list_endpoints_reply(
    reply: Result<ListEndpointsResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => (
            "ListEndpointsResponse",
            encode_list_endpoints_response(&value)?,
        ),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_hooks_delete_endpoint_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_hooks_list_deliveries_reply(
    reply: Result<DeliveryPage, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("DeliveryPage", encode_delivery_page(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_hooks_redeliver_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_hooks_update_endpoint_reply(
    reply: Result<Endpoint, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Endpoint", encode_endpoint(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_status_reply(
    reply: Result<MirrorStatus, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("MirrorStatus", encode_mirror_status(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_list_blocked_reply(
    reply: Result<ListBlockedResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ListBlockedResponse", encode_list_blocked_response(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_replay_blocked_reply(
    reply: Result<ReplayResult, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ReplayResult", encode_replay_result(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_set_credential_reply(
    reply: Result<Credential, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Credential", encode_credential(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_reconcile_reply(
    reply: Result<ReconcileReport, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ReconcileReport", encode_reconcile_report(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_pause_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_resume_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_import_repo_reply(
    reply: Result<Repo, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Repo", encode_repo(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_configure_reply(
    reply: Result<MirrorStatus, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("MirrorStatus", encode_mirror_status(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_list_credentials_reply(
    reply: Result<ListCredentialsResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => (
            "ListCredentialsResponse",
            encode_list_credentials_response(&value)?,
        ),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_remove_credential_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_list_github_repos_reply(
    reply: Result<GithubRepoPage, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("GithubRepoPage", encode_github_repo_page(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_health_reply(
    reply: Result<GithubHealth, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("GithubHealth", encode_github_health(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_backfill_reply(
    reply: Result<MirrorStatus, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("MirrorStatus", encode_mirror_status(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_list_github_installations_reply(
    reply: Result<GithubInstallationList, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => (
            "GithubInstallationList",
            encode_github_installation_list(&value)?,
        ),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_import_all_reply(
    reply: Result<ImportAllResult, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ImportAllResult", encode_import_all_result(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_set_schedule_reply(
    reply: Result<MirrorStatus, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("MirrorStatus", encode_mirror_status(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_list_connections_reply(
    reply: Result<SyncConnections, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("SyncConnections", encode_sync_connections(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_connect_reply(
    reply: Result<SyncConnection, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("SyncConnection", encode_sync_connection(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_update_connection_reply(
    reply: Result<SyncConnection, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("SyncConnection", encode_sync_connection(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_sync_now_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_webhook_secret_reply(
    reply: Result<SyncWebhookSecret, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("SyncWebhookSecret", encode_sync_webhook_secret(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_get_policy_reply(
    reply: Result<SyncPolicy, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("SyncPolicy", encode_sync_policy(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_set_policy_reply(
    reply: Result<SyncPolicy, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("SyncPolicy", encode_sync_policy(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_list_conflicts_reply(
    reply: Result<SyncConflicts, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("SyncConflicts", encode_sync_conflicts(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_resolve_conflict_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_link_provider_reply(
    reply: Result<ProviderLink, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ProviderLink", encode_provider_link(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_list_provider_links_reply(
    reply: Result<ProviderLinks, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ProviderLinks", encode_provider_links(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_unlink_provider_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_mirror_list_sync_records_reply(
    reply: Result<SyncRecords, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("SyncRecords", encode_sync_records(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_instance_list_roles_reply(
    reply: Result<InstanceRoleList, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("InstanceRoleList", encode_instance_role_list(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_instance_set_role_reply(
    reply: Result<InstanceRoleGrant, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("InstanceRoleGrant", encode_instance_role_grant(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_instance_remove_role_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_instance_create_local_account_reply(
    reply: Result<LocalAccount, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("LocalAccount", encode_local_account(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_instance_reset_local_password_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_instance_get_audit_settings_reply(
    reply: Result<AuditSettings, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("AuditSettings", encode_audit_settings(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_instance_set_audit_settings_reply(
    reply: Result<AuditSettings, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("AuditSettings", encode_audit_settings(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_service_accounts_create_reply(
    reply: Result<ServiceAccount, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ServiceAccount", encode_service_account(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_service_accounts_list_reply(
    reply: Result<ListServiceAccountsResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => (
            "ListServiceAccountsResponse",
            encode_list_service_accounts_response(&value)?,
        ),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_service_accounts_disable_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_service_accounts_enable_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_service_accounts_create_token_reply(
    reply: Result<ApiToken, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ApiToken", encode_api_token(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_service_accounts_list_tokens_reply(
    reply: Result<ListTokensResponse, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("ListTokensResponse", encode_list_tokens_response(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_service_accounts_revoke_token_reply(
    reply: Result<Ok, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Ok", encode_ok(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_federation_handshake_reply(
    reply: Result<FedHelloAck, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("FedHelloAck", encode_fed_hello_ack(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_federation_verify_head_reply(
    reply: Result<HeadInfo, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("HeadInfo", encode_head_info(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_federation_head_info_reply(
    reply: Result<HeadInfo, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("HeadInfo", encode_head_info(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}

pub fn encode_federation_repo_info_reply(
    reply: Result<Repo, ServiceError>,
) -> Result<(&'static str, Vec<u8>), CsilCborError> {
    Ok(match reply {
        Ok(value) => ("Repo", encode_repo(&value)?),
        Err(value) => ("ServiceError", encode_service_error(&value)?),
    })
}
