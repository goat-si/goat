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
        "/home/alice/.goat2/secret-files/thr_a/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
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
    let header_size: usize = 0x70;
    // Align map_list on 4 bytes right after payload, with 2 items (header + map_list).
    let padded_payload_len = (payload.len() + 3) & !3;
    let data_off = header_size;
    let map_off = data_off + padded_payload_len;
    let map_bytes = 4 + 2 * 12;
    let data_size = padded_payload_len + map_bytes;
    let file_size = header_size + data_size;
    let mut dex = vec![0u8; file_size];
    dex[0..8].copy_from_slice(b"dex\n035\0");
    dex[32..36].copy_from_slice(&(file_size as u32).to_le_bytes());
    dex[36..40].copy_from_slice(&(header_size as u32).to_le_bytes());
    dex[40..44].copy_from_slice(&0x1234_5678u32.to_le_bytes());
    dex[52..56].copy_from_slice(&(map_off as u32).to_le_bytes());
    dex[104..108].copy_from_slice(&(data_size as u32).to_le_bytes());
    dex[108..112].copy_from_slice(&(data_off as u32).to_le_bytes());
    dex[data_off..data_off + payload.len()].copy_from_slice(payload);
    // map_list: 2 entries — TYPE_HEADER_ITEM (0x0000) @ 0 and TYPE_MAP_LIST (0x1000) @ map_off.
    dex[map_off..map_off + 4].copy_from_slice(&2u32.to_le_bytes());
    dex[map_off + 4..map_off + 6].copy_from_slice(&0x0000u16.to_le_bytes());
    dex[map_off + 8..map_off + 12].copy_from_slice(&1u32.to_le_bytes());
    dex[map_off + 12..map_off + 16].copy_from_slice(&0u32.to_le_bytes());
    dex[map_off + 16..map_off + 18].copy_from_slice(&0x1000u16.to_le_bytes());
    dex[map_off + 20..map_off + 24].copy_from_slice(&1u32.to_le_bytes());
    dex[map_off + 24..map_off + 28].copy_from_slice(&(map_off as u32).to_le_bytes());
    // Mandatory DEX Adler-32 checksum over bytes[12..file_size].
    let checksum = crate::outbound_upload_binary::adler32(&dex[12..file_size]);
    dex[8..12].copy_from_slice(&checksum.to_le_bytes());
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

    // Build a spec-valid APK Signature Scheme v2 pair (pair_id = 0x7109871a).
    let sig_payload = b"Authorization:\0X509CertDigest\0token=\0sig";
    let pair_len = (4 + sig_payload.len()) as u64;
    let mut pair_bytes = Vec::new();
    pair_bytes.extend_from_slice(&pair_len.to_le_bytes());
    pair_bytes.extend_from_slice(&0x7109_871Au32.to_le_bytes());
    pair_bytes.extend_from_slice(sig_payload);
    let size_of_block = (pair_bytes.len() + 24) as u64;
    let mut sig_block = Vec::new();
    sig_block.extend_from_slice(&size_of_block.to_le_bytes());
    sig_block.extend_from_slice(&pair_bytes);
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

    // Fake APK Signing Block with unknown pair ID smuggling a text secret must be BLOCKED.
    let fake_secret = "fake_sigblock_secret_4242";
    let fake_payload = format!("API_SECRET={fake_secret}\n");
    let fake_pair_len = (4 + fake_payload.len()) as u64;
    let mut fake_pair = Vec::new();
    fake_pair.extend_from_slice(&fake_pair_len.to_le_bytes());
    fake_pair.extend_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
    fake_pair.extend_from_slice(fake_payload.as_bytes());
    let fake_size = (fake_pair.len() + 24) as u64;
    let mut fake_sig = Vec::new();
    fake_sig.extend_from_slice(&fake_size.to_le_bytes());
    fake_sig.extend_from_slice(&fake_pair);
    fake_sig.extend_from_slice(&fake_size.to_le_bytes());
    fake_sig.extend_from_slice(b"APK Sig Block 42");

    let mut spoofed_apk = Vec::new();
    spoofed_apk.extend_from_slice(&base_zip[..cd_off]);
    spoofed_apk.extend_from_slice(&fake_sig);
    spoofed_apk.extend_from_slice(&base_zip[cd_off..]);
    let spoofed_eocd = eocd_pos + fake_sig.len();
    let spoofed_cd_off = (cd_off + fake_sig.len()) as u32;
    spoofed_apk[spoofed_eocd + 16..spoofed_eocd + 20]
        .copy_from_slice(&spoofed_cd_off.to_le_bytes());
    let err = check_outbound_upload_bytes(Some("spoofed-sig.apk"), &spoofed_apk)
        .expect_err("fake APK Signing Block with unknown pair ID must be blocked");
    assert_eq!(
        err.kind,
        OutboundUploadFindingKind::CredentialPatternDetected
    );
    assert!(!err.message.contains(fake_secret));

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

