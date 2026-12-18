//! autocert's DirCache on disk (golang.org/x/crypto v0.58.0 acme/autocert/cache.go), so a Go relay's cache directory
//! keeps working when the Rust relay takes over and back:
//!
//! - the certificate file is named by the host (certKey.String(), autocert.go:216-224; the "+rsa" variant is never
//!   written, see the module doc) and holds one PEM private key, then the chain as CERTIFICATE blocks
//!   (cachePut, autocert.go:517-549). Go writes the key as SEC1 "EC PRIVATE KEY" (encodeECDSAKey,
//!   autocert.go:552-558); it reads PKCS#1, PKCS#8 and SEC1 (parsePrivateKey, autocert.go:1073-1093). Here SEC1 is
//!   written and SEC1 and PKCS#8 P-256 keys are read.
//! - the ACME account key is "acme_account+key", read before the legacy "acme_account.key" (accountKey,
//!   autocert.go:933-974), a P-256 key written as SEC1.
//! - files are written atomically: a 0600 temporary file in the directory, renamed over the name
//!   (DirCache.Put and writeTempFile, cache.go:66-93,118-136); the directory is created 0700 (cache.go:67).

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use base64::Engine as _;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use rustls::sign::CertifiedKey;
use zeroize::Zeroizing;

use super::der;
use super::prepare::go_error_text;

/// The account key's cache name (autocert.go:934).
pub(crate) const ACCOUNT_KEY: &str = "acme_account+key";
/// The name older autocert versions used, still read (autocert.go:937).
pub(crate) const LEGACY_ACCOUNT_KEY: &str = "acme_account.key";

/// The cache directory.
#[derive(Clone, Debug)]
pub(crate) struct DirCache {
    dir: PathBuf,
}

impl DirCache {
    pub(crate) fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
        }
    }

    /// The file of a cache name. Names are the validated host or the constants above, never a path.
    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// The bytes cached under name; None when there is no such file (Go's ErrCacheMiss, cache.go:58-60).
    pub(crate) fn get(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
        let path = self.path(name);
        match fs::read(&path) {
            Ok(data) => Ok(Some(Zeroizing::new(data))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io::Error::new(
                e.kind(),
                format!("read {}: {}", path.display(), go_error_text(&e)),
            )),
        }
    }

    /// Writes data under name: MkdirAll 0700, a 0600 temporary file next to it, then a rename (cache.go:66-93).
    pub(crate) fn put(&self, name: &str, data: &[u8]) -> io::Result<()> {
        create_private_dir_all(&self.dir)?;
        let (tmp, mut file) = self.temp_file(name)?;
        let written = file.write_all(data).and_then(|()| file.sync_all());
        drop(file);
        let renamed = written.and_then(|()| fs::rename(&tmp, self.path(name)));
        if let Err(e) = renamed {
            let _ = fs::remove_file(&tmp);
            return Err(io::Error::new(
                e.kind(),
                format!("write {}: {}", self.path(name).display(), go_error_text(&e)),
            ));
        }
        sync_dir(&self.dir);
        Ok(())
    }

    /// os.CreateTemp(dir, name): name followed by random digits, created exclusively with mode 0600.
    fn temp_file(&self, name: &str) -> io::Result<(PathBuf, fs::File)> {
        let mut last = None;
        for _ in 0..100 {
            let tmp = self.path(&format!("{name}{}", rand::random::<u32>()));
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            match options.open(&tmp) {
                Ok(file) => return Ok((tmp, file)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = Some(e),
                Err(e) => {
                    return Err(io::Error::new(
                        e.kind(),
                        format!("create {}: {}", tmp.display(), go_error_text(&e)),
                    ));
                }
            }
        }
        Err(last.unwrap_or_else(|| io::Error::other("no temporary file name left")))
    }
}

