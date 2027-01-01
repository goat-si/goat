//! One extra file of the release this host was built from, trusted only as far as an update would be.
use super::*;

/// Downloads `name` from the running build's own release into memory. Its SHA-256 comes from the
/// signed SHA256SUMS, checked with the keys and the policy an update uses. Blocking.
pub fn fetch_release_asset(name: &str, max_bytes: u64, scratch: &Path) -> Result<Vec<u8>, String> {
    let current = goat2_host_kit::build_info::version();
    let channel =
        release_source::channel_of(&current).ok_or("this build was not published as a release")?;
    let mut options = Options::parse(Vec::new())?;
    let source = options.base_url.as_deref().ok_or("no release base URL")?;
    let base = format!("{}/", resolve_installer_base_url(source)?);
    options.base_url = Some(base);
    options.version = current;
    let trust = pq::resolve_trust(
        Some(channel),
        pq::EMBEDDED_RELEASE_MLDSA65_PUBLIC_KEY_PEM,
        None,
        options.mldsa65_policy,
    )?;
    let keys = resolve_public_keys(&options, Some(EMBEDDED_RELEASE_ED25519_PUBLIC_KEYS))?;
    let release = download(&options, scratch, trust.wants_signature())?;
    release.obtain_asset(name, max_bytes, &keys, &trust)
}