#[test]
fn blocks_security_review_r1_archive_and_binary_bypass_vectors() {
    let secret = "review_r1_secret_value_881122";

    // P0-1: Directory entry with non-zero compressed payload fails closed.
    let mut dir_zip = build_zip(&[(
        "dir/",
        format!("API_SECRET={secret}\n").as_bytes(),
        zip::CompressionMethod::Stored,
    )]);
    // Force uncompressed_size=0 in both LFH (+22) and CD (+24) while leaving compressed_size > 0.
    let dir_cd = dir_zip.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    dir_zip[22..26].copy_from_slice(&0u32.to_le_bytes());
    dir_zip[dir_cd + 24..dir_cd + 28].copy_from_slice(&0u32.to_le_bytes());
    let err = check_outbound_upload_bytes(Some("dir-payload.apk"), &dir_zip)
        .expect_err("directory entry carrying payload bytes must fail closed");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);

    // P0-2a: Secret hidden inside a ZIP member name.
    let name_zip = build_zip(&[(
        &format!("API_SECRET={secret}.txt"),
        b"clean\n",
        zip::CompressionMethod::Stored,
    )]);
    let err = check_outbound_upload_bytes(Some("name.apk"), &name_zip)
        .expect_err("secret in ZIP member name must be blocked");
    assert_eq!(
        err.kind,
        OutboundUploadFindingKind::CredentialPatternDetected
    );
    assert!(!err.message.contains(secret));

    // P0-2b: Secret hidden inside a ZIP local extra field.
    let mut extra_zip = build_zip(&[("ok.txt", b"clean\n", zip::CompressionMethod::Stored)]);
    let extra_payload = format!("API_SECRET={secret}");
    let mut extra_field = Vec::new();
    extra_field.extend_from_slice(&0xBEEFu16.to_le_bytes());
    extra_field.extend_from_slice(&(extra_payload.len() as u16).to_le_bytes());
    extra_field.extend_from_slice(extra_payload.as_bytes());
    let lfh_name_len = u16::from_le_bytes(extra_zip[26..28].try_into().unwrap()) as usize;
    let lfh_extra_pos = 30 + lfh_name_len;
    let old_extra_len = u16::from_le_bytes(extra_zip[28..30].try_into().unwrap());
    extra_zip[28..30].copy_from_slice(&(old_extra_len + extra_field.len() as u16).to_le_bytes());
    let extra_eocd = extra_zip
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .unwrap();
    let old_extra_cd_off = u32::from_le_bytes(
        extra_zip[extra_eocd + 16..extra_eocd + 20]
            .try_into()
            .unwrap(),
    );
    extra_zip[extra_eocd + 16..extra_eocd + 20]
        .copy_from_slice(&(old_extra_cd_off + extra_field.len() as u32).to_le_bytes());
    extra_zip.splice(lfh_extra_pos..lfh_extra_pos, extra_field);
    let err = check_outbound_upload_bytes(Some("extra.apk"), &extra_zip)
        .expect_err("secret in ZIP extra field must be blocked");
    assert_eq!(
        err.kind,
        OutboundUploadFindingKind::CredentialPatternDetected
    );
    assert!(!err.message.contains(secret));

    // P0-3: Deflated member trailing slack bytes carrying a secret past DEFLATE EOB.
    let mut deflate_zip = build_zip(&[(
        "ok.txt",
        b"hello world hello world",
        zip::CompressionMethod::Deflated,
    )]);
    let slack = format!("API_SECRET={secret}");
    let cd_pos = deflate_zip
        .windows(4)
        .position(|w| w == b"PK\x01\x02")
        .unwrap();
    let eocd_pos = deflate_zip
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .unwrap();
    let old_comp = u32::from_le_bytes(deflate_zip[18..22].try_into().unwrap());
    let new_comp = old_comp + slack.len() as u32;
    deflate_zip[18..22].copy_from_slice(&new_comp.to_le_bytes());
    deflate_zip[cd_pos + 20..cd_pos + 24].copy_from_slice(&new_comp.to_le_bytes());
    let old_cd_off = u32::from_le_bytes(
        deflate_zip[eocd_pos + 16..eocd_pos + 20]
            .try_into()
            .unwrap(),
    );
    let new_cd_off = old_cd_off + slack.len() as u32;
    deflate_zip[eocd_pos + 16..eocd_pos + 20].copy_from_slice(&new_cd_off.to_le_bytes());
    let mut with_slack = Vec::new();
    with_slack.extend_from_slice(&deflate_zip[..cd_pos]);
    with_slack.extend_from_slice(slack.as_bytes());
    with_slack.extend_from_slice(&deflate_zip[cd_pos..]);
    let err = check_outbound_upload_bytes(Some("slack.apk"), &with_slack)
        .expect_err("secret in deflated trailing slack bytes must be blocked");
    assert_eq!(
        err.kind,
        OutboundUploadFindingKind::CredentialPatternDetected
    );
    assert!(!err.message.contains(secret));

    // P0-4: Binary + deflated ZIP polyglot (valid ELF followed by deflated ZIP with secret).
    let elf = build_valid_elf64(b"clean\0");
    let secret_zip = build_zip(&[(
        "assets/secret.txt",
        format!("API_SECRET={secret}\n").as_bytes(),
        zip::CompressionMethod::Deflated,
    )]);
    let mut polyglot = elf.clone();
    polyglot.extend_from_slice(&secret_zip);
    let err = check_outbound_upload_bytes(Some("polyglot.so"), &polyglot)
        .expect_err("ELF+deflated-ZIP polyglot with secret must be blocked");
    assert_eq!(
        err.kind,
        OutboundUploadFindingKind::CredentialPatternDetected
    );
    assert!(!err.message.contains(secret));

    // P0-4b: Corrupt/truncated ZIP starting with PK\x03\x04 fails closed.
    let mut corrupt_zip = secret_zip[..secret_zip.len() - 25].to_vec();
    corrupt_zip.extend_from_slice(&[0u8; 64]);
    let err = check_outbound_upload_bytes(Some("corrupt.apk"), &corrupt_zip)
        .expect_err("corrupt ZIP starting with PK\\x03\\x04 must fail closed");
    assert_eq!(err.pattern.as_deref(), Some("corrupt_archive"));

    // P1-1: Fake PK\x06\x06 post-CD magic smuggling a secret must NOT downgrade.
    let base = build_zip(&[("ok.txt", b"clean\n", zip::CompressionMethod::Stored)]);
    let base_eocd = base.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
    let fake_z64 = format!("PK\x06\x06API_SECRET={secret}\n");
    let mut post_cd_zip = Vec::new();
    post_cd_zip.extend_from_slice(&base[..base_eocd]);
    post_cd_zip.extend_from_slice(fake_z64.as_bytes());
    post_cd_zip.extend_from_slice(&base[base_eocd..]);
    let err = check_outbound_upload_bytes(Some("fake-z64.apk"), &post_cd_zip)
        .expect_err("fake PK\\x06\\x06 post-CD gap secret must be blocked");
    assert_eq!(
        err.kind,
        OutboundUploadFindingKind::CredentialPatternDetected
    );
    assert!(!err.message.contains(secret));

    // P1-4a: ELF unreferenced interior gap between header and section must be AllText-scanned.
    let ehdr_size: usize = 64;
    let gap_bytes = format!("\nAPI_SECRET={secret}\n").into_bytes();
    let payload_off = ehdr_size + gap_bytes.len();
    let shoff = payload_off + 8;
    let mut gapped_elf = vec![0u8; shoff + 64];
    gapped_elf[0..4].copy_from_slice(b"\x7fELF");
    gapped_elf[4] = 2;
    gapped_elf[5] = 1;
    gapped_elf[6] = 1;
    gapped_elf[16..18].copy_from_slice(&3u16.to_le_bytes());
    gapped_elf[18..20].copy_from_slice(&183u16.to_le_bytes());
    gapped_elf[20..24].copy_from_slice(&1u32.to_le_bytes());
    gapped_elf[40..48].copy_from_slice(&(shoff as u64).to_le_bytes());
    gapped_elf[52..54].copy_from_slice(&(ehdr_size as u16).to_le_bytes());
    gapped_elf[58..60].copy_from_slice(&64u16.to_le_bytes());
    gapped_elf[60..62].copy_from_slice(&1u16.to_le_bytes());
    gapped_elf[ehdr_size..payload_off].copy_from_slice(&gap_bytes);
    gapped_elf[shoff + 4..shoff + 8].copy_from_slice(&1u32.to_le_bytes());
    gapped_elf[shoff + 24..shoff + 32].copy_from_slice(&(payload_off as u64).to_le_bytes());
    gapped_elf[shoff + 32..shoff + 40].copy_from_slice(&8u64.to_le_bytes());
    let err = check_outbound_upload_bytes(Some("gapped.so"), &gapped_elf)
        .expect_err("secret in unreferenced ELF interior gap must be blocked");
    assert_eq!(
        err.kind,
        OutboundUploadFindingKind::CredentialPatternDetected
    );
    assert!(!err.message.contains(secret));

    // P1-4b: Minimal forged DEX header without valid Adler-32/map_list must be AllText-scanned.
    let fake_dex_body = format!("API_SECRET={secret}\n");
    let fake_dex_len = 0x70 + fake_dex_body.len();
    let mut forged_dex = vec![0u8; fake_dex_len];
    forged_dex[0..8].copy_from_slice(b"dex\n035\0");
    forged_dex[32..36].copy_from_slice(&(fake_dex_len as u32).to_le_bytes());
    forged_dex[36..40].copy_from_slice(&0x70u32.to_le_bytes());
    forged_dex[40..44].copy_from_slice(&0x1234_5678u32.to_le_bytes());
    forged_dex[0x70..].copy_from_slice(fake_dex_body.as_bytes());
    let err = check_outbound_upload_bytes(Some("forged.dex"), &forged_dex)
        .expect_err("forged DEX header without valid checksum/map_list must be blocked");
    assert_eq!(
        err.kind,
        OutboundUploadFindingKind::CredentialPatternDetected
    );
    assert!(!err.message.contains(secret));

    // P1-4c: Wasm custom section (id 0) carrying a secret must be AllText-scanned.
    let custom_sec = format!("\x04noteAPI_SECRET={secret}\n");
    let mut wasm = b"\0asm\x01\x00\x00\x00".to_vec();
    wasm.push(1);
    wasm.push(1);
    wasm.push(0);
    wasm.push(0);
    wasm.push(custom_sec.len() as u8);
    wasm.extend_from_slice(custom_sec.as_bytes());
    let err = check_outbound_upload_bytes(Some("mod.wasm"), &wasm)
        .expect_err("secret in Wasm custom section must be blocked");
    assert_eq!(
        err.kind,
        OutboundUploadFindingKind::CredentialPatternDetected
    );
    assert!(!err.message.contains(secret));
}

