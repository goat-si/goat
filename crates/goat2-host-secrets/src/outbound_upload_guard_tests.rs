use super::OutboundUploadFindingKind::{
    CredentialPatternDetected as Credential, LiveSecretDetected as LiveSecret,
    PrivateKeyMaterial as PrivateKey, SensitivePath,
};
use super::*;
use zip::CompressionMethod::{Deflated, Stored};

/// The violation in `result`, which has the stable code and never echoes `secret`.
#[track_caller]
fn refusal(
    case: &str,
    result: Result<(), OutboundUploadViolation>,
    secret: &str,
) -> OutboundUploadViolation {
    let err = result.expect_err(case);
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED, "{case}");
    assert!(!err.message.contains(secret), "{case}: {}", err.message);
    err
}

#[track_caller]
fn refused(name: &str, bytes: &[u8], secret: &str) -> OutboundUploadViolation {
    refusal(name, check_outbound_upload_bytes(Some(name), bytes), secret)
}

/// [refused] with a finding of `kind` and a message that has every one of `parts`.
#[track_caller]
fn refused_as(
    name: &str,
    bytes: &[u8],
    secret: &str,
    kind: OutboundUploadFindingKind,
    parts: &[&str],
) -> OutboundUploadViolation {
    let case = format!("{name} as {kind:?} naming {parts:?}");
    let err = refusal(
        &case,
        check_outbound_upload_bytes(Some(name), bytes),
        secret,
    );
    assert_eq!(err.kind, kind, "{case}");
    for part in parts {
        assert!(err.message.contains(part), "{case}: {}", err.message);
    }
    err
}

fn check_on_disk(name: &str, bytes: &[u8]) -> Result<(), OutboundUploadViolation> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).unwrap();
    check_outbound_upload_file(&path)
}

#[test]
fn blocks_sensitive_paths_and_allows_env_templates_unless_content_has_secrets() {
    for bad in [
        "/home/alice/.ssh/id_rsa",
        "/home/alice/.aws/credentials",
        "/work/app/.env",
        "/work/app/.env.production",
        "/work/cert.pem",
        "/home/alice/.goat2/secrets/mcp-oauth.sealed",
        "/home/alice/.goat2/secret-files/thr_a/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "/home/alice/.goat2/host.json",
        r"C:\Users\alice\.AWS\Credentials",
        r"C:\work\.env.local",
        // Pen identity, mesh, provider homes and GOAT auth stores.
        "/home/alice/.goat2/pen/identity.json",
        "/home/alice/.goat2-dev/pen/identity.json",
        "/home/alice/.goat2-release/pen/entitlement.token",
        "/home/alice/.goat2/mesh/phones.json",
        "/home/alice/.goat2/mesh/offline-trust.sqlite",
        "/home/alice/.goat2/mesh/custom-state.json",
        "/home/alice/.goat2/provider-homes/codex-1/auth.json",
        "/home/alice/.goat2/provider-homes/claude-2/settings.json",
        "/home/alice/.goat2/claude-home/.credentials.json",
        "/home/alice/.goat2/forge-credentials/github.json",
        "/home/alice/.goat2/mcp-keys/agent-surface-operation-key",
        "/home/alice/.goat2/client-tokens.json",
        "/home/alice/.goat2/provider-secrets.json",
        "/home/alice/.goat2/cache/mcp-lazy/key",
        "/home/alice/.goat2/x/../pen/identity.json",
        "/srv/custom-data/pen/identity.json",
        "/srv/custom-data/mesh/phones.json",
        "/srv/custom-data/provider-homes/codex-2/auth.json",
        "/srv/custom-data/client-tokens.json",
        r"C:\Users\alice\.goat2\pen\identity.json",
        r"C:\Users\alice\.goat2\client-tokens.json",
        r"C:.env",
    ] {
        let err = check_outbound_upload_path(Path::new(bad)).expect_err(bad);
        assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED, "{bad}");
        assert_eq!(err.kind, SensitivePath, "{bad}");
    }

    for ok in [
        // Safe templates pass path check.
        "/work/.env.example",
        "/work/.env.sample",
        "/work/.env.template",
        "/work/report.txt",
        // Benign project paths (crate names like goat2-pen-store) and GOAT managed worktrees remain allowed.
        "/work/goat/crates/goat2-pen-store/src/identity.rs",
        "/work/goat/crates/goat2-mesh/src/lib.rs",
        "/home/alice/.goat2/worktrees/goat/branch-1/pen/internal/state.go",
        "/home/alice/.goat2/worktrees/goat/branch-1/src/mesh/mod.rs",
        "/home/alice/.goat2/worktrees/goat/branch-1/docs/provider-homes/readme.md",
        "/home/alice/.goat2/worktrees/goat/branch-1/fixtures/pen/identity.json",
    ] {
        assert!(
            check_outbound_upload_path(Path::new(ok)).is_ok(),
            "{ok} should pass path check"
        );
    }

    // Template containing a real secret is still blocked by content scan.
    let secret = "sk-proj-1234567890abcdefghij1234567890";
    let secret_env = format!("OPENAI_API_KEY={secret}\n");
    refused(".env.example", secret_env.as_bytes(), secret);
}

