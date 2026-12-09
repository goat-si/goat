//! Ed25519 release key and signature decoding and SHA256SUMS signature checks.
use super::*;

pub(super) const MAX_SIGNATURE_BYTES: u64 = 64 * 1024;
pub(super) const MAX_PUBLIC_KEY_BYTES: u64 = 64 * 1024;
pub(super) const MAX_SUMS_BYTES: u64 = 1024 * 1024;

/// DER SubjectPublicKeyInfo header for a 32-byte Ed25519 public key (RFC 8410).
pub(super) const ED25519_SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

pub(super) fn decode_hex(raw: &str) -> Option<Vec<u8>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(trimmed.len() / 2);
    let bytes = trimmed.as_bytes();
    for pair in bytes.chunks_exact(2) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

pub(super) fn decode_base64_standard(raw: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let compact: String = raw.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if compact.is_empty() {
        return None;
    }
    base64::engine::general_purpose::STANDARD
        .decode(&compact)
        .ok()
        .or_else(|| {
            base64::engine::general_purpose::STANDARD_NO_PAD
                .decode(&compact)
                .ok()
        })
}

pub(super) fn extract_ed25519_pk_from_bytes(bytes: &[u8]) -> Option<[u8; 32]> {
    if bytes.len() == 32 {
        let mut out = [0u8; 32];
        out.copy_from_slice(bytes);
        return Some(out);
    }
    if bytes.len() == 44 && bytes.starts_with(&ED25519_SPKI_PREFIX) {
        let mut out = [0u8; 32];
        out.copy_from_slice(&bytes[12..44]);
        return Some(out);
    }
    None
}

/// Decodes an Ed25519 public key from SPKI PEM (`-----BEGIN PUBLIC KEY-----`), raw 32-byte
/// binary, 44-byte SPKI DER, 64-char hex, or base64-encoded 32-byte/44-byte SPKI.
pub fn decode_ed25519_public_key(raw: &[u8]) -> Result<[u8; 32], String> {
    if let Some(pk) = extract_ed25519_pk_from_bytes(raw) {
        return Ok(pk);
    }
    if let Ok(text) = std::str::from_utf8(raw) {
        let trimmed = text.trim();
        if let Some(rest) = trimmed.strip_prefix("-----BEGIN PUBLIC KEY-----")
            && let Some((body, _)) = rest.split_once("-----END PUBLIC KEY-----")
            && let Some(der) = decode_base64_standard(body)
            && der.len() == 44
            && der.starts_with(&ED25519_SPKI_PREFIX)
        {
            let mut out = [0u8; 32];
            out.copy_from_slice(&der[12..44]);
            return Ok(out);
        }
        if trimmed.len() == 64
            && let Some(bytes) = decode_hex(trimmed)
            && let Some(pk) = extract_ed25519_pk_from_bytes(&bytes)
        {
            return Ok(pk);
        }
        if let Some(bytes) = decode_base64_standard(trimmed)
            && let Some(pk) = extract_ed25519_pk_from_bytes(&bytes)
        {
            return Ok(pk);
        }
    }
    Err("invalid Ed25519 release public key".into())
}

/// Decodes an Ed25519 detached signature from raw 64-byte binary, 128-char hex, or base64.
pub fn decode_ed25519_signature(raw: &[u8]) -> Result<[u8; 64], String> {
    if raw.len() == 64 {
        let mut out = [0u8; 64];
        out.copy_from_slice(raw);
        return Ok(out);
    }
    if let Ok(text) = std::str::from_utf8(raw) {
        let trimmed = text.trim();
        if trimmed.len() == 128
            && let Some(bytes) = decode_hex(trimmed)
            && bytes.len() == 64
        {
            let mut out = [0u8; 64];
            out.copy_from_slice(&bytes);
            return Ok(out);
        }
        if let Some(bytes) = decode_base64_standard(trimmed)
            && bytes.len() == 64
        {
            let mut out = [0u8; 64];
            out.copy_from_slice(&bytes);
            return Ok(out);
        }
    }
    Err("invalid Ed25519 release signature".into())
}