/// MkdirAll with mode 0700 for every directory it creates (umask still applies, as in Go).
pub(crate) fn create_private_dir_all(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("mkdir {}: {}", dir.display(), go_error_text(&e)),
        )
    })
}

/// Makes the rename durable where the platform allows it; Go does not, so a failure here is not an error.
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// A cached certificate file, parsed: the chain and its key as P-256 PKCS#8.
pub(crate) struct CertFile {
    pub chain: Vec<CertificateDer<'static>>,
    pub key_pkcs8: Zeroizing<Vec<u8>>,
}

/// A certificate checked by validCert, ready to serve.
pub(crate) struct ValidCert {
    pub certified: Arc<CertifiedKey>,
    pub not_before: SystemTime,
    pub not_after: SystemTime,
    pub key_pkcs8: Zeroizing<Vec<u8>>,
}

/// Parses a certificate file the way cacheGet does (autocert.go:470-515): the first PEM block must be a private
/// key, every block after it a certificate, and nothing may follow the last block. The error says why the file is
/// a cache miss, without its content.
pub(crate) fn parse_cert_file(data: &[u8]) -> Result<CertFile, String> {
    use rustls::pki_types::pem::SectionKind;
    if !ends_after_last_block(data) {
        // "Leftover content not consumed by pem.Decode. Corrupt. Ignore." (autocert.go:500-503)
        return Err("acme/autocert: leftover content after the certificate chain".into());
    }
    let mut rd = data;
    let mut key: Option<Zeroizing<Vec<u8>>> = None;
    let mut chain = Vec::new();
    loop {
        let section = rustls::pki_types::pem::from_buf(&mut rd)
            .map_err(|_| "acme/autocert: corrupt PEM".to_owned())?;
        let Some((kind, der)) = section else { break };
        let der = Zeroizing::new(der);
        match (&key, kind) {
            (None, SectionKind::EcPrivateKey) => {
                key = Some(der::sec1_to_pkcs8(&der).map_err(|e| format!("acme/autocert: {e}"))?);
            }
            (None, SectionKind::PrivateKey) => {
                der::check_p256_pkcs8(&der).map_err(|e| format!("acme/autocert: {e}"))?;
                key = Some(der);
            }
            (None, SectionKind::RsaPrivateKey) => {
                return Err("acme/autocert: key type does not match expected value".into());
            }
            (None, _) => return Err("acme/autocert: no private key in front of the chain".into()),
            (Some(_), SectionKind::Certificate) => chain.push(CertificateDer::from(der.to_vec())),
            (Some(_), _) => return Err("acme/autocert: no public key found".into()),
        }
    }
    let key_pkcs8 = key.ok_or("acme/autocert: no private key in front of the chain")?;
    if chain.is_empty() {
        return Err("acme/autocert: no public key found".into());
    }
    Ok(CertFile { chain, key_pkcs8 })
}

/// Whether nothing follows the last "-----END ...-----" line (and its line break), as pem.Decode leaves it.
fn ends_after_last_block(data: &[u8]) -> bool {
    const END: &[u8] = b"-----END ";
    let Some(at) = data.windows(END.len()).rposition(|w| w == END) else {
        return true;
    };
    let tail = &data[at..];
    match tail.iter().position(|b| *b == b'\n') {
        Some(nl) => tail[nl + 1..].is_empty(),
        None => true,
    }
}