// Custom on-disk GOAT data_dir (identified by store.lock + generation markers) blocks pen/ & mesh/
// while keeping worktrees/ allowed.
#[test]
fn custom_data_dir_blocks_pen_and_mesh_and_allows_worktrees() {
    let data_dir = tempfile::tempdir().unwrap();
    std::fs::write(data_dir.path().join("store.lock"), b"").unwrap();
    std::fs::write(data_dir.path().join("generation"), b"1").unwrap();
    let files = [
        ("pen/custom-state.json", true),
        ("mesh/custom-peer.json", true),
        ("worktrees/proj/wt/fixtures/pen/identity.json", false),
    ]
    .map(|(name, blocked)| (data_dir.path().join(name), name, blocked));
    for (path, ..) in &files {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"{}").unwrap();
    }
    for (path, name, blocked) in &files {
        let result = check_outbound_upload_path(path);
        assert_eq!(result.is_err(), *blocked, "custom data_dir {name}");
    }
}

#[test]
fn blocks_binary_prefixed_private_key_late_offset_secret_and_live_secret() {
    // 0xFF binary prefix before PEM key must not bypass scanning.
    let binary_pem = b"\xff\xfe\x00\x01-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n";
    refused_as("blob.bin", binary_pem, "OPENSSH", PrivateKey, &[]);

    // Secret appended past the first 256 KiB chunk must still be caught.
    let token = "eyJhbGciOiJIUzI1NiJ9.payload1234567890.sig1234567890";
    let mut large = vec![b'a'; 300 * 1024];
    large.extend_from_slice(format!("\nAuthorization: Bearer {token}\n").as_bytes());
    refused("log.txt", &large, token);

    // Registered live secret is blocked even if it has no standard token prefix.
    let canary = "goat2-upload-canary-live-secret-99887766";
    let _guard = goat2_secret_redaction::register_live_secret(canary);
    let hello = format!("hello {canary}");
    refused_as("notes.txt", hello.as_bytes(), canary, LiveSecret, &[]);
}

#[test]
fn avoids_false_positives_on_git_shas_and_benign_numeric_json_metadata() {
    let benign = br#"{
        "commit": "f5ffafa725111d90cf33121ff4f067734c7c0f59",
        "tokenCount": 42,
        "maxTokens": 8192,
        "usedTokens": 1234,
        "sessionId": 99
    }"#;
    check_outbound_upload_bytes(Some("metrics.json"), benign)
        .expect("benign stats JSON with git SHA and numeric tokenCount must pass");
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

/// Overwrites the bytes at `at` with `field`.
fn put(bytes: &mut [u8], at: usize, field: &[u8]) {
    bytes[at..at + field.len()].copy_from_slice(field);
}