pub(super) fn read_regular_bounded(
    path: &Path,
    max_bytes: u64,
    label: &str,
) -> Result<Vec<u8>, String> {
    let meta = fs::symlink_metadata(path).map_err(|_| format!("{label} is missing"))?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() == 0 || meta.len() > max_bytes
    {
        return Err(format!("{label} is missing or invalid"));
    }
    let bytes = fs::read(path).map_err(|_| format!("could not read {label}"))?;
    if bytes.is_empty() || bytes.len() as u64 > max_bytes {
        return Err(format!("{label} is empty or too large"));
    }
    Ok(bytes)
}

/// Verifies an Ed25519 detached signature in-process via `ring` over exact in-memory bytes.
pub fn verify_release_signature_bytes(
    payload: &[u8],
    signature_raw: &[u8],
    public_key_raw: &[u8],
) -> Result<(), String> {
    let pk = decode_ed25519_public_key(public_key_raw)?;
    let sig = decode_ed25519_signature(signature_raw)?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &pk)
        .verify(payload, &sig)
        .map_err(|_| "release cryptographic signature verification failed".to_owned())
}

/// Verifies an Ed25519 detached signature over `payload_path` against `public_key_path`
/// in-process using `ring`. Fails closed if any file is missing/unsafe, oversized, or invalid.
pub fn verify_release_signature(
    payload_path: &Path,
    signature_path: &Path,
    public_key_path: &Path,
) -> Result<(), String> {
    let payload_meta = fs::symlink_metadata(payload_path)
        .map_err(|_| "signed release payload is missing".to_owned())?;
    if !payload_meta.is_file() || payload_meta.file_type().is_symlink() {
        return Err("signed release payload is not a regular file".into());
    }
    let payload = fs::read(payload_path).map_err(|_| "could not read signed release payload")?;
    let sig = read_regular_bounded(
        signature_path,
        MAX_SIGNATURE_BYTES,
        "release signature file",
    )?;
    let key = read_regular_bounded(
        public_key_path,
        MAX_PUBLIC_KEY_BYTES,
        "trusted release public key file",
    )?;
    verify_release_signature_bytes(&payload, &sig, &key)
}

/// The release public key the server archive ships at its root beside goat2-host
/// (release-types.ts requiredServerArchiveEntries), so it sits in the version folder.
pub const RELEASE_PUBLIC_KEY_FILE: &str = "release-public-key.pem";

/// The Ed25519 release keys every release build of this commit trusts (issue #4762), compiled in so a
/// key can be neither replaced beside the binary nor named on the command line or in the environment.
/// A list so a new key can ship beside the old one before releases are signed with it (rotation):
/// a signature from any of them verifies. The first is the key Desktop bundles
/// (`apps/desktop/resources/release-public-key.pem`), the one the release workflow signs with.
pub const EMBEDDED_RELEASE_ED25519_PUBLIC_KEYS: &[&str] = &[include_str!(
    "../../../../apps/desktop/resources/release-public-key.pem"
)];

/// Verifies an Ed25519 detached signature against a key ring: Ok when any key verifies it.
pub fn verify_release_signature_any(
    payload: &[u8],
    signature_raw: &[u8],
    public_keys: &[Vec<u8>],
) -> Result<(), String> {
    if public_keys.is_empty() {
        return Err("no trusted Ed25519 release public key".into());
    }
    let mut last = None;
    for key in public_keys {
        match verify_release_signature_bytes(payload, signature_raw, key) {
            Ok(()) => return Ok(()),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| "release cryptographic signature verification failed".into()))
}

/// The Ed25519 keys an update verifies with. `ring` is the built-in ring of a release build (Some only
/// when the running build has a release channel): then those keys alone are trusted, and a key named by
/// `--public-key`, `GOAT2_RELEASE_PUBLIC_KEY_PATH` or `GOAT2_RELEASE_PUBLIC_KEY` is refused unless it is
/// one of them. Local and dev builds (`ring` None) keep [resolve_public_key_bytes_from].
pub(super) fn resolve_public_keys(
    options: &Options,
    ring: Option<&[&str]>,
) -> Result<Vec<Vec<u8>>, String> {
    let exe_dir = std::env::current_exe()
        .and_then(fs::canonicalize)
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    resolve_public_keys_from(
        options,
        |name| std::env::var(name).ok(),
        exe_dir.as_deref(),
        ring,
    )
}

