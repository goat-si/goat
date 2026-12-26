use std::io::Write as _;

use crate::outbound_upload_guard::{
    ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED, OutboundUploadFindingKind, check_outbound_upload_bytes,
    check_outbound_upload_file, check_outbound_upload_filename, check_outbound_upload_path,
};

fn gzip_bytes(data: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

fn gzip_with_header(
    data: &[u8],
    fname: Option<&str>,
    comment: Option<&str>,
    extra: Option<&[u8]>,
) -> Vec<u8> {
    let mut b = flate2::GzBuilder::new();
    if let Some(f) = fname {
        b = b.filename(f);
    }
    if let Some(c) = comment {
        b = b.comment(c);
    }
    if let Some(e) = extra {
        b = b.extra(e);
    }
    let mut enc = b.write(Vec::new(), flate2::Compression::default());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

fn finalize_tar_header(header: &mut [u8; 512]) {
    header[148..156].copy_from_slice(b"        ");
    let chksum: u32 = header.iter().map(|&b| u32::from(b)).sum();
    let chksum_str = format!("{chksum:06o}\0 ");
    header[148..156].copy_from_slice(chksum_str.as_bytes());
}

fn tar_entry_raw(
    name: &str,
    prefix: Option<&str>,
    linkname: Option<&str>,
    typeflag: u8,
    magic: Option<&[u8; 8]>,
    data: &[u8],
) -> Vec<u8> {
    let mut header = [0u8; 512];
    header[..name.len()].copy_from_slice(name.as_bytes());
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    let size_oct = format!("{:011o}\0", data.len());
    header[124..136].copy_from_slice(size_oct.as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[156] = typeflag;
    if let Some(link) = linkname {
        header[157..157 + link.len()].copy_from_slice(link.as_bytes());
    }
    if let Some(m) = magic {
        header[257..265].copy_from_slice(m);
    }
    if let Some(pref) = prefix {
        header[345..345 + pref.len()].copy_from_slice(pref.as_bytes());
    }
    finalize_tar_header(&mut header);
    let mut out = Vec::new();
    out.extend_from_slice(&header);
    out.extend_from_slice(data);
    let rem = data.len() % 512;
    if rem != 0 {
        out.extend_from_slice(&vec![0u8; 512 - rem]);
    }
    out
}

fn build_zip(entries: &[(&str, &[u8], zip::CompressionMethod)]) -> Vec<u8> {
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

fn build_elf64(payload: &[u8]) -> Vec<u8> {
    let ehdr_size: usize = 64;
    let shdr_size: usize = 64;
    let payload_off = ehdr_size;
    let shoff = payload_off + payload.len();
    let total = shoff + shdr_size;
    let mut elf = vec![0u8; total];
    elf[0..4].copy_from_slice(b"\x7fELF");
    elf[4] = 2;
    elf[5] = 1;
    elf[6] = 1;
    elf[16..18].copy_from_slice(&3u16.to_le_bytes());
    elf[18..20].copy_from_slice(&183u16.to_le_bytes());
    elf[20..24].copy_from_slice(&1u32.to_le_bytes());
    elf[40..48].copy_from_slice(&(shoff as u64).to_le_bytes());
    elf[52..54].copy_from_slice(&(ehdr_size as u16).to_le_bytes());
    elf[58..60].copy_from_slice(&(shdr_size as u16).to_le_bytes());
    elf[60..62].copy_from_slice(&1u16.to_le_bytes());
    elf[payload_off..payload_off + payload.len()].copy_from_slice(payload);
    elf[shoff + 4..shoff + 8].copy_from_slice(&1u32.to_le_bytes());
    elf[shoff + 24..shoff + 32].copy_from_slice(&(payload_off as u64).to_le_bytes());
    elf[shoff + 32..shoff + 40].copy_from_slice(&(payload.len() as u64).to_le_bytes());
    elf
}

#[test]
fn blocks_gzip_header_metadata_corrupt_streams_bombs_and_split_tar() {
    let secret = "sk-proj-11223344556677889900aabbccddeeff";

    // 1. GZIP FNAME matching sensitive path or uninspectable extension is blocked.
    let gz_fname_env = gzip_with_header(b"ok\n", Some(".goat2/pen/identity.json"), None, None);
    let err = check_outbound_upload_bytes(Some("log.gz"), &gz_fname_env)
        .expect_err("gzip FNAME pointing to pen/identity.json must be blocked");
    assert_eq!(err.pattern.as_deref(), Some("sensitive_path"));

    let gz_fname_zst = gzip_with_header(b"ok\n", Some("payload.zst"), None, None);
    let err = check_outbound_upload_bytes(Some("log.gz"), &gz_fname_zst)
        .expect_err("gzip FNAME with .zst extension must fail closed");
    assert_eq!(
        err.pattern.as_deref(),
        Some("unsupported_compressed_archive")
    );

    // 2. GZIP FCOMMENT & FEXTRA carrying a secret are blocked.
    let gz_comment = gzip_with_header(b"ok\n", None, Some(&format!("API_SECRET={secret}")), None);
    let err = check_outbound_upload_bytes(Some("log.gz"), &gz_comment)
        .expect_err("gzip FCOMMENT secret must be blocked");
    assert_eq!(
        err.kind,
        OutboundUploadFindingKind::CredentialPatternDetected
    );
    assert!(!err.message.contains(secret));

    let gz_extra = gzip_with_header(
        b"ok\n",
        None,
        None,
        Some(format!("API_SECRET={secret}").as_bytes()),
    );
    let err = check_outbound_upload_bytes(Some("log.gz"), &gz_extra)
        .expect_err("gzip FEXTRA secret must be blocked");
    assert_eq!(
        err.kind,
        OutboundUploadFindingKind::CredentialPatternDetected
    );

    // 3. Corrupt gzip (bad CRC32) fails closed as corrupt_archive.
    let mut bad_crc = gzip_bytes(b"hello clean world\n");
    let len = bad_crc.len();
    bad_crc[len - 8] ^= 0xFF;
    let err = check_outbound_upload_bytes(Some("bad.gz"), &bad_crc)
        .expect_err("corrupt gzip CRC32 must fail closed");
    assert_eq!(err.pattern.as_deref(), Some("corrupt_archive"));

    // 4. Multi-member gzip splitting a TAR archive across member boundaries catches secret entry.
    let mut tar = tar_entry_raw(
        "logs/leaked.txt",
        None,
        None,
        b'0',
        Some(b"ustar\x0000"),
        format!("OPENAI_API_KEY={secret}\n").as_bytes(),
    );
    tar.extend_from_slice(&[0u8; 1024]);
    let mut split_targz = gzip_bytes(&tar[..100]);
    split_targz.extend_from_slice(&gzip_bytes(&tar[100..]));
    let err = check_outbound_upload_bytes(Some("split.tar.gz"), &split_targz)
        .expect_err("multi-member gzip splitting a tar archive must catch secret");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
    assert!(!err.message.contains(secret));

    // 5. Cumulative multi-member ratio bomb (2 members x 600 KiB zeros = 1.2 MiB > 100:1) fails closed.
    let zeros = vec![0u8; 600 * 1024];
    let mut bomb = gzip_bytes(&zeros);
    bomb.extend_from_slice(&gzip_bytes(&zeros));
    let err = check_outbound_upload_bytes(Some("bomb.gz"), &bomb)
        .expect_err("cumulative multi-member gzip ratio bomb must fail closed");
    assert_eq!(err.pattern.as_deref(), Some("archive_limit_exceeded"));

    // 6. GZIP trailing non-gzip polyglot (`clean.gz + zstd`) fails closed.
    let mut gz_plus_zst = gzip_bytes(b"totally clean\n");
    gz_plus_zst.extend_from_slice(&[0x28, 0xB5, 0x2F, 0xFD, 0x00, 0x00, 0x00, 0x00]);
    let err = check_outbound_upload_bytes(Some("poly.gz"), &gz_plus_zst)
        .expect_err("clean.gz followed by zstd frame must fail closed");
    assert_eq!(
        err.pattern.as_deref(),
        Some("unsupported_compressed_archive")
    );
}

#[test]
fn blocks_tar_ustar_prefix_pax_gnu_v7_eof_polyglot_and_sparse() {
    let secret = "sk-proj-55443322110099887766aabbccddeeff";

    // 1. POSIX `ustar\000` prefix + name combining to `.goat2/pen/identity.json` is blocked.
    let mut prefixed = tar_entry_raw(
        "identity.json",
        Some(".goat2/pen"),
        None,
        b'0',
        Some(b"ustar\x0000"),
        b"{}",
    );
    prefixed.extend_from_slice(&[0u8; 1024]);
    let err = check_outbound_upload_bytes(Some("backup.tar"), &prefixed)
        .expect_err("ustar prefix + name = .goat2/pen/identity.json must be blocked");
    assert_eq!(err.pattern.as_deref(), Some("sensitive_path"));

    // 2. GNU old-format `ustar  \0` with bytes 345..369 holding atime/ctime is NOT misread as prefix.
    let mut gnu_clean = tar_entry_raw(
        "notes.txt",
        Some("14200000000"),
        None,
        b'0',
        Some(b"ustar  \0"),
        b"clean gnu tar\n",
    );
    gnu_clean.extend_from_slice(&[0u8; 1024]);
    check_outbound_upload_bytes(Some("gnu.tar"), &gnu_clean)
        .expect("clean GNU tar with atime/ctime in bytes 345..369 must pass");

    // 3. v7 TAR with UTF-8 filename containing a compressed .zst payload is blocked.
    let mut v7_utf8 = tar_entry_raw(
        "보고서.bin",
        None,
        None,
        b'0',
        None,
        &[0x28, 0xB5, 0x2F, 0xFD, 0x00, 0x58, 0x00, 0x00],
    );
    v7_utf8.extend_from_slice(&[0u8; 1024]);
    let err = check_outbound_upload_bytes(Some("v7.bin"), &v7_utf8)
        .expect_err("v7 TAR with UTF-8 filename holding zstd payload must fail closed");
    assert_eq!(
        err.pattern.as_deref(),
        Some("unsupported_compressed_archive")
    );

    // 4. PAX `x` path override pointing to client-tokens.json is blocked.
    let pax_rec = "27 path=client-tokens.json\n";
    let mut pax_tar = tar_entry_raw(
        "PaxHeaders",
        None,
        None,
        b'x',
        Some(b"ustar\x0000"),
        pax_rec.as_bytes(),
    );
    pax_tar.extend_from_slice(&tar_entry_raw(
        "safe.txt",
        None,
        None,
        b'0',
        Some(b"ustar\x0000"),
        b"{}",
    ));
    pax_tar.extend_from_slice(&[0u8; 1024]);
    let err = check_outbound_upload_bytes(Some("pax.tar"), &pax_tar)
        .expect_err("PAX path override to client-tokens.json must be blocked");
    assert_eq!(err.pattern.as_deref(), Some("sensitive_path"));

    // 5. GNU sparse (`S`) typeflag fails closed.
    let mut sparse_tar = tar_entry_raw("sparse.bin", None, None, b'S', Some(b"ustar  \0"), b"");
    sparse_tar.extend_from_slice(&[0u8; 1024]);
    let err = check_outbound_upload_bytes(Some("sparse.tar"), &sparse_tar)
        .expect_err("GNU sparse TAR entry must fail closed");
    assert_eq!(err.pattern.as_deref(), Some("unscannable_archive_member"));

    // 6. Multi-zero-block TAR EOF padding (10 blocks) followed by gzip(secret) polyglot is blocked.
    let mut eof_poly = tar_entry_raw("ok.txt", None, None, b'0', Some(b"ustar\x0000"), b"clean\n");
    eof_poly.extend_from_slice(&[0u8; 512 * 10]);
    eof_poly.extend_from_slice(&gzip_bytes(format!("OPENAI_API_KEY={secret}\n").as_bytes()));
    let err = check_outbound_upload_bytes(Some("padded.tar"), &eof_poly)
        .expect_err("TAR multi-zero-block EOF followed by gzip(secret) must be blocked");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
    assert!(!err.message.contains(secret));

    // 7. Symlink entry targeting `.ssh/id_rsa` is blocked.
    let mut sym_tar = tar_entry_raw(
        "link.txt",
        None,
        Some("/home/alice/.ssh/id_rsa"),
        b'2',
        Some(b"ustar\x0000"),
        b"",
    );
    sym_tar.extend_from_slice(&[0u8; 1024]);
    let err = check_outbound_upload_bytes(Some("sym.tar"), &sym_tar)
        .expect_err("TAR symlink to .ssh/id_rsa must be blocked");
    assert_eq!(err.pattern.as_deref(), Some("sensitive_path"));
}

#[test]
fn blocks_polyglots_skippable_zstd_nested_archives_and_keeps_png_clean() {
    let secret = "sk-proj-7766554433221100ffeeddccbbaa9988";

    // 1. ELF + gzip(secret) polyglot is blocked.
    let mut elf_gz = build_elf64(b"clean\0");
    elf_gz.extend_from_slice(&gzip_bytes(format!("OPENAI_API_KEY={secret}\n").as_bytes()));
    let err = check_outbound_upload_bytes(Some("libpoly.so"), &elf_gz)
        .expect_err("ELF + gzip(secret) polyglot must be blocked");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
    assert!(!err.message.contains(secret));

    // 2. clean.zip + 7z(secret) trailing polyglot is blocked.
    let mut zip_7z = build_zip(&[("ok.txt", b"clean\n", zip::CompressionMethod::Stored)]);
    zip_7z.extend_from_slice(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C, 0x00, 0x04]);
    let err = check_outbound_upload_bytes(Some("poly.zip"), &zip_7z)
        .expect_err("clean.zip + 7z trailing polyglot must be blocked");
    assert_eq!(
        err.pattern.as_deref(),
        Some("unsupported_compressed_archive")
    );

    // 3. gzip(secret) + clean.zip prefix polyglot is blocked.
    let mut gz_zip = gzip_bytes(format!("OPENAI_API_KEY={secret}\n").as_bytes());
    gz_zip.extend_from_slice(&build_zip(&[(
        "ok.txt",
        b"clean\n",
        zip::CompressionMethod::Stored,
    )]));
    let err = check_outbound_upload_bytes(Some("prefix.zip"), &gz_zip)
        .expect_err("gzip(secret) + clean.zip prefix polyglot must be blocked");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);

    // 4. Nested zstd inside ZIP member (even renamed to .bin) fails closed.
    let zip_with_zst = build_zip(&[(
        "data/blob.bin",
        &[0x28, 0xB5, 0x2F, 0xFD, 0x00, 0x58, 0x00, 0x00],
        zip::CompressionMethod::Stored,
    )]);
    let err = check_outbound_upload_bytes(Some("outer.zip"), &zip_with_zst)
        .expect_err("zstd nested inside ZIP member must fail closed");
    assert_eq!(
        err.pattern.as_deref(),
        Some("unsupported_compressed_archive")
    );

    // 5. Zstd skippable frame, LZ4 legacy, and LZIP magic bytes all fail closed.
    for (label, magic) in [
        (
            "zstd-skippable",
            &[0x50u8, 0x2A, 0x4D, 0x18, 0x00, 0x00][..],
        ),
        ("lz4-legacy", &[0x02u8, 0x21, 0x4C, 0x18, 0x00, 0x00][..]),
        ("lzip", b"LZIP\x01\x0c"[..].as_ref()),
    ] {
        let err = check_outbound_upload_bytes(Some("data.bin"), magic)
            .expect_err(&format!("{label} magic must fail closed"));
        assert_eq!(
            err.pattern.as_deref(),
            Some("unsupported_compressed_archive")
        );
    }

    // 6. Uninspectable extension blocked across check_outbound_upload_path AND on-disk file check.
    let dir = tempfile::tempdir().unwrap();
    let zst_path = dir.path().join("archive.tar.zst");
    std::fs::write(&zst_path, b"not even magic").unwrap();
    assert_eq!(
        check_outbound_upload_path(&zst_path)
            .unwrap_err()
            .pattern
            .as_deref(),
        Some("unsupported_compressed_archive")
    );
    assert_eq!(
        check_outbound_upload_file(&zst_path)
            .unwrap_err()
            .pattern
            .as_deref(),
        Some("unsupported_compressed_archive")
    );
    assert_eq!(
        check_outbound_upload_filename("logs.lzma")
            .unwrap_err()
            .pattern
            .as_deref(),
        Some("unsupported_compressed_archive")
    );

    // 7. Stacked compiled binaries exceeding MAX_ARCHIVE_DEPTH fail closed cleanly (no stack overflow).
    let single_elf = build_elf64(b"a\0");
    let mut stacked = Vec::new();
    for _ in 0..8 {
        stacked.extend_from_slice(&single_elf);
    }
    let err = check_outbound_upload_bytes(Some("stacked.so"), &stacked)
        .expect_err("deeply stacked compiled binaries must fail closed on depth limit");
    assert_eq!(err.pattern.as_deref(), Some("archive_depth_exceeded"));

    // 8. Clean PNG image bytes are not misclassified as compressed archives.
    let clean_png: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90wS\xde\x00\x00\x00\x00IEND\xaeB`\x82";
    check_outbound_upload_bytes(Some("screenshot.png"), clean_png)
        .expect("clean PNG bytes must not trigger archive false positives");
}

#[test]
fn blocks_archive_custom_data_dir_mcp_events_and_apk_sigblock_compressed_smuggle() {
    let secret = "sk-proj-44332211009988776655aabbccddeeff";

    // 1. Archive member `cache/mcp-lazy/mcp-events.jsonl` (unanchored) is blocked in ZIP and TAR.
    let zip_events = build_zip(&[(
        "cache/mcp-lazy/mcp-events.jsonl",
        b"{\"event\":\"ok\"}\n",
        zip::CompressionMethod::Stored,
    )]);
    assert_eq!(
        check_outbound_upload_bytes(Some("spool.zip"), &zip_events)
            .expect_err("mcp-events.jsonl in ZIP must be blocked")
            .pattern
            .as_deref(),
        Some("sensitive_path")
    );
    let mut tar_events = tar_entry_raw(
        "cache/mcp-lazy/mcp-events.jsonl",
        None,
        None,
        b'0',
        Some(b"ustar\x0000"),
        b"{\"event\":\"ok\"}\n",
    );
    tar_events.extend_from_slice(&[0u8; 1024]);
    assert_eq!(
        check_outbound_upload_bytes(Some("spool.tar"), &tar_events)
            .expect_err("mcp-events.jsonl in TAR must be blocked")
            .pattern
            .as_deref(),
        Some("sensitive_path")
    );

    // 2. Partial ZIP/TAR with ANY file inside `pen/` or `mesh/` (even `.txt` or unlisted opaque
    //    blobs, with NO store.lock/generation/host.json markers) fails closed.
    for member in [
        "custom-data/pen/unlisted_blob",
        "custom-data/pen/notes.txt",
        "custom-data/mesh/notes.txt",
    ] {
        let zip_partial = build_zip(&[(member, b"opaque-bytes", zip::CompressionMethod::Stored)]);
        assert_eq!(
            check_outbound_upload_bytes(Some("partial.zip"), &zip_partial)
                .expect_err(&format!("partial ZIP with {member} must fail closed"))
                .pattern
                .as_deref(),
            Some("sensitive_path")
        );
        let mut tar_partial = tar_entry_raw(
            member,
            None,
            None,
            b'0',
            Some(b"ustar\x0000"),
            b"opaque-bytes",
        );
        tar_partial.extend_from_slice(&[0u8; 1024]);
        assert_eq!(
            check_outbound_upload_bytes(Some("partial.tar"), &tar_partial)
                .expect_err(&format!("partial TAR with {member} must fail closed"))
                .pattern
                .as_deref(),
            Some("sensitive_path")
        );
    }

    // Benign managed-worktree archive paths still pass.
    let zip_wt_repo = build_zip(&[
        (
            "worktrees/goat/branch-1/pen/internal/state/state.go",
            b"package state\n",
            zip::CompressionMethod::Stored,
        ),
        (
            "worktrees/goat/branch-1/models/mesh/cube.obj",
            b"v 0 0 0\n",
            zip::CompressionMethod::Stored,
        ),
    ]);
    check_outbound_upload_bytes(Some("repo.zip"), &zip_wt_repo)
        .expect("managed-worktree archive with pen/*.go and mesh/*.obj must pass");

    // 2b. Deeply nested ZIP member path does not OOM `detect_archive_goat_data_roots`.
    let deep_name = format!("{}notes.txt", "a/".repeat(5000));
    let zip_deep = build_zip(&[(&deep_name, b"ok\n", zip::CompressionMethod::Stored)]);
    check_outbound_upload_bytes(Some("deep.zip"), &zip_deep)
        .expect("deep benign ZIP path must pass without OOM");

    // 2c. Many-marker archive (2,000 distinct `dir_i/host.json` prefixes) runs in linear time.
    let mut many_entries: Vec<(String, Vec<u8>)> = Vec::with_capacity(2000);
    for i in 0..1000 {
        many_entries.push((format!("dir_{i}/host.json"), b"{}".to_vec()));
        many_entries.push((format!("dir_{i}/readme.txt"), b"ok\n".to_vec()));
    }
    let many_refs: Vec<(&str, &[u8], zip::CompressionMethod)> = many_entries
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice(), zip::CompressionMethod::Stored))
        .collect();
    let zip_many = build_zip(&many_refs);
    check_outbound_upload_bytes(Some("many-markers.zip"), &zip_many)
        .expect("many-marker benign archive must complete cleanly in linear time");

    // 3. Spoofed APK Signing Block v2 (`pair_id = 0x7109_871A`) smuggling gzip(secret) or zstd is blocked.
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

    let wrap_in_apk_sig = |val: &[u8]| -> Vec<u8> {
        let pair_len = (4 + val.len()) as u64;
        let mut pair_bytes = Vec::new();
        pair_bytes.extend_from_slice(&pair_len.to_le_bytes());
        pair_bytes.extend_from_slice(&0x7109_871Au32.to_le_bytes());
        pair_bytes.extend_from_slice(val);
        let size_of_block = (pair_bytes.len() + 24) as u64;
        let mut sig_block = Vec::new();
        sig_block.extend_from_slice(&size_of_block.to_le_bytes());
        sig_block.extend_from_slice(&pair_bytes);
        sig_block.extend_from_slice(&size_of_block.to_le_bytes());
        sig_block.extend_from_slice(b"APK Sig Block 42");
        let mut apk = Vec::new();
        apk.extend_from_slice(&base_zip[..cd_off]);
        apk.extend_from_slice(&sig_block);
        apk.extend_from_slice(&base_zip[cd_off..]);
        let new_eocd = eocd_pos + sig_block.len();
        let new_cd_off = (cd_off + sig_block.len()) as u32;
        apk[new_eocd + 16..new_eocd + 20].copy_from_slice(&new_cd_off.to_le_bytes());
        apk
    };

    let gz_secret = gzip_bytes(format!("OPENAI_API_KEY={secret}\n").as_bytes());
    let apk_gz_smuggle = wrap_in_apk_sig(&gz_secret);
    let err = check_outbound_upload_bytes(Some("signed-gz.apk"), &apk_gz_smuggle)
        .expect_err("gzip(secret) smuggled in APK Signing Block v2 pair must be blocked");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
    assert!(!err.message.contains(secret));

    let apk_zst_smuggle = wrap_in_apk_sig(&[0x28, 0xB5, 0x2F, 0xFD, 0x00, 0x58, 0x00, 0x00]);
    let err = check_outbound_upload_bytes(Some("signed-zst.apk"), &apk_zst_smuggle)
        .expect_err("zstd smuggled in APK Signing Block v2 pair must fail closed");
    assert_eq!(
        err.pattern.as_deref(),
        Some("unsupported_compressed_archive")
    );

    // 4. Prefixed gzip(secret) inside a known-ID APK Signing Block v2 pair (non-zero offset),
    //    both alone and followed immediately by a truncated second gzip member (`\x1F\x8B`),
    //    must still decompress and block the secret.
    let mut prefixed_gz = b"\x04\x00\x00\x00SIG1".to_vec();
    prefixed_gz.extend_from_slice(&gz_secret);
    let apk_prefixed_gz = wrap_in_apk_sig(&prefixed_gz);
    let err = check_outbound_upload_bytes(Some("signed-prefixed-gz.apk"), &apk_prefixed_gz)
        .expect_err("non-zero-offset gzip(secret) inside APK Signing Block pair must be blocked");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
    assert!(!err.message.contains(secret));

    let mut prefixed_gz_plus_trunc = prefixed_gz;
    prefixed_gz_plus_trunc.extend_from_slice(&[0x1F, 0x8B, 0x08, 0x00]);
    let apk_prefixed_gz_trunc = wrap_in_apk_sig(&prefixed_gz_plus_trunc);
    let err = check_outbound_upload_bytes(
        Some("signed-prefixed-gz-trunc.apk"),
        &apk_prefixed_gz_trunc,
    )
    .expect_err(
        "non-zero-offset valid gzip(secret) + truncated second gzip member must still block secret",
    );
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
    assert!(!err.message.contains(secret));

    // 5. Prefixed gzip(secret) with intentionally corrupted first-member CRC32 inside an APK
    //    Signing Block pair must still inspect decompressed plaintext and block the secret.
    let mut bad_crc_gz = gz_secret.clone();
    let gz_len = bad_crc_gz.len();
    bad_crc_gz[gz_len - 8] ^= 0xFF;
    let mut prefixed_bad_crc = b"\x04\x00\x00\x00SIG1".to_vec();
    prefixed_bad_crc.extend_from_slice(&bad_crc_gz);
    let apk_prefixed_bad_crc = wrap_in_apk_sig(&prefixed_bad_crc);
    let err = check_outbound_upload_bytes(
        Some("signed-prefixed-gz-bad-crc.apk"),
        &apk_prefixed_bad_crc,
    )
    .expect_err("non-zero-offset gzip(secret) with bad CRC32 trailer must still block secret");
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
    assert_eq!(
        err.kind,
        OutboundUploadFindingKind::CredentialPatternDetected
    );
    assert!(!err.message.contains(secret));
}