fn build_gzip(data: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

fn build_ustar(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, data) in entries {
        let mut header = [0u8; 512];
        let name_bytes = name.as_bytes();
        assert!(name_bytes.len() <= 100);
        header[..name_bytes.len()].copy_from_slice(name_bytes);
        header[100..108].copy_from_slice(b"0000644\0");
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        let size_oct = format!("{:011o}\0", data.len());
        header[124..136].copy_from_slice(size_oct.as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[148..156].copy_from_slice(b"        ");
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let chksum: u32 = header.iter().map(|&b| u32::from(b)).sum();
        let chksum_str = format!("{chksum:06o}\0 ");
        header[148..156].copy_from_slice(chksum_str.as_bytes());
        out.extend_from_slice(&header);
        out.extend_from_slice(data);
        let rem = data.len() % 512;
        if rem != 0 {
            out.extend_from_slice(&vec![0u8; 512 - rem]);
        }
    }
    out.extend_from_slice(&[0u8; 1024]);
    out
}

#[test]
fn blocks_pen_identity_mesh_provider_homes_and_goat_auth_stores() {
    for bad in [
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
        let err = check_outbound_upload_path(Path::new(bad))
            .expect_err(&format!("sensitive GOAT path must be blocked: {bad}"));
        assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
        assert_eq!(err.kind, OutboundUploadFindingKind::SensitivePath);
    }

    // Benign project paths (crate names like goat2-pen-store) and GOAT managed worktrees remain allowed.
    for ok in [
        "/work/goat/crates/goat2-pen-store/src/identity.rs",
        "/work/goat/crates/goat2-mesh/src/lib.rs",
        "/home/alice/.goat2/worktrees/goat/branch-1/pen/internal/state.go",
        "/home/alice/.goat2/worktrees/goat/branch-1/src/mesh/mod.rs",
        "/home/alice/.goat2/worktrees/goat/branch-1/docs/provider-homes/readme.md",
        "/home/alice/.goat2/worktrees/goat/branch-1/fixtures/pen/identity.json",
    ] {
        assert!(
            check_outbound_upload_path(Path::new(ok)).is_ok(),
            "benign path should pass: {ok}"
        );
    }

    // Custom on-disk GOAT data_dir (identified by store.lock + generation markers) blocks pen/ & mesh/
    // while keeping worktrees/ allowed.
    let custom_data = tempfile::tempdir().unwrap();
    std::fs::write(custom_data.path().join("store.lock"), b"").unwrap();
    std::fs::write(custom_data.path().join("generation"), b"1").unwrap();
    std::fs::create_dir_all(custom_data.path().join("pen")).unwrap();
    std::fs::create_dir_all(custom_data.path().join("mesh")).unwrap();
    std::fs::create_dir_all(custom_data.path().join("worktrees/proj/wt/fixtures/pen")).unwrap();
    let custom_pen = custom_data.path().join("pen/custom-state.json");
    let custom_mesh = custom_data.path().join("mesh/custom-peer.json");
    let custom_wt = custom_data
        .path()
        .join("worktrees/proj/wt/fixtures/pen/identity.json");
    std::fs::write(&custom_pen, b"{}").unwrap();
    std::fs::write(&custom_mesh, b"{}").unwrap();
    std::fs::write(&custom_wt, b"{}").unwrap();
    assert!(
        check_outbound_upload_path(&custom_pen).is_err(),
        "custom data_dir pen/ must be blocked"
    );
    assert!(
        check_outbound_upload_path(&custom_mesh).is_err(),
        "custom data_dir mesh/ must be blocked"
    );
    assert!(
        check_outbound_upload_path(&custom_wt).is_ok(),
        "custom data_dir worktrees/ must remain allowed"
    );
}

#[test]
fn blocks_pen_identity_sign_seed_and_noise_priv_content_without_code_false_positives() {
    let seed = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let noise = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
    let identity_json = format!(r#"{{"signSeed":"{seed}","noisePriv":"{noise}"}}"#);

    let err = check_outbound_upload_bytes(Some("renamed.txt"), identity_json.as_bytes())
        .expect_err("Pen identity JSON content must be blocked even when renamed");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
    assert_eq!(err.kind, OutboundUploadFindingKind::PrivateKeyMaterial);
    assert!(!err.message.contains(seed));
    assert!(!err.message.contains(noise));

    // Case-insensitive and JSON-escaped line-wrapped base64 (`\n` inside JSON string) must also be caught.
    let wrapped = format!(r#"{{"SIGNSEED":"{}\n{}"}}"#, &seed[..20], &seed[20..]);
    let err = check_outbound_upload_bytes(Some("dump.txt"), wrapped.as_bytes())
        .expect_err("line-wrapped signSeed must be blocked");
    assert_eq!(err.kind, OutboundUploadFindingKind::PrivateKeyMaterial);

    // Individual noisePriv YAML/env assignment must be caught.
    let yaml = format!("noisePriv: {noise}\n");
    let err = check_outbound_upload_bytes(Some("config.yaml"), yaml.as_bytes())
        .expect_err("YAML noisePriv must be blocked");
    assert_eq!(err.kind, OutboundUploadFindingKind::PrivateKeyMaterial);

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
    let err = check_outbound_upload_bytes(Some("report.txt"), &gz_secret)
        .expect_err("gzip-compressed secret must be blocked by magic bytes");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
    assert!(!err.message.contains(secret));

    // Also verify on-disk file path blocks gzip-compressed secret.
    let dir = tempfile::tempdir().unwrap();
    let gz_path = dir.path().join("report.txt");
    std::fs::write(&gz_path, &gz_secret).unwrap();
    let err = check_outbound_upload_file(&gz_path)
        .expect_err("on-disk gzip-compressed secret must be blocked");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
    assert!(!err.message.contains(secret));

    // 2. Multi-member GZIP splitting a secret across two concatenated members.
    let mut split_gz = build_gzip(b"OPENAI_API_KEY=sk-proj-99887766");
    split_gz.extend_from_slice(&build_gzip(b"554433221100aabbccddeeff\n"));
    let err = check_outbound_upload_bytes(Some("split.gz"), &split_gz)
        .expect_err("multi-member gzip splitting a secret must be blocked");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);

    // 3. .tar.gz payload with secret inside an archive entry.
    let tar_secret = build_ustar(&[("logs/app.env", secret_payload.as_bytes())]);
    let targz_secret = build_gzip(&tar_secret);
    let err = check_outbound_upload_bytes(Some("bundle.bin"), &targz_secret)
        .expect_err("tar.gz containing secret must be blocked by magic bytes");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
    assert!(!err.message.contains(secret));

    // 4. Uninspectable compressed formats (zstd, 7z, bzip2, xz) fail closed by magic bytes
    //    even with benign .txt filename AND by extension.
    let mut zst_magic = vec![0x28, 0xB5, 0x2F, 0xFD, 0x00, 0x58, 0x00, 0x00];
    zst_magic.extend_from_slice(b"compressed-secret-bytes");
    let err = check_outbound_upload_bytes(Some("notes.txt"), &zst_magic)
        .expect_err("zstd magic bytes must fail closed");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);

    let mut sevenz_magic = vec![0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C, 0x00, 0x04];
    sevenz_magic.extend_from_slice(b"compressed-secret-bytes");
    let err = check_outbound_upload_bytes(Some("notes.txt"), &sevenz_magic)
        .expect_err("7z magic bytes must fail closed");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);

    let bz2_magic = b"BZh9\x31\x41\x59\x26\x53\x59rest";
    let err = check_outbound_upload_bytes(Some("notes.txt"), bz2_magic)
        .expect_err("bzip2 magic bytes must fail closed");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);

    let xz_magic = b"\xFD7zXZ\x00rest";
    let err = check_outbound_upload_bytes(Some("notes.txt"), xz_magic)
        .expect_err("xz magic bytes must fail closed");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);

    for ext_name in ["dump.zst", "dump.7z", "dump.bz2", "dump.tar.xz"] {
        assert!(
            check_outbound_upload_filename(ext_name).is_err(),
            "uninspectable compressed extension must be blocked: {ext_name}"
        );
    }

    // 5. Clean .gz and .tar.gz payloads must still pass.
    let clean_gz = build_gzip(b"hello clean log line\n");
    check_outbound_upload_bytes(Some("app.log.gz"), &clean_gz).expect("clean gzip log must pass");
    let clean_tar = build_ustar(&[("logs/app.log", b"all systems nominal\n")]);
    let clean_targz = build_gzip(&clean_tar);
    check_outbound_upload_bytes(Some("diag.tar.gz"), &clean_targz)
        .expect("clean tar.gz bundle must pass");
}