pub(super) fn resolve_public_keys_from(
    options: &Options,
    env: impl Fn(&str) -> Option<String>,
    exe_dir: Option<&Path>,
    ring: Option<&[&str]>,
) -> Result<Vec<Vec<u8>>, String> {
    let Some(ring) = ring else {
        return Ok(vec![resolve_public_key_bytes_from(options, env, exe_dir)?]);
    };
    let mut trusted = Vec::with_capacity(ring.len());
    for pem in ring {
        trusted.push(decode_ed25519_public_key(pem.as_bytes())?);
    }
    if trusted.is_empty() {
        return Err("this release build has no built-in Ed25519 release key".into());
    }
    // A key given by hand (option, either variable) is refused unless it is one of the built-in keys;
    // the file beside goat2-host is never read.
    let given_path = options.public_key.clone().or_else(|| {
        env("GOAT2_RELEASE_PUBLIC_KEY_PATH")
            .filter(|path| !path.trim().is_empty())
            .map(PathBuf::from)
    });
    let mut given = Vec::new();
    if let Some(path) = given_path {
        given.push(read_regular_bounded(
            &path,
            MAX_PUBLIC_KEY_BYTES,
            "trusted release public key file",
        )?);
    }
    if let Some(inline) = env("GOAT2_RELEASE_PUBLIC_KEY").filter(|v| !v.trim().is_empty()) {
        given.push(inline.into_bytes());
    }
    for raw in given {
        let key = decode_ed25519_public_key(&raw)?;
        if !trusted.contains(&key) {
            return Err(
                "release builds trust only their built-in Ed25519 release keys: drop --public-key / GOAT2_RELEASE_PUBLIC_KEY_PATH / GOAT2_RELEASE_PUBLIC_KEY"
                    .into(),
            );
        }
    }
    Ok(trusted.into_iter().map(|key| key.to_vec()).collect())
}

pub(super) fn resolve_public_key_bytes_from(
    options: &Options,
    env: impl Fn(&str) -> Option<String>,
    exe_dir: Option<&Path>,
) -> Result<Vec<u8>, String> {
    if let Some(ref key_path) = options.public_key {
        return read_regular_bounded(
            key_path,
            MAX_PUBLIC_KEY_BYTES,
            "trusted release public key file",
        );
    }
    if let Some(path) = env("GOAT2_RELEASE_PUBLIC_KEY_PATH")
        && !path.trim().is_empty()
    {
        return read_regular_bounded(
            Path::new(&path),
            MAX_PUBLIC_KEY_BYTES,
            "trusted release public key file",
        );
    }
    if let Some(inline) = env("GOAT2_RELEASE_PUBLIC_KEY")
        && !inline.trim().is_empty()
    {
        if inline.len() as u64 > MAX_PUBLIC_KEY_BYTES {
            return Err("trusted release public key is too large".into());
        }
        return Ok(inline.into_bytes());
    }
    // The key the server archive ships beside goat2-host: as trusted as the running binary.
    if let Some(dir) = exe_dir {
        let shipped = dir.join(RELEASE_PUBLIC_KEY_FILE);
        match fs::symlink_metadata(&shipped) {
            Ok(_) => {
                return read_regular_bounded(
                    &shipped,
                    MAX_PUBLIC_KEY_BYTES,
                    "release public key beside goat2-host",
                );
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err("release public key beside goat2-host is unreadable".into()),
        }
    }
    Err(format!(
        "trusted release public key is required: none beside goat2-host ({RELEASE_PUBLIC_KEY_FILE}); pass --public-key or set GOAT2_RELEASE_PUBLIC_KEY_PATH / GOAT2_RELEASE_PUBLIC_KEY"
    ))
}
