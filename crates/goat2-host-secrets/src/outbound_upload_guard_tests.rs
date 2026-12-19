use super::*;

#[test]
fn blocks_sensitive_paths_and_allows_env_templates_unless_content_has_secrets() {
    for bad in [
        "/home/alice/.ssh/id_rsa",
        "/home/alice/.aws/credentials",
        "/work/app/.env",
        "/work/app/.env.production",
        "/work/cert.pem",
        "/home/alice/.goat2/secrets/mcp-oauth.sealed",
        "/home/alice/.goat2/host.json",
        r"C:\Users\alice\.AWS\Credentials",
        r"C:\work\.env.local",
    ] {
        let err =
            check_outbound_upload_path(Path::new(bad)).expect_err("sensitive path must be blocked");
        assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
        assert_eq!(err.kind, OutboundUploadFindingKind::SensitivePath);
    }

    // Safe templates pass path check.
    for ok in [
        "/work/.env.example",
        "/work/.env.sample",
        "/work/.env.template",
        "/work/report.txt",
    ] {
        assert!(
            check_outbound_upload_path(Path::new(ok)).is_ok(),
            "{ok} should pass path check"
        );
    }

    // Template containing a real secret is still blocked by content scan.
    let secret_env = b"OPENAI_API_KEY=sk-proj-1234567890abcdefghij1234567890\n";
    let err = check_outbound_upload_bytes(Some(".env.example"), secret_env)
        .expect_err("secret inside template must be blocked");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
}

#[test]
fn blocks_binary_prefixed_private_key_late_offset_secret_and_live_secret() {
    // 0xFF binary prefix before PEM key must not bypass scanning.
    let mut binary_pem = vec![0xff, 0xfe, 0x00, 0x01];
    binary_pem.extend_from_slice(b"-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n");
    let err = check_outbound_upload_bytes(Some("blob.bin"), &binary_pem)
        .expect_err("binary-prefixed PEM must be blocked");
    assert_eq!(err.kind, OutboundUploadFindingKind::PrivateKeyMaterial);
    assert!(!err.message.contains("OPENSSH"));

    // Secret appended past the first 256 KiB chunk must still be caught.
    let mut large = vec![b'a'; 300 * 1024];
    large.extend_from_slice(
        b"\nAuthorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload1234567890.sig1234567890\n",
    );
    let err = check_outbound_upload_bytes(Some("log.txt"), &large)
        .expect_err("late-offset bearer token must be blocked");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);

    // Registered live secret is blocked even if it has no standard token prefix.
    let canary = "goat2-upload-canary-live-secret-99887766";
    let _guard = goat2_secret_redaction::register_live_secret(canary);
    let err = check_outbound_upload_bytes(Some("notes.txt"), format!("hello {canary}").as_bytes())
        .expect_err("registered live secret must be blocked");
    assert_eq!(err.kind, OutboundUploadFindingKind::LiveSecretDetected);
    assert!(!err.message.contains(canary));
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
    assert!(
        check_outbound_upload_bytes(Some("metrics.json"), benign).is_ok(),
        "benign stats JSON with git SHA and numeric tokenCount must pass"
    );
}

fn build_valid_dex(payload: &[u8]) -> Vec<u8> {
    let header_size: u32 = 0x70;
    let file_size = header_size as usize + payload.len();
    let mut dex = vec![0u8; file_size];
    dex[0..8].copy_from_slice(b"dex\n035\0");
    dex[32..36].copy_from_slice(&(file_size as u32).to_le_bytes());
    dex[36..40].copy_from_slice(&header_size.to_le_bytes());
    dex[40..44].copy_from_slice(&0x1234_5678u32.to_le_bytes());
    dex[header_size as usize..].copy_from_slice(payload);
    dex
}

