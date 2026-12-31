use std::io::Write as _;

use flate2::GzBuilder;

use crate::outbound_upload_guard::{
    ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED, OutboundUploadFindingKind, check_outbound_upload_bytes,
    check_outbound_upload_file, check_outbound_upload_filename, check_outbound_upload_path,
};

const SENSITIVE: &str = "sensitive_path";
const UNSUPPORTED: &str = "unsupported_compressed_archive";
const ZSTD: &[u8] = &[0x28, 0xB5, 0x2F, 0xFD, 0x00, 0x58, 0x00, 0x00];
const USTAR: &[u8; 8] = b"ustar\x0000";
const GNU: &[u8; 8] = b"ustar  \0";

/// `bytes` uploaded as `name` are refused under the rule `pattern`.
#[track_caller]
fn refused_as(case: &str, name: &str, bytes: &[u8], pattern: &str) {
    let err = check_outbound_upload_bytes(Some(name), bytes).expect_err(case);
    assert_eq!(err.pattern.as_deref(), Some(pattern), "{case} in {name}");
}

/// `bytes` uploaded as `name` are refused for the credential `secret`, which is never echoed.
#[track_caller]
fn refused_secret(case: &str, name: &str, bytes: &[u8], secret: &str) {
    let err = check_outbound_upload_bytes(Some(name), bytes).expect_err(case);
    let kind = OutboundUploadFindingKind::CredentialPatternDetected;
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED, "{case}");
    assert_eq!(err.kind, kind, "{case} in {name}");
    assert!(!err.message.contains(secret), "{case}: {}", err.message);
}

fn gzip_with(header: GzBuilder, data: &[u8]) -> Vec<u8> {
    let mut enc = header.write(Vec::new(), flate2::Compression::default());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

fn gzip_bytes(data: &[u8]) -> Vec<u8> {
    gzip_with(GzBuilder::new(), data)
}

/// `data` gzipped with a wrong CRC32 in the trailer.
fn gzip_bad_crc(data: &[u8]) -> Vec<u8> {
    let mut gz = gzip_bytes(data);
    let crc_pos = gz.len() - 8;
    gz[crc_pos] ^= 0xFF;
    gz
}

struct TarEntry<'a> {
    name: &'a str,
    prefix: &'a str,
    linkname: &'a str,
    typeflag: u8,
    magic: &'a [u8; 8],
    data: &'a [u8],
}

/// A regular POSIX ustar file.
fn tar_file<'a>(name: &'a str, data: &'a [u8]) -> TarEntry<'a> {
    TarEntry {
        name,
        prefix: "",
        linkname: "",
        typeflag: b'0',
        magic: USTAR,
        data,
    }
}

/// A TAR archive of `entries`, ended by two zero blocks.
fn build_tar(entries: &[TarEntry]) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in entries {
        let mut header = [0u8; 512];
        let mut put = |at: usize, field: &[u8]| header[at..at + field.len()].copy_from_slice(field);
        put(0, entry.name.as_bytes());
        put(100, b"0000644\0");
        put(108, b"0000000\0");
        put(116, b"0000000\0");
        put(124, format!("{:011o}\0", entry.data.len()).as_bytes());
        put(136, b"00000000000\0");
        put(148, b"        ");
        put(156, &[entry.typeflag]);
        put(157, entry.linkname.as_bytes());
        put(257, entry.magic);
        put(345, entry.prefix.as_bytes());
        let chksum: u32 = header.iter().map(|&b| u32::from(b)).sum();
        header[148..156].copy_from_slice(format!("{chksum:06o}\0 ").as_bytes());
        out.extend_from_slice(&header);
        out.extend_from_slice(entry.data);
        out.resize(out.len().next_multiple_of(512), 0);
    }
    out.extend_from_slice(&[0u8; 1024]);
    out
}

fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, data) in entries {
        writer.start_file(*name, opts).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn build_elf64(payload: &[u8]) -> Vec<u8> {
    let ehdr_size: usize = 64;
    let shdr_size: usize = 64;
    let shoff = ehdr_size + payload.len();
    let mut elf = vec![0u8; shoff + shdr_size];
    let mut put = |at: usize, field: &[u8]| elf[at..at + field.len()].copy_from_slice(field);
    put(0, b"\x7fELF\x02\x01\x01");
    put(16, &3u16.to_le_bytes());
    put(18, &183u16.to_le_bytes());
    put(20, &1u32.to_le_bytes());
    put(40, &(shoff as u64).to_le_bytes());
    put(52, &(ehdr_size as u16).to_le_bytes());
    put(58, &(shdr_size as u16).to_le_bytes());
    put(60, &1u16.to_le_bytes());
    put(ehdr_size, payload);
    put(shoff + 4, &1u32.to_le_bytes());
    put(shoff + 24, &(ehdr_size as u64).to_le_bytes());
    put(shoff + 32, &(payload.len() as u64).to_le_bytes());
    elf
}

/// An APK whose APK Signing Block holds `value` in one v2 pair (`pair_id = 0x7109_871A`).
fn build_signed_apk(value: &[u8]) -> Vec<u8> {
    let mut apk = build_zip(&[("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\n")]);
    let pair_len = (4 + value.len()) as u64;
    let size_of_block = 8 + pair_len + 24;
    let mut block = Vec::new();
    block.extend_from_slice(&size_of_block.to_le_bytes());
    block.extend_from_slice(&pair_len.to_le_bytes());
    block.extend_from_slice(&0x7109_871Au32.to_le_bytes());
    block.extend_from_slice(value);
    block.extend_from_slice(&size_of_block.to_le_bytes());
    block.extend_from_slice(b"APK Sig Block 42");
    // The block sits right before the Central Directory, whose offset in the EOCD (+16) moves along.
    let cd_off = apk.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    let new_cd_off = (cd_off + block.len()) as u32;
    apk.splice(cd_off..cd_off, block);
    let eocd_pos = apk.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
    apk[eocd_pos + 16..eocd_pos + 20].copy_from_slice(&new_cd_off.to_le_bytes());
    apk
}

#[test]
fn blocks_gzip_header_metadata_corrupt_streams_bombs_and_split_tar() {
    let secret = "sk-proj-11223344556677889900aabbccddeeff";

    // 1. GZIP FNAME matching sensitive path or uninspectable extension is blocked.
    let fname = |name: &str| gzip_with(GzBuilder::new().filename(name), b"ok\n");
    let fname_env = fname(".goat2/pen/identity.json");
    let fname_zst = fname("payload.zst");

    // 2. GZIP FCOMMENT & FEXTRA carrying a secret are blocked.
    let pair = format!("API_SECRET={secret}");
    let fcomment = gzip_with(GzBuilder::new().comment(pair.as_str()), b"ok\n");
    let fextra = gzip_with(GzBuilder::new().extra(pair.as_str()), b"ok\n");

    // 3. Corrupt gzip (bad CRC32) fails closed as corrupt_archive.
    let bad_crc = gzip_bad_crc(b"hello clean world\n");

    // 4. Multi-member gzip splitting a TAR archive across member boundaries catches secret entry.
    let leak = format!("OPENAI_API_KEY={secret}\n");
    let tar = build_tar(&[tar_file("logs/leaked.txt", leak.as_bytes())]);
    let split_targz = [gzip_bytes(&tar[..100]), gzip_bytes(&tar[100..])].concat();

    // 5. Cumulative multi-member ratio bomb (2 members x 600 KiB zeros = 1.2 MiB > 100:1) fails closed.
    let bomb = gzip_bytes(&vec![0u8; 600 * 1024]).repeat(2);

    // 6. GZIP trailing non-gzip polyglot (`clean.gz + zstd`) fails closed.
    let mut gz_plus_zst = gzip_bytes(b"totally clean\n");
    gz_plus_zst.extend_from_slice(&[0x28, 0xB5, 0x2F, 0xFD, 0x00, 0x00, 0x00, 0x00]);

    for (case, name, payload, pattern) in [
        ("pen identity FNAME", "log.gz", fname_env, SENSITIVE),
        (".zst FNAME", "log.gz", fname_zst, UNSUPPORTED),
        ("bad CRC32", "bad.gz", bad_crc, "corrupt_archive"),
        ("ratio bomb", "bomb.gz", bomb, "archive_limit_exceeded"),
        ("gzip + zstd", "poly.gz", gz_plus_zst, UNSUPPORTED),
    ] {
        refused_as(case, name, &payload, pattern);
    }
    for (case, name, payload) in [
        ("FCOMMENT secret", "log.gz", fcomment),
        ("FEXTRA secret", "log.gz", fextra),
        ("TAR split over members", "split.tar.gz", split_targz),
    ] {
        refused_secret(case, name, &payload, secret);
    }
}

#[test]
fn blocks_tar_ustar_prefix_pax_gnu_v7_eof_polyglot_and_sparse() {
    let secret = "sk-proj-55443322110099887766aabbccddeeff";

    // 1. POSIX `ustar\000` prefix + name combining to `.goat2/pen/identity.json` is blocked.
    let prefixed = build_tar(&[TarEntry {
        prefix: ".goat2/pen",
        ..tar_file("identity.json", b"{}")
    }]);

    // 2. GNU old-format `ustar  \0` with bytes 345..369 holding atime/ctime is NOT misread as prefix.
    let gnu_clean = build_tar(&[TarEntry {
        prefix: "14200000000",
        magic: GNU,
        ..tar_file("notes.txt", b"clean gnu tar\n")
    }]);
    check_outbound_upload_bytes(Some("gnu.tar"), &gnu_clean)
        .expect("clean GNU tar with atime/ctime in bytes 345..369 must pass");

    // 3. v7 TAR with UTF-8 filename containing a compressed .zst payload is blocked.
    let v7_utf8 = build_tar(&[TarEntry {
        magic: &[0; 8],
        ..tar_file("보고서.bin", ZSTD)
    }]);

    // 4. PAX `x` path override pointing to client-tokens.json is blocked.
    let pax_header = TarEntry {
        typeflag: b'x',
        ..tar_file("PaxHeaders", b"27 path=client-tokens.json\n")
    };
    let pax = build_tar(&[pax_header, tar_file("safe.txt", b"{}")]);

    // 5. GNU sparse (`S`) typeflag fails closed.
    let sparse = build_tar(&[TarEntry {
        typeflag: b'S',
        magic: GNU,
        ..tar_file("sparse.bin", b"")
    }]);

    // 6. Multi-zero-block TAR EOF padding (10 blocks) followed by gzip(secret) polyglot is blocked.
    let mut eof_poly = build_tar(&[tar_file("ok.txt", b"clean\n")]);
    eof_poly.extend_from_slice(&[0u8; 512 * 8]);
    eof_poly.extend_from_slice(&gzip_bytes(format!("OPENAI_API_KEY={secret}\n").as_bytes()));
    refused_secret("EOF padding + gzip", "padded.tar", &eof_poly, secret);

    // 7. Symlink entry targeting `.ssh/id_rsa` is blocked.
    let symlink = build_tar(&[TarEntry {
        linkname: "/home/alice/.ssh/id_rsa",
        typeflag: b'2',
        ..tar_file("link.txt", b"")
    }]);

    for (case, name, payload, pattern) in [
        ("ustar prefix + name", "backup.tar", prefixed, SENSITIVE),
        ("zstd in a v7 TAR", "v7.bin", v7_utf8, UNSUPPORTED),
        ("PAX path override", "pax.tar", pax, SENSITIVE),
        (
            "GNU sparse",
            "sparse.tar",
            sparse,
            "unscannable_archive_member",
        ),
        ("symlink target", "sym.tar", symlink, SENSITIVE),
    ] {
        refused_as(case, name, &payload, pattern);
    }
}

#[test]
fn blocks_polyglots_skippable_zstd_nested_archives_and_keeps_png_clean() {
    let secret = "sk-proj-7766554433221100ffeeddccbbaa9988";
    let gz_secret = gzip_bytes(format!("OPENAI_API_KEY={secret}\n").as_bytes());
    let clean_zip = build_zip(&[("ok.txt", b"clean\n")]);

    // 1. ELF + gzip(secret) polyglot is blocked.
    let elf_gz = [build_elf64(b"clean\0"), gz_secret.clone()].concat();
    refused_secret("ELF + gzip", "libpoly.so", &elf_gz, secret);

    // 2. clean.zip + 7z(secret) trailing polyglot is blocked.
    let mut zip_7z = clean_zip.clone();
    zip_7z.extend_from_slice(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C, 0x00, 0x04]);
    refused_as("ZIP + 7z", "poly.zip", &zip_7z, UNSUPPORTED);

    // 3. gzip(secret) + clean.zip prefix polyglot is blocked.
    let gz_zip = [gz_secret, clean_zip].concat();
    refused_secret("gzip + ZIP", "prefix.zip", &gz_zip, secret);

    // 4. Nested zstd inside ZIP member (even renamed to .bin) fails closed.
    let zip_with_zst = build_zip(&[("data/blob.bin", ZSTD)]);
    refused_as("zstd in a ZIP", "outer.zip", &zip_with_zst, UNSUPPORTED);

    // 5. Zstd skippable frame, LZ4 legacy, and LZIP magic bytes all fail closed.
    for (label, magic) in [
        ("zstd-skippable", b"\x50\x2A\x4D\x18\x00\x00"),
        ("lz4-legacy", b"\x02\x21\x4C\x18\x00\x00"),
        ("lzip", b"LZIP\x01\x0c"),
    ] {
        refused_as(label, "data.bin", magic, UNSUPPORTED);
    }

    // 6. Uninspectable extension blocked across check_outbound_upload_path AND on-disk file check.
    let dir = tempfile::tempdir().unwrap();
    let zst_path = dir.path().join("archive.tar.zst");
    std::fs::write(&zst_path, b"not even magic").unwrap();
    for (case, result) in [
        ("path", check_outbound_upload_path(&zst_path)),
        ("file", check_outbound_upload_file(&zst_path)),
        ("filename", check_outbound_upload_filename("logs.lzma")),
    ] {
        let pattern = result.expect_err(case).pattern;
        assert_eq!(pattern.as_deref(), Some(UNSUPPORTED), "{case}");
    }

    // 7. Stacked compiled binaries exceeding MAX_ARCHIVE_DEPTH fail closed cleanly (no stack overflow).
    let stacked = build_elf64(b"a\0").repeat(8);
    let pattern = "archive_depth_exceeded";
    refused_as("stacked ELF files", "stacked.so", &stacked, pattern);

    // 8. Clean PNG image bytes are not misclassified as compressed archives.
    let clean_png: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90wS\xde\x00\x00\x00\x00IEND\xaeB`\x82";
    check_outbound_upload_bytes(Some("screenshot.png"), clean_png)
        .expect("clean PNG bytes must not trigger archive false positives");
}

#[test]
fn blocks_archive_custom_data_dir_mcp_events_and_apk_sigblock_compressed_smuggle() {
    let secret = "sk-proj-44332211009988776655aabbccddeeff";

    let event = b"{\"event\":\"ok\"}\n".as_slice();
    let opaque = b"opaque-bytes".as_slice();
    for (name, member, data) in [
        // 1. Archive member `cache/mcp-lazy/mcp-events.jsonl` (unanchored) is blocked in ZIP and TAR.
        ("spool", "cache/mcp-lazy/mcp-events.jsonl", event),
        // 2. Partial ZIP/TAR with ANY file inside `pen/` or `mesh/` (even `.txt` or unlisted opaque
        //    blobs, with NO store.lock/generation/host.json markers) fails closed.
        ("partial", "custom-data/pen/unlisted_blob", opaque),
        ("partial", "custom-data/pen/notes.txt", opaque),
        ("partial", "custom-data/mesh/notes.txt", opaque),
    ] {
        let zip = build_zip(&[(member, data)]);
        refused_as(member, &format!("{name}.zip"), &zip, SENSITIVE);
        let tar = build_tar(&[tar_file(member, data)]);
        refused_as(member, &format!("{name}.tar"), &tar, SENSITIVE);
    }

    // Benign managed-worktree archive paths still pass.
    let zip_wt_repo = build_zip(&[
        (
            "worktrees/goat/branch-1/pen/internal/state/state.go",
            b"package state\n",
        ),
        ("worktrees/goat/branch-1/models/mesh/cube.obj", b"v 0 0 0\n"),
    ]);
    check_outbound_upload_bytes(Some("repo.zip"), &zip_wt_repo)
        .expect("managed-worktree archive with pen/*.go and mesh/*.obj must pass");

    // 2b. Deeply nested ZIP member path does not OOM `detect_archive_goat_data_roots`.
    let deep_name = format!("{}notes.txt", "a/".repeat(5000));
    let zip_deep = build_zip(&[(&deep_name, b"ok\n")]);
    check_outbound_upload_bytes(Some("deep.zip"), &zip_deep)
        .expect("deep benign ZIP path must pass without OOM");

    // 2c. Many-marker archive (2,000 distinct `dir_i/host.json` prefixes) runs in linear time.
    let mut many_entries: Vec<(String, &[u8])> = Vec::with_capacity(2000);
    for i in 0..1000 {
        many_entries.push((format!("dir_{i}/host.json"), b"{}"));
        many_entries.push((format!("dir_{i}/readme.txt"), b"ok\n"));
    }
    let many_refs: Vec<(&str, &[u8])> = many_entries.iter().map(|(n, b)| (&**n, *b)).collect();
    check_outbound_upload_bytes(Some("many-markers.zip"), &build_zip(&many_refs))
        .expect("many-marker benign archive must complete cleanly in linear time");

    // 3. Spoofed APK Signing Block v2 (`pair_id = 0x7109_871A`) smuggling gzip(secret) or zstd is blocked.
    let zst_apk = build_signed_apk(ZSTD);
    refused_as("zstd pair", "signed-zst.apk", &zst_apk, UNSUPPORTED);
    let leak = format!("OPENAI_API_KEY={secret}\n");
    let gz_secret = gzip_bytes(leak.as_bytes());

    // 4. Prefixed gzip(secret) inside a known-ID APK Signing Block v2 pair (non-zero offset),
    //    both alone and followed immediately by a truncated second gzip member (`\x1F\x8B`),
    //    must still decompress and block the secret.
    let prefix = b"\x04\x00\x00\x00SIG1".as_slice();
    let prefixed = [prefix, &gz_secret].concat();
    let truncated = [&prefixed, b"\x1F\x8B\x08\x00".as_slice()].concat();

    // 5. Prefixed gzip(secret) with intentionally corrupted first-member CRC32 inside an APK
    //    Signing Block pair must still inspect decompressed plaintext and block the secret.
    let bad_crc = [prefix, &gzip_bad_crc(leak.as_bytes())].concat();

    for (name, pair_value) in [
        ("signed-gz.apk", gz_secret),
        ("signed-prefixed-gz.apk", prefixed),
        ("signed-prefixed-gz-trunc.apk", truncated),
        ("signed-prefixed-gz-bad-crc.apk", bad_crc),
    ] {
        refused_secret(name, name, &build_signed_apk(&pair_value), secret);
    }
}