/// validCert (autocert.go:1099-1157): the leaf is valid at now, names host, and its public key is key's. The
/// January 2022 Let's Encrypt revocation check (isRevokedLetsEncrypt) is not ported: every certificate it matched
/// expired by May 2022, so the expiry check refuses it anyway.
pub(crate) fn valid_cert(
    host: &str,
    chain: Vec<CertificateDer<'static>>,
    key_pkcs8: Zeroizing<Vec<u8>>,
    now: SystemTime,
    provider: &CryptoProvider,
) -> Result<ValidCert, String> {
    let leaf = chain.first().ok_or("acme/autocert: no public key found")?;
    let (not_before, not_after) =
        der::cert_validity(leaf).map_err(|_| "acme/autocert: no public key found")?;
    if now < not_before {
        return Err("acme/autocert: certificate is not valid yet".into());
    }
    if now > not_after {
        return Err("acme/autocert: expired certificate".into());
    }
    let parsed = rustls::server::ParsedCertificate::try_from(leaf)
        .map_err(|_| "acme/autocert: no public key found")?;
    let name = ServerName::try_from(host)
        .map_err(|_| format!("x509: certificate is not valid for {host}"))?;
    rustls::client::verify_server_name(&parsed, &name)
        .map_err(|_| format!("x509: certificate is not valid for {host}"))?;
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_pkcs8.to_vec()));
    let certified = CertifiedKey::from_der(chain, key, provider).map_err(|e| match e {
        rustls::Error::InconsistentKeys(_) => {
            "acme/autocert: private key does not match public key".to_owned()
        }
        _ => "acme/autocert: private key cannot sign".to_owned(),
    })?;
    Ok(ValidCert {
        certified: Arc::new(certified),
        not_before,
        not_after,
        key_pkcs8,
    })
}

/// The certificate file Go writes: the key as SEC1 "EC PRIVATE KEY", then each certificate (cachePut).
pub(crate) fn encode_cert_file(
    chain: &[CertificateDer<'_>],
    key_pkcs8: &[u8],
) -> Result<Zeroizing<Vec<u8>>, String> {
    let sec1 = der::pkcs8_to_sec1(key_pkcs8).map_err(|e| format!("acme/autocert: {e}"))?;
    let mut out = Zeroizing::new(Vec::new());
    pem_encode(&mut out, "EC PRIVATE KEY", &sec1);
    for cert in chain {
        pem_encode(&mut out, "CERTIFICATE", cert);
    }
    Ok(out)
}

/// The account key file Go writes: SEC1 "EC PRIVATE KEY" (accountKey, autocert.go:956-962).
pub(crate) fn encode_account_key(key_pkcs8: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
    let sec1 = der::pkcs8_to_sec1(key_pkcs8).map_err(|e| format!("acme/autocert: {e}"))?;
    let mut out = Zeroizing::new(Vec::new());
    pem_encode(&mut out, "EC PRIVATE KEY", &sec1);
    Ok(out)
}

/// Reads an account key file as accountKey does (autocert.go:967-973): the first PEM block must be a private key.
/// instant-acme signs with P-256 only, so an RSA account key (Go could use one) is refused with its own message.
pub(crate) fn parse_account_key(data: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
    use rustls::pki_types::pem::SectionKind;
    let mut rd = data;
    let first = rustls::pki_types::pem::from_buf(&mut rd).ok().flatten();
    let Some((kind, der)) = first else {
        return Err("acme/autocert: invalid account key found in cache".into());
    };
    let der = Zeroizing::new(der);
    match kind {
        SectionKind::EcPrivateKey => der::sec1_to_pkcs8(&der)
            .map_err(|_| "acme/autocert: failed to parse private key".into()),
        SectionKind::PrivateKey => der::check_p256_pkcs8(&der).map(|()| der).map_err(|_| {
            "acme/autocert: unsupported account key type in cache (ECDSA P-256 only)".into()
        }),
        SectionKind::RsaPrivateKey => {
            Err("acme/autocert: unsupported account key type in cache (ECDSA P-256 only)".into())
        }
        _ => Err("acme/autocert: invalid account key found in cache".into()),
    }
}

/// pem.Encode: base64 in 64-column lines between BEGIN and END lines.
fn pem_encode(out: &mut Vec<u8>, label: &str, der: &[u8]) {
    let b64 = Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(der));
    out.extend_from_slice(format!("-----BEGIN {label}-----\n").as_bytes());
    for line in b64.as_bytes().chunks(64) {
        out.extend_from_slice(line);
        out.push(b'\n');
    }
    out.extend_from_slice(format!("-----END {label}-----\n").as_bytes());
}