fn build_valid_elf64(payload: &[u8]) -> Vec<u8> {
    let ehdr_size: usize = 64;
    let shdr_size: usize = 64;
    let payload_off = ehdr_size;
    let shoff = payload_off + payload.len();
    let total = shoff + shdr_size;
    let mut elf = vec![0u8; total];
    elf[0..4].copy_from_slice(b"\x7fELF");
    elf[4] = 2; // ELFCLASS64
    elf[5] = 1; // ELFDATA2LSB
    elf[6] = 1; // EV_CURRENT
    elf[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN (.so)
    elf[18..20].copy_from_slice(&183u16.to_le_bytes()); // EM_AARCH64
    elf[20..24].copy_from_slice(&1u32.to_le_bytes()); // EV_CURRENT
    elf[40..48].copy_from_slice(&(shoff as u64).to_le_bytes()); // e_shoff
    elf[52..54].copy_from_slice(&(ehdr_size as u16).to_le_bytes()); // e_ehsize
    elf[58..60].copy_from_slice(&(shdr_size as u16).to_le_bytes()); // e_shentsize
    elf[60..62].copy_from_slice(&1u16.to_le_bytes()); // e_shnum
    elf[payload_off..payload_off + payload.len()].copy_from_slice(payload);
    // Section 0 (PROGBITS covering payload)
    elf[shoff + 4..shoff + 8].copy_from_slice(&1u32.to_le_bytes()); // SHT_PROGBITS
    elf[shoff + 24..shoff + 32].copy_from_slice(&(payload_off as u64).to_le_bytes());
    elf[shoff + 32..shoff + 40].copy_from_slice(&(payload.len() as u64).to_le_bytes());
    elf
}

fn build_zip(entries: &[(&str, &[u8], zip::CompressionMethod)]) -> Vec<u8> {
    use std::io::Write as _;
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        for (name, data, method) in entries {
            let opts = zip::write::SimpleFileOptions::default().compression_method(*method);
            writer.start_file(*name, opts).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }
    cursor.into_inner()
}

#[test]
fn fixture_apk_with_public_constants_and_binary_string_tables_passes() {
    let dex_payload = concat!(
        "NIST_P256_P=ffffffff00000001000000000000000000000000ffffffffffffffffffffffff\0",
        "NIST_P256_B=5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604b\0",
        "Authorization:\0Bearer \0token=\0nextString\0password=\0inputField\0",
        "Basic Constraints\0",
        "4532015112830366\0"
    )
    .as_bytes();
    let so_payload = concat!(
        "GNU\0build-id:f5ffafa725111d90cf33121ff4f067734c7c0f59\0",
        "--password\0usage\0secret=\0field\0"
    )
    .as_bytes();
    let dex = build_valid_dex(dex_payload);
    let so = build_valid_elf64(so_payload);
    let manifest = b"Manifest-Version: 1.0\nCreated-By: Android Gradle\n";
    let apk = build_zip(&[
        ("classes15.dex", &dex, zip::CompressionMethod::Stored),
        (
            "lib/arm64-v8a/libnative.so",
            &so,
            zip::CompressionMethod::Stored,
        ),
        (
            "META-INF/MANIFEST.MF",
            manifest,
            zip::CompressionMethod::Deflated,
        ),
    ]);

    check_outbound_upload_bytes(Some("app-previewDebug.apk"), &apk).expect(
        "clean APK with NIST P-256 constants, build IDs, and binary string tables must pass",
    );

    let dir = tempfile::tempdir().unwrap();
    let apk_path = dir.path().join("app-previewDebug.apk");
    std::fs::write(&apk_path, &apk).unwrap();
    check_outbound_upload_file(&apk_path)
        .expect("on-disk clean APK with compiled binaries must pass");
}

#[test]
fn blocks_text_secret_with_pattern_and_location_without_echoing_value() {
    let secret = "sk-proj-99887766554433221100aabbccddeeff";
    let payload = format!("line one\nline two\nOPENAI_API_KEY={secret}\n");
    let err = check_outbound_upload_bytes(Some("notes.txt"), payload.as_bytes())
        .expect_err("text secret must be blocked");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
    assert_eq!(
        err.kind,
        OutboundUploadFindingKind::CredentialPatternDetected
    );
    assert!(
        err.message.contains("line 3"),
        "refusal should report line number: {}",
        err.message
    );
    assert!(
        err.message.contains("openai-style-key") || err.message.contains("secret-assignment"),
        "refusal should name matched pattern: {}",
        err.message
    );
    assert!(
        !err.message.contains(secret),
        "refusal must never echo secret value: {}",
        err.message
    );
}

#[test]
fn blocks_renamed_text_secret_disguised_as_binary_or_apk() {
    let secret_val = "plain_env_secret_value_991122";
    let text = format!("header\nAPI_SECRET={secret_val}\n");
    let dir = tempfile::tempdir().unwrap();
    for fake_name in ["fake-release.apk", "libfake.so", "classes.dex"] {
        let err = check_outbound_upload_bytes(Some(fake_name), text.as_bytes())
            .expect_err("renamed text secret must be blocked by content");
        assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
        assert!(
            err.message.contains("secret-assignment") && err.message.contains("line 2"),
            "refusal for {fake_name} should name pattern and line: {}",
            err.message
        );
        assert!(!err.message.contains(secret_val));

        let path = dir.path().join(fake_name);
        std::fs::write(&path, text.as_bytes()).unwrap();
        let file_err = check_outbound_upload_file(&path)
            .expect_err("on-disk renamed text secret must be blocked");
        assert_eq!(file_err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
        assert!(!file_err.message.contains(secret_val));
    }
}

#[test]
fn blocks_real_key_embedded_in_archive_member_and_reports_member_and_offset() {
    // 1. Real PEM private key embedded in a valid DEX member inside an APK.
    let dex_with_pem = build_valid_dex(
        b"prefix\0-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----\0",
    );
    let apk_pem = build_zip(&[(
        "classes.dex",
        &dex_with_pem,
        zip::CompressionMethod::Deflated,
    )]);
    let err = check_outbound_upload_bytes(Some("app.apk"), &apk_pem)
        .expect_err("PEM key inside APK DEX member must be blocked");
    assert_eq!(err.kind, OutboundUploadFindingKind::PrivateKeyMaterial);
    assert!(
        err.message.contains("classes.dex"),
        "refusal must name archive member: {}",
        err.message
    );
    assert!(
        err.message.contains("offset"),
        "refusal must name byte offset: {}",
        err.message
    );
    assert!(!err.message.contains("MIIEowIBAAKCAQEA"));

    // 2. Real GitHub token embedded in a valid ELF member inside an APK.
    let gh_token = "ghp_1234567890abcdefghijklmnopQRSTUV";
    let so_with_token = build_valid_elf64(format!("const\0{gh_token}\0").as_bytes());
    let apk_token = build_zip(&[(
        "lib/arm64-v8a/libapp.so",
        &so_with_token,
        zip::CompressionMethod::Stored,
    )]);
    let err = check_outbound_upload_bytes(Some("app.apk"), &apk_token)
        .expect_err("GitHub token inside APK ELF member must be blocked");
    assert_eq!(
        err.kind,
        OutboundUploadFindingKind::CredentialPatternDetected
    );
    assert!(
        err.message.contains("lib/arm64-v8a/libapp.so")
            && err.message.contains("github-token")
            && err.message.contains("offset"),
        "refusal must name member, pattern, and offset: {}",
        err.message
    );
    assert!(!err.message.contains(gh_token));

    // 3. Text secret embedded in a non-binary archive member.
    let secret_val = "archive_member_plain_secret_5544";
    let apk_text = build_zip(&[(
        "assets/config.txt",
        format!("ok=1\nAPI_SECRET={secret_val}\n").as_bytes(),
        zip::CompressionMethod::Deflated,
    )]);
    let err = check_outbound_upload_bytes(Some("app.apk"), &apk_text)
        .expect_err("text secret in APK asset member must be blocked");
    assert_eq!(
        err.kind,
        OutboundUploadFindingKind::CredentialPatternDetected
    );
    assert!(
        err.message.contains("assets/config.txt")
            && err.message.contains("secret-assignment")
            && err.message.contains("line 2"),
        "refusal must name member, pattern, and line: {}",
        err.message
    );
    assert!(!err.message.contains(secret_val));
}

#[test]
fn blocks_magic_prefix_smuggle_and_trailing_polyglot_secrets() {
    let secret_val = "smuggled_secret_value_7788";
    let mut fake_elf = b"\x7fELF\x02\x01\x01\x00".to_vec();
    fake_elf.extend_from_slice(format!("\nAPI_SECRET={secret_val}\n").as_bytes());
    let err = check_outbound_upload_bytes(Some("libsmuggle.so"), &fake_elf)
        .expect_err("magic-prefixed text secret must be blocked");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
    assert!(!err.message.contains(secret_val));

    let mut trailing_elf = build_valid_elf64(b"clean\0");
    trailing_elf.extend_from_slice(format!("\nAPI_SECRET={secret_val}\n").as_bytes());
    let err = check_outbound_upload_bytes(Some("libtail.so"), &trailing_elf)
        .expect_err("secret appended after ELF sections must be blocked");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
    assert!(!err.message.contains(secret_val));

    let mut trailing_apk = build_zip(&[(
        "META-INF/MANIFEST.MF",
        b"Manifest-Version: 1.0\n",
        zip::CompressionMethod::Stored,
    )]);
    trailing_apk.extend_from_slice(format!("\nAPI_SECRET={secret_val}\n").as_bytes());
    let err = check_outbound_upload_bytes(Some("polyglot.apk"), &trailing_apk)
        .expect_err("secret appended after ZIP EOCD must be blocked");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
    assert!(!err.message.contains(secret_val));
}

#[test]
fn blocks_nested_archive_member_comment_sensitive_path_encrypted_member_and_live_secret_in_binary()
{
    // 1. Secret inside a nested JAR inside an APK reports nested member path.
    let secret_val = "nested_jar_secret_value_31415";
    let inner_jar = build_zip(&[(
        "config/app.properties",
        format!("host=example\nAPI_SECRET={secret_val}\n").as_bytes(),
        zip::CompressionMethod::Deflated,
    )]);
    let outer_apk = build_zip(&[("libs/inner.jar", &inner_jar, zip::CompressionMethod::Stored)]);
    let err = check_outbound_upload_bytes(Some("outer.apk"), &outer_apk)
        .expect_err("secret in nested archive member must be blocked");
    assert!(
        err.message.contains("libs/inner.jar!config/app.properties")
            && err.message.contains("secret-assignment")
            && err.message.contains("line 2"),
        "refusal should report nested archive path, pattern, and line: {}",
        err.message
    );
    assert!(!err.message.contains(secret_val));

    // 2. Sensitive filename inside an archive is blocked even without secret body.
    let apk_with_env = build_zip(&[(
        "assets/.env",
        b"APP_ENV=prod\n",
        zip::CompressionMethod::Stored,
    )]);
    let err = check_outbound_upload_bytes(Some("env.apk"), &apk_with_env)
        .expect_err("sensitive .env member inside APK must be blocked");
    assert_eq!(err.kind, OutboundUploadFindingKind::SensitivePath);
    assert!(err.message.contains("assets/.env"), "{}", err.message);

    // 3. Archive comment carrying a secret is blocked.
    let comment_secret = "zip_comment_secret_889900";
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        use std::io::Write as _;
        let mut writer = zip::ZipWriter::new(&mut cursor);
        writer
            .set_comment(format!("API_SECRET={comment_secret}"))
            .unwrap();
        writer
            .start_file(
                "README.txt",
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
        writer.write_all(b"ok\n").unwrap();
        writer.finish().unwrap();
    }
    let err = check_outbound_upload_bytes(Some("comment.apk"), &cursor.into_inner())
        .expect_err("secret in ZIP archive comment must be blocked");
    assert_eq!(
        err.kind,
        OutboundUploadFindingKind::CredentialPatternDetected
    );
    assert!(!err.message.contains(comment_secret));

    // 4. Encrypted ZIP member fails closed so password-zipping secrets cannot bypass scanning.
    let mut encrypted_zip =
        build_zip(&[("payload.txt", b"clean\n", zip::CompressionMethod::Stored)]);
    // Flip general purpose bit 0 (encrypted flag) in both local file header (+6) and CD header (+8).
    encrypted_zip[6] |= 0x01;
    let cd_pos = encrypted_zip
        .windows(4)
        .position(|w| w == b"PK\x01\x02")
        .unwrap();
    encrypted_zip[cd_pos + 8] |= 0x01;
    let err = check_outbound_upload_bytes(Some("locked.zip"), &encrypted_zip)
        .expect_err("encrypted ZIP member must fail closed");
    assert_eq!(err.pattern.as_deref(), Some("encrypted_archive_member"));
    assert!(err.message.contains("payload.txt"), "{}", err.message);

    // 5. Registered live secret embedded inside a valid DEX binary is still blocked.
    let canary = "goat2-binary-live-canary-55667788";
    let _guard = goat2_secret_redaction::register_live_secret(canary);
    let dex_with_live = build_valid_dex(format!("str\0{canary}\0").as_bytes());
    let err = check_outbound_upload_bytes(Some("classes.dex"), &dex_with_live)
        .expect_err("registered live secret inside compiled binary must be blocked");
    assert_eq!(err.kind, OutboundUploadFindingKind::LiveSecretDetected);
    assert!(!err.message.contains(canary));
}

#[test]
fn allows_android_apk_signing_block_v2_gap_while_blocking_smuggled_gap_secret() {
    let base_zip = build_zip(&[(
        "META-INF/MANIFEST.MF",
        b"Manifest-Version: 1.0\n",
        zip::CompressionMethod::Stored,
    )]);
    let eocd_pos = base_zip
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .unwrap();
    let cd_off =
        u32::from_le_bytes(base_zip[eocd_pos + 16..eocd_pos + 20].try_into().unwrap()) as usize;

    let mut sig_body = b"Authorization:\0X509CertDigest\0token=\0sig".to_vec();
    let size_of_block = (sig_body.len() + 24) as u64;
    let mut sig_block = Vec::new();
    sig_block.extend_from_slice(&size_of_block.to_le_bytes());
    sig_block.append(&mut sig_body);
    sig_block.extend_from_slice(&size_of_block.to_le_bytes());
    sig_block.extend_from_slice(b"APK Sig Block 42");

    let mut signed_apk = Vec::new();
    signed_apk.extend_from_slice(&base_zip[..cd_off]);
    signed_apk.extend_from_slice(&sig_block);
    signed_apk.extend_from_slice(&base_zip[cd_off..]);
    let new_eocd_pos = eocd_pos + sig_block.len();
    let new_cd_off = (cd_off + sig_block.len()) as u32;
    signed_apk[new_eocd_pos + 16..new_eocd_pos + 20].copy_from_slice(&new_cd_off.to_le_bytes());

    check_outbound_upload_bytes(Some("signed.apk"), &signed_apk)
        .expect("APK with valid v2 signing block must pass");

    let gap_secret = "hidden_gap_secret_123456";
    let gap = format!("API_SECRET={gap_secret}\n").into_bytes();
    let mut smuggled_apk = Vec::new();
    smuggled_apk.extend_from_slice(&base_zip[..cd_off]);
    smuggled_apk.extend_from_slice(&gap);
    smuggled_apk.extend_from_slice(&base_zip[cd_off..]);
    let smuggled_eocd = eocd_pos + gap.len();
    let smuggled_cd_off = (cd_off + gap.len()) as u32;
    smuggled_apk[smuggled_eocd + 16..smuggled_eocd + 20]
        .copy_from_slice(&smuggled_cd_off.to_le_bytes());

    let err = check_outbound_upload_bytes(Some("smuggled.apk"), &smuggled_apk)
        .expect_err("secret smuggled in unreferenced ZIP gap must be blocked");
    assert_eq!(
        err.kind,
        OutboundUploadFindingKind::CredentialPatternDetected
    );
    assert!(!err.message.contains(gap_secret));
}