/// A DEX header without a checksum or map_list, followed by `body`.
fn build_dex_header(body: &[u8]) -> Vec<u8> {
    let header_size: usize = 0x70;
    let file_size = header_size + body.len();
    let mut dex = vec![0u8; header_size];
    put(&mut dex, 0, b"dex\n035\0");
    put(&mut dex, 32, &(file_size as u32).to_le_bytes());
    put(&mut dex, 36, &(header_size as u32).to_le_bytes());
    put(&mut dex, 40, &0x1234_5678u32.to_le_bytes());
    dex.extend_from_slice(body);
    dex
}

fn build_valid_dex(payload: &[u8]) -> Vec<u8> {
    let data_off: usize = 0x70;
    // Align map_list on 4 bytes right after payload, with 2 items (header + map_list).
    let mut data = payload.to_vec();
    data.resize(payload.len().next_multiple_of(4), 0);
    let map_off = (data_off + data.len()) as u32;
    // map_list: 2 entries — TYPE_HEADER_ITEM (0x0000) @ 0 and TYPE_MAP_LIST (0x1000) @ map_off.
    for word in [2, 0x0000, 1, 0, 0x1000, 1, map_off] {
        data.extend_from_slice(&word.to_le_bytes());
    }
    let mut dex = build_dex_header(&data);
    put(&mut dex, 52, &map_off.to_le_bytes());
    put(&mut dex, 104, &(data.len() as u32).to_le_bytes());
    put(&mut dex, 108, &(data_off as u32).to_le_bytes());
    // Mandatory DEX Adler-32 checksum over bytes[12..file_size].
    let checksum = crate::outbound_upload_binary::adler32(&dex[12..]);
    put(&mut dex, 8, &checksum.to_le_bytes());
    dex
}

/// An ELF whose one section covers `payload`, with `gap` unreferenced between header and section.
fn build_elf64(gap: &[u8], payload: &[u8]) -> Vec<u8> {
    let ehdr_size: usize = 64;
    let shdr_size: usize = 64;
    let payload_off = ehdr_size + gap.len();
    let shoff = payload_off + payload.len();
    let mut elf = vec![0u8; shoff + shdr_size];
    put(&mut elf, 0, b"\x7fELF");
    elf[4] = 2; // ELFCLASS64
    elf[5] = 1; // ELFDATA2LSB
    elf[6] = 1; // EV_CURRENT
    put(&mut elf, 16, &3u16.to_le_bytes()); // ET_DYN (.so)
    put(&mut elf, 18, &183u16.to_le_bytes()); // EM_AARCH64
    put(&mut elf, 20, &1u32.to_le_bytes()); // EV_CURRENT
    put(&mut elf, 40, &(shoff as u64).to_le_bytes()); // e_shoff
    put(&mut elf, 52, &(ehdr_size as u16).to_le_bytes()); // e_ehsize
    put(&mut elf, 58, &(shdr_size as u16).to_le_bytes()); // e_shentsize
    put(&mut elf, 60, &1u16.to_le_bytes()); // e_shnum
    put(&mut elf, ehdr_size, gap);
    put(&mut elf, payload_off, payload);
    // Section 0 (PROGBITS covering payload)
    put(&mut elf, shoff + 4, &1u32.to_le_bytes()); // SHT_PROGBITS
    put(&mut elf, shoff + 24, &(payload_off as u64).to_le_bytes());
    put(&mut elf, shoff + 32, &(payload.len() as u64).to_le_bytes());
    elf
}

fn build_zip(entries: &[(&str, &[u8], zip::CompressionMethod)]) -> Vec<u8> {
    build_zip_with_comment("", entries)
}