/// A new P-256 key as PKCS#8 (autocert generates ECDSA P-256 keys for certificates and accounts,
/// autocert.go:640-642,940-942).
pub(crate) fn generate_p256_pkcs8() -> Result<Zeroizing<Vec<u8>>, String> {
    let rng = ring::rand::SystemRandom::new();
    let doc = ring::signature::EcdsaKeyPair::generate_pkcs8(
        &ring::signature::ECDSA_P256_SHA256_ASN1_SIGNING,
        &rng,
    )
    .map_err(|_| "acme/autocert: generating a P-256 key failed".to_owned())?;
    Ok(Zeroizing::new(doc.as_ref().to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::acme::testdata::{GO_CACHE_FILE, HOST, fixture_blocks, utc};

    fn provider() -> CryptoProvider {
        rustls::crypto::ring::default_provider()
    }

    #[test]
    fn p3d_cache_reads_the_go_fixture_and_writes_it_back_byte_for_byte() {
        let file = parse_cert_file(GO_CACHE_FILE.as_bytes()).unwrap();
        assert_eq!(file.chain.len(), 2);
        let valid = valid_cert(
            HOST,
            file.chain.clone(),
            file.key_pkcs8.clone(),
            utc(2026, 10, 1),
            &provider(),
        )
        .unwrap();
        assert_eq!(
            (valid.not_before, valid.not_after),
            (utc(2026, 9, 1), utc(2026, 11, 30))
        );
        // Our writer produces exactly what Go's cachePut wrote.
        let written = encode_cert_file(&file.chain, &file.key_pkcs8).unwrap();
        assert_eq!(std::str::from_utf8(&written).unwrap(), GO_CACHE_FILE);
    }

    #[test]
    fn p3d_cache_reads_pkcs8_keys() {
        let blocks = fixture_blocks();
        let pkcs8 = der::sec1_to_pkcs8(&blocks[0].1).unwrap();
        let mut text = Zeroizing::new(Vec::new());
        pem_encode(&mut text, "PRIVATE KEY", &pkcs8);
        let chain_at = GO_CACHE_FILE.find("-----BEGIN CERTIFICATE").unwrap();
        text.extend_from_slice(&GO_CACHE_FILE.as_bytes()[chain_at..]);
        let file = parse_cert_file(&text).unwrap();
        assert!(
            valid_cert(
                HOST,
                file.chain,
                file.key_pkcs8,
                utc(2026, 10, 1),
                &provider()
            )
            .is_ok()
        );
    }

    #[test]
    fn p3d_cache_refuses_what_validcert_refuses() {
        let file = || parse_cert_file(GO_CACHE_FILE.as_bytes()).unwrap();
        let check = |host: &str, now| {
            let f = file();
            valid_cert(host, f.chain, f.key_pkcs8, now, &provider()).err()
        };
        assert_eq!(
            check(HOST, utc(2026, 8, 31)).as_deref(),
            Some("acme/autocert: certificate is not valid yet")
        );
        assert_eq!(
            check(HOST, utc(2026, 12, 1)).as_deref(),
            Some("acme/autocert: expired certificate")
        );
        assert_eq!(
            check("other.example.test", utc(2026, 10, 1)).as_deref(),
            Some("x509: certificate is not valid for other.example.test")
        );
        // The CA certificate alone in front: wrong key for that leaf.
        let mut f = file();
        f.chain.remove(0);
        assert!(valid_cert(HOST, f.chain, f.key_pkcs8, utc(2026, 10, 1), &provider()).is_err());
        // Another P-256 key.
        let f = file();
        let other = generate_p256_pkcs8().unwrap();
        assert_eq!(
            valid_cert(HOST, f.chain, other, utc(2026, 10, 1), &provider())
                .err()
                .as_deref(),
            Some("acme/autocert: private key does not match public key")
        );
    }

    #[test]
    fn p3d_cache_treats_corrupt_files_as_misses() {
        let chain_at = GO_CACHE_FILE.find("-----BEGIN CERTIFICATE").unwrap();
        let cases: Vec<(String, &str)> = vec![
            (format!("{GO_CACHE_FILE}x"), "leftover"),
            (format!("{GO_CACHE_FILE}\n"), "leftover"),
            (GO_CACHE_FILE[chain_at..].to_owned(), "no private key"),
            (GO_CACHE_FILE[..chain_at].to_owned(), "no public key found"),
            (
                format!(
                    "{}{}",
                    &GO_CACHE_FILE[..chain_at],
                    &GO_CACHE_FILE[..chain_at]
                ),
                "no public key found",
            ),
            (
                "-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----\n".to_owned(),
                "key type",
            ),
            (
                "-----BEGIN EC PRIVATE KEY-----\n!!!!\n-----END EC PRIVATE KEY-----\n".to_owned(),
                "corrupt PEM",
            ),
            (String::new(), "no private key"),
        ];
        for (text, want) in cases {
            let err = parse_cert_file(text.as_bytes())
                .err()
                .unwrap_or_else(|| panic!("accepted: {want}"));
            assert!(err.contains(want), "{err} vs {want}");
            assert!(!err.contains("BEGIN"), "{err}");
        }
        // Text before the first block is skipped, as pem.Decode does.
        assert!(parse_cert_file(format!("junk\n{GO_CACHE_FILE}").as_bytes()).is_ok());
    }

    #[test]
    fn p3d_cache_account_keys() {
        let blocks = fixture_blocks();
        let pkcs8 = der::sec1_to_pkcs8(&blocks[0].1).unwrap();
        let text = encode_account_key(&pkcs8).unwrap();
        assert!(text.starts_with(b"-----BEGIN EC PRIVATE KEY-----\n"));
        assert_eq!(
            parse_account_key(&text).unwrap().as_slice(),
            pkcs8.as_slice()
        );
        let mut pkcs8_text = Zeroizing::new(Vec::new());
        pem_encode(&mut pkcs8_text, "PRIVATE KEY", &pkcs8);
        assert_eq!(
            parse_account_key(&pkcs8_text).unwrap().as_slice(),
            pkcs8.as_slice()
        );
        assert_eq!(
            parse_account_key(b"nothing").err().as_deref(),
            Some("acme/autocert: invalid account key found in cache")
        );
        let cert_first = &GO_CACHE_FILE[GO_CACHE_FILE.find("-----BEGIN CERTIFICATE").unwrap()..];
        assert_eq!(
            parse_account_key(cert_first.as_bytes()).err().as_deref(),
            Some("acme/autocert: invalid account key found in cache")
        );
    }

    #[test]
    fn p3d_cache_writes_atomically_with_private_modes() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = DirCache::new(&tmp.path().join("made"));
        assert_eq!(cache.get(HOST).unwrap(), None);
        cache.put(HOST, b"one").unwrap();
        cache.put(HOST, b"two").unwrap();
        assert_eq!(
            cache.get(HOST).unwrap().as_deref().map(|v| v.as_slice()),
            Some(&b"two"[..])
        );
        let names: Vec<_> = fs::read_dir(tmp.path().join("made"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            names,
            vec![std::ffi::OsString::from(HOST)],
            "no temporary file left"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&cache.path(HOST)), 0o600);
            assert_eq!(mode(&tmp.path().join("made")), 0o700);
        }
        // A failed write leaves the old file and no temporary file.
        let blocked = DirCache::new(&cache.path(HOST));
        assert!(blocked.put("x", b"y").is_err());
        assert_eq!(
            cache.get(HOST).unwrap().as_deref().map(|v| v.as_slice()),
            Some(&b"two"[..])
        );
    }
}