fn build_zip_with_comment(
    comment: &str,
    entries: &[(&str, &[u8], zip::CompressionMethod)],
) -> Vec<u8> {
    use std::io::Write as _;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    writer.set_comment(comment).unwrap();
    for (name, data, method) in entries {
        let opts = zip::write::SimpleFileOptions::default().compression_method(*method);
        writer.start_file(*name, opts).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// Where the Central Directory of `zip` starts.
fn cd_at(zip: &[u8]) -> usize {
    zip.windows(4).position(|w| w == b"PK\x01\x02").unwrap()
}

/// Where the End Of Central Directory record of `zip` starts.
fn eocd_at(zip: &[u8]) -> usize {
    zip.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap()
}

/// Inserts `bytes` at `at`, before the Central Directory, and moves its offset in the EOCD along.
fn insert_before_cd(zip: &mut Vec<u8>, at: usize, bytes: &[u8]) {
    zip.splice(at..at, bytes.iter().copied());
    let cd_off_field = eocd_at(zip) + 16;
    let cd_off = u32_at(zip, cd_off_field) + bytes.len() as u32;
    put(zip, cd_off_field, &cd_off.to_le_bytes());
}

#[test]
fn fixture_apk_with_public_constants_and_binary_string_tables_passes() {
    let dex = build_valid_dex(
        concat!(
            "NIST_P256_P=ffffffff00000001000000000000000000000000ffffffffffffffffffffffff\0",
            "NIST_P256_B=5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604b\0",
            "Authorization:\0Bearer \0token=\0nextString\0password=\0inputField\0",
            "Basic Constraints\0",
            "4532015112830366\0"
        )
        .as_bytes(),
    );
    let so = build_elf64(
        b"",
        concat!(
            "GNU\0build-id:f5ffafa725111d90cf33121ff4f067734c7c0f59\0",
            "--password\0usage\0secret=\0field\0"
        )
        .as_bytes(),
    );
    let manifest = b"Manifest-Version: 1.0\nCreated-By: Android Gradle\n";
    let apk = build_zip(&[
        ("classes15.dex", &dex, Stored),
        ("lib/arm64-v8a/libnative.so", &so, Stored),
        ("META-INF/MANIFEST.MF", manifest, Deflated),
    ]);

    check_outbound_upload_bytes(Some("app-previewDebug.apk"), &apk).expect(
        "clean APK with NIST P-256 constants, build IDs, and binary string tables must pass",
    );

    check_on_disk("app-previewDebug.apk", &apk)
        .expect("on-disk clean APK with compiled binaries must pass");
}

#[test]
fn blocks_text_secret_with_pattern_and_location_without_echoing_value() {
    let secret = "sk-proj-99887766554433221100aabbccddeeff";
    let payload = format!("line one\nline two\nOPENAI_API_KEY={secret}\n");
    let payload = payload.as_bytes();
    let err = refused_as("notes.txt", payload, secret, Credential, &["line 3"]);
    assert!(
        err.message.contains("openai-style-key") || err.message.contains("secret-assignment"),
        "refusal should name matched pattern: {}",
        err.message
    );
}

#[test]
fn blocks_renamed_text_secret_disguised_as_binary_or_apk() {
    let secret = "plain_env_secret_value_991122";
    let text = format!("header\nAPI_SECRET={secret}\n");
    let parts = ["secret-assignment", "line 2"];
    for name in ["fake-release.apk", "libfake.so", "classes.dex"] {
        refused_as(name, text.as_bytes(), secret, Credential, &parts);
        let on_disk = check_on_disk(name, text.as_bytes());
        refusal(&format!("on-disk {name}"), on_disk, secret);
    }
}

#[test]
fn blocks_real_key_embedded_in_archive_member_and_reports_member_and_offset() {
    // 1. Real PEM private key embedded in a valid DEX member inside an APK.
    let dex = build_valid_dex(
        b"prefix\0-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----\0",
    );
    let apk = build_zip(&[("classes.dex", &dex, Deflated)]);
    let parts = ["classes.dex", "offset"];
    refused_as("app.apk", &apk, "MIIEowIBAAKCAQEA", PrivateKey, &parts);

    // 2. Real GitHub token embedded in a valid ELF member inside an APK.
    let token = "ghp_1234567890abcdefghijklmnopQRSTUV";
    let so = build_elf64(b"", format!("const\0{token}\0").as_bytes());
    let apk = build_zip(&[("lib/arm64-v8a/libapp.so", &so, Stored)]);
    let parts = ["lib/arm64-v8a/libapp.so", "github-token", "offset"];
    refused_as("app.apk", &apk, token, Credential, &parts);

    // 3. Text secret embedded in a non-binary archive member.
    let secret = "archive_member_plain_secret_5544";
    let config = format!("ok=1\nAPI_SECRET={secret}\n");
    let apk = build_zip(&[("assets/config.txt", config.as_bytes(), Deflated)]);
    let parts = ["assets/config.txt", "secret-assignment", "line 2"];
    refused_as("app.apk", &apk, secret, Credential, &parts);
}

#[test]
fn blocks_magic_prefix_smuggle_and_trailing_polyglot_secrets() {
    let secret = "smuggled_secret_value_7788";
    let tail = format!("\nAPI_SECRET={secret}\n");
    let magic_only = b"\x7fELF\x02\x01\x01\x00".to_vec();
    let clean_elf = build_elf64(b"", b"clean\0");
    let clean_apk = build_zip(&[("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\n", Stored)]);
    for (name, mut payload) in [
        ("libsmuggle.so", magic_only),
        ("libtail.so", clean_elf),
        ("polyglot.apk", clean_apk),
    ] {
        payload.extend_from_slice(tail.as_bytes());
        refused(name, &payload, secret);
    }
}

#[test]
fn blocks_nested_archive_member_comment_sensitive_path_encrypted_member_and_live_secret_in_binary()
{
    // 1. Secret inside a nested JAR inside an APK reports nested member path.
    let secret = "nested_jar_secret_value_31415";
    let properties = format!("host=example\nAPI_SECRET={secret}\n");
    let inner_jar = build_zip(&[("config/app.properties", properties.as_bytes(), Deflated)]);
    let outer_apk = build_zip(&[("libs/inner.jar", &inner_jar, Stored)]);
    let member = "libs/inner.jar!config/app.properties";
    let parts = [member, "secret-assignment", "line 2"];
    refused_as("outer.apk", &outer_apk, secret, Credential, &parts);

    // 2. Sensitive filename inside an archive is blocked even without secret body.
    let body = "APP_ENV=prod\n";
    let env_apk = build_zip(&[("assets/.env", body.as_bytes(), Stored)]);
    refused_as("env.apk", &env_apk, body, SensitivePath, &["assets/.env"]);

    // 3. Archive comment carrying a secret is blocked.
    let secret = "zip_comment_secret_889900";
    let comment = format!("API_SECRET={secret}");
    let apk = build_zip_with_comment(&comment, &[("README.txt", b"ok\n", Stored)]);
    refused_as("comment.apk", &apk, secret, Credential, &[]);

    // 4. Encrypted ZIP member fails closed so password-zipping secrets cannot bypass scanning.
    let mut encrypted_zip = build_zip(&[("payload.txt", b"clean\n", Stored)]);
    // Flip general purpose bit 0 (encrypted flag) in both local file header (+6) and CD header (+8).
    let cd_pos = cd_at(&encrypted_zip);
    encrypted_zip[6] |= 0x01;
    encrypted_zip[cd_pos + 8] |= 0x01;
    let err = refused("locked.zip", &encrypted_zip, "clean\n");
    let pattern = err.pattern.as_deref();
    assert_eq!(pattern, Some("encrypted_archive_member"), "locked.zip");
    assert!(err.message.contains("payload.txt"), "{}", err.message);

    // 5. Registered live secret embedded inside a valid DEX binary is still blocked.
    let canary = "goat2-binary-live-canary-55667788";
    let _guard = goat2_secret_redaction::register_live_secret(canary);
    let dex = build_valid_dex(format!("str\0{canary}\0").as_bytes());
    refused_as("classes.dex", &dex, canary, LiveSecret, &[]);
}

/// An APK Signing Block with one `pair_id` pair.
fn build_signing_block(pair_id: u32, payload: &[u8]) -> Vec<u8> {
    let pair_len = (4 + payload.len()) as u64;
    let size_of_block = 8 + pair_len + 24;
    let mut block = Vec::new();
    block.extend_from_slice(&size_of_block.to_le_bytes());
    block.extend_from_slice(&pair_len.to_le_bytes());
    block.extend_from_slice(&pair_id.to_le_bytes());
    block.extend_from_slice(payload);
    block.extend_from_slice(&size_of_block.to_le_bytes());
    block.extend_from_slice(b"APK Sig Block 42");
    block
}

#[test]
fn allows_android_apk_signing_block_v2_gap_while_blocking_smuggled_gap_secret() {
    let apk_with_gap = |gap: &[u8]| {
        let mut apk = build_zip(&[("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\n", Stored)]);
        let cd_pos = cd_at(&apk);
        insert_before_cd(&mut apk, cd_pos, gap);
        apk
    };

    // A spec-valid APK Signature Scheme v2 pair (pair_id = 0x7109871a).
    let v2_block = build_signing_block(0x7109_871A, b"Authorization:\0X509CertDigest\0token=\0sig");
    check_outbound_upload_bytes(Some("signed.apk"), &apk_with_gap(&v2_block))
        .expect("APK with valid v2 signing block must pass");

    // Fake APK Signing Block with unknown pair ID smuggling a text secret must be BLOCKED.
    let fake_secret = "fake_sigblock_secret_4242";
    let fake_payload = format!("API_SECRET={fake_secret}\n");
    let fake_block = build_signing_block(0xDEAD_BEEF, fake_payload.as_bytes());
    let gap_secret = "hidden_gap_secret_123456";
    let gap = format!("API_SECRET={gap_secret}\n").into_bytes();
    for (name, gap, secret) in [
        ("spoofed-sig.apk", fake_block, fake_secret),
        ("smuggled.apk", gap, gap_secret),
    ] {
        refused_as(name, &apk_with_gap(&gap), secret, Credential, &[]);
    }
}

#[test]
fn blocks_security_review_r1_archive_and_binary_bypass_vectors() {
    let secret = "review_r1_secret_value_881122";
    let pair = format!("API_SECRET={secret}");
    let line = format!("{pair}\n");

    // P0-1: Directory entry with non-zero compressed payload fails closed.
    let mut dir_zip = build_zip(&[("dir/", line.as_bytes(), Stored)]);
    // Force uncompressed_size=0 in both LFH (+22) and CD (+24) while leaving compressed_size > 0.
    let dir_cd = cd_at(&dir_zip);
    put(&mut dir_zip, 22, &0u32.to_le_bytes());
    put(&mut dir_zip, dir_cd + 24, &0u32.to_le_bytes());
    refused("dir-payload.apk", &dir_zip, secret);

    // P0-2a: Secret hidden inside a ZIP member name.
    let name_zip = build_zip(&[(&format!("{pair}.txt"), b"clean\n", Stored)]);

    // P0-2b: Secret hidden inside a ZIP local extra field.
    let mut extra_zip = build_zip(&[("ok.txt", b"clean\n", Stored)]);
    let mut extra_field = 0xBEEFu16.to_le_bytes().to_vec();
    extra_field.extend_from_slice(&(pair.len() as u16).to_le_bytes());
    extra_field.extend_from_slice(pair.as_bytes());
    let lfh_extra_pos = 30 + u16_at(&extra_zip, 26) as usize;
    let extra_len = u16_at(&extra_zip, 28) + extra_field.len() as u16;
    put(&mut extra_zip, 28, &extra_len.to_le_bytes());
    insert_before_cd(&mut extra_zip, lfh_extra_pos, &extra_field);

    // P0-3: Deflated member trailing slack bytes carrying a secret past DEFLATE EOB.
    let mut slack_zip = build_zip(&[("ok.txt", b"hello world hello world", Deflated)]);
    let cd_pos = cd_at(&slack_zip);
    let compressed_size = u32_at(&slack_zip, 18) + pair.len() as u32;
    put(&mut slack_zip, 18, &compressed_size.to_le_bytes());
    put(&mut slack_zip, cd_pos + 20, &compressed_size.to_le_bytes());
    insert_before_cd(&mut slack_zip, cd_pos, pair.as_bytes());

    // P0-4: Binary + deflated ZIP polyglot (valid ELF followed by deflated ZIP with secret).
    let secret_zip = build_zip(&[("assets/secret.txt", line.as_bytes(), Deflated)]);
    let mut polyglot = build_elf64(b"", b"clean\0");
    polyglot.extend_from_slice(&secret_zip);

    // P0-4b: Corrupt/truncated ZIP starting with PK\x03\x04 fails closed.
    let mut corrupt_zip = secret_zip[..secret_zip.len() - 25].to_vec();
    corrupt_zip.extend_from_slice(&[0u8; 64]);
    let err = refused("corrupt.apk", &corrupt_zip, secret);
    let pattern = err.pattern.as_deref();
    assert_eq!(pattern, Some("corrupt_archive"), "corrupt.apk");

    // P1-1: Fake PK\x06\x06 post-CD magic smuggling a secret must NOT downgrade.
    let mut post_cd_zip = build_zip(&[("ok.txt", b"clean\n", Stored)]);
    let eocd = eocd_at(&post_cd_zip);
    post_cd_zip.splice(eocd..eocd, format!("PK\x06\x06{line}").into_bytes());

    // P1-4a: ELF unreferenced interior gap between header and section must be AllText-scanned.
    let gapped_elf = build_elf64(format!("\n{line}").as_bytes(), &[0u8; 8]);

    // P1-4b: Minimal forged DEX header without valid Adler-32/map_list must be AllText-scanned.
    let forged_dex = build_dex_header(line.as_bytes());

    // P1-4c: Wasm custom section (id 0) carrying a secret must be AllText-scanned.
    let custom_sec = format!("\x04note{line}");
    let mut wasm = b"\0asm\x01\x00\x00\x00\x01\x01\x00\x00".to_vec();
    wasm.push(custom_sec.len() as u8);
    wasm.extend_from_slice(custom_sec.as_bytes());

    for (name, payload) in [
        ("name.apk", name_zip),
        ("extra.apk", extra_zip),
        ("slack.apk", slack_zip),
        ("polyglot.so", polyglot),
        ("fake-z64.apk", post_cd_zip),
        ("gapped.so", gapped_elf),
        ("forged.dex", forged_dex),
        ("mod.wasm", wasm),
    ] {
        refused_as(name, &payload, secret, Credential, &[]);
    }
}

fn build_gzip(data: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

fn build_ustar(name: &str, data: &[u8]) -> Vec<u8> {
    let mut header = [0u8; 512];
    assert!(name.len() <= 100);
    put(&mut header, 0, name.as_bytes());
    put(&mut header, 100, b"0000644\0");
    put(&mut header, 108, b"0000000\0");
    put(&mut header, 116, b"0000000\0");
    let size_oct = format!("{:011o}\0", data.len());
    put(&mut header, 124, size_oct.as_bytes());
    put(&mut header, 136, b"00000000000\0");
    put(&mut header, 148, b"        ");
    header[156] = b'0';
    put(&mut header, 257, b"ustar\0");
    put(&mut header, 263, b"00");
    let chksum: u32 = header.iter().map(|&b| u32::from(b)).sum();
    put(&mut header, 148, format!("{chksum:06o}\0 ").as_bytes());
    let mut out = header.to_vec();
    out.extend_from_slice(data);
    out.resize(out.len().next_multiple_of(512) + 1024, 0);
    out
}

#[test]
fn blocks_pen_identity_sign_seed_and_noise_priv_content_without_code_false_positives() {
    let seed = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let noise = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
    let (seed_start, seed_end) = seed.split_at(20);
    let identity_json = format!(r#"{{"signSeed":"{seed}","noisePriv":"{noise}"}}"#);
    // Case-insensitive and JSON-escaped line-wrapped base64 (`\n` inside JSON string) must also be caught.
    let wrapped = format!(r#"{{"SIGNSEED":"{seed_start}\n{seed_end}"}}"#);
    // Individual noisePriv YAML/env assignment must be caught.
    let yaml = format!("noisePriv: {noise}\n");
    for (name, payload) in [
        ("renamed.txt", identity_json),
        ("dump.txt", wrapped),
        ("config.yaml", yaml),
    ] {
        let err = refused_as(name, payload.as_bytes(), seed_start, PrivateKey, &[]);
        assert!(!err.message.contains(noise), "{name}: {}", err.message);
    }

    // Benign Rust/TS code and patches referencing signSeed/noisePriv or variable assignments must pass.
    let benign_code = br#"
const NAMES: &[&str] = &["signSeed", "noisePriv"];
out.sign_seed = g("signSeed")?;
let cfg = {
    signSeed: encodeBase64UrlNoPad(seed),
    noisePriv: deriveNoisePrivateKey(raw),
};
let signSeed = existingSignSeedFromDisk;
"#;
    check_outbound_upload_bytes(Some("identity.patch"), benign_code)
        .expect("benign code/patch mentioning signSeed/noisePriv must pass");
}

#[test]
fn blocks_non_zip_compressed_secret_uploads_and_allows_clean_gzip_and_targz() {
    let secret = "sk-proj-99887766554433221100aabbccddeeff";
    let secret_payload = format!("OPENAI_API_KEY={secret}\n");

    // 1. GZIP payload with secret (compressible body so raw compressed bytes do not contain the
    //    literal secret, proving real decompression occurs even with misleading .txt filename).
    let compressible_secret = format!("{}{secret_payload}", "repetitive-log-prefix-".repeat(200));
    let gz_secret = build_gzip(compressible_secret.as_bytes());
    assert!(
        !gz_secret
            .windows(secret.len())
            .any(|w| w == secret.as_bytes()),
        "test fixture must actually compress the secret"
    );
    refused("report.txt", &gz_secret, secret);
    refusal(
        "on-disk gzip",
        check_on_disk("report.txt", &gz_secret),
        secret,
    );

    // 2. Multi-member GZIP splitting a secret across two concatenated members.
    let mut split_gz = build_gzip(b"OPENAI_API_KEY=sk-proj-99887766");
    split_gz.extend_from_slice(&build_gzip(b"554433221100aabbccddeeff\n"));
    refused("split.gz", &split_gz, secret);

    // 3. .tar.gz payload with secret inside an archive entry.
    let targz_secret = build_gzip(&build_ustar("logs/app.env", secret_payload.as_bytes()));
    refused("bundle.bin", &targz_secret, secret);

    // 4. Uninspectable compressed formats (zstd, 7z, bzip2, xz) fail closed by magic bytes
    //    even with benign .txt filename AND by extension.
    for (format, magic) in [
        (
            "zstd",
            b"\x28\xB5\x2F\xFD\x00\x58\x00\x00compressed-secret-bytes".as_slice(),
        ),
        (
            "7z",
            b"\x37\x7A\xBC\xAF\x27\x1C\x00\x04compressed-secret-bytes",
        ),
        ("bzip2", b"BZh9\x31\x41\x59\x26\x53\x59rest"),
        ("xz", b"\xFD7zXZ\x00rest"),
    ] {
        let err = check_outbound_upload_bytes(Some("notes.txt"), magic).expect_err(format);
        assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED, "{format}");
    }
    for ext_name in ["dump.zst", "dump.7z", "dump.bz2", "dump.tar.xz"] {
        assert!(
            check_outbound_upload_filename(ext_name).is_err(),
            "uninspectable compressed extension must be blocked: {ext_name}"
        );
    }

    // 5. Clean .gz and .tar.gz payloads must still pass.
    let clean_gz = build_gzip(b"hello clean log line\n");
    check_outbound_upload_bytes(Some("app.log.gz"), &clean_gz).expect("clean gzip log must pass");
    let clean_targz = build_gzip(&build_ustar("logs/app.log", b"all systems nominal\n"));
    check_outbound_upload_bytes(Some("diag.tar.gz"), &clean_targz)
        .expect("clean tar.gz bundle must pass");
}
