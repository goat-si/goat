use super::*;

/// Builds a minimal valid PNG with the requested IHDR width/height.
pub fn make_test_png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&PNG_MAGIC);
    // IHDR (13 bytes)
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[8, 6, 0, 0, 0]); // RGBA8
    out.extend_from_slice(&0u32.to_be_bytes()); // CRC placeholder (dimensions validator only checks structure)
    // IDAT (empty minimal chunk)
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(b"IDAT");
    out.extend_from_slice(&0u32.to_be_bytes());
    // IEND
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(b"IEND");
    out.extend_from_slice(&0xAE42_6082u32.to_be_bytes());
    out
}

/// Builds a valid `.icns` container with the given `(ostype, payload)` chunks.
pub fn make_test_icns(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let body_len: usize = chunks.iter().map(|(_, p)| 8 + p.len()).sum();
    let total = (8 + body_len) as u32;
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&total.to_be_bytes());
    for (ostype, payload) in chunks {
        out.extend_from_slice(*ostype);
        out.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
        out.extend_from_slice(payload);
    }
    out
}

/// Builds a valid `bplist00` top-level dictionary with ASCII string keys and values.
#[cfg(test)]
fn make_test_bplist(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut buf = Vec::from(&b"bplist00"[..]);
    let mut offsets: Vec<u8> = Vec::new();
    let n = entries.len();
    // Object 0: top dict
    offsets.push(buf.len() as u8);
    assert!(n < 15);
    buf.push(0xD0 | (n as u8));
    // Key refs: 1..=n
    for i in 0..n {
        buf.push((1 + i) as u8);
    }
    // Val refs: (n+1)..=(2*n)
    for i in 0..n {
        buf.push((1 + n + i) as u8);
    }
    // Key strings
    for (k, _) in entries {
        offsets.push(buf.len() as u8);
        assert!(k.len() < 15 || k.len() < 128);
        if k.len() < 15 {
            buf.push(0x50 | (k.len() as u8));
        } else {
            buf.push(0x5F);
            buf.push(0x10);
            buf.push(k.len() as u8);
        }
        buf.extend_from_slice(k.as_bytes());
    }
    // Val strings
    for (_, v) in entries {
        offsets.push(buf.len() as u8);
        if v.len() < 15 {
            buf.push(0x50 | (v.len() as u8));
        } else {
            buf.push(0x5F);
            buf.push(0x10);
            buf.push(v.len() as u8);
        }
        buf.extend_from_slice(v.as_bytes());
    }
    let offset_table_offset = buf.len() as u64;
    buf.extend_from_slice(&offsets);
    // 32-byte trailer
    let mut trailer = [0u8; 32];
    trailer[6] = 1; // offset_int_size
    trailer[7] = 1; // object_ref_size
    trailer[8..16].copy_from_slice(&(offsets.len() as u64).to_be_bytes());
    trailer[16..24].copy_from_slice(&0u64.to_be_bytes()); // top_object = 0
    trailer[24..32].copy_from_slice(&offset_table_offset.to_be_bytes());
    buf.extend_from_slice(&trailer);
    buf
}

#[cfg(test)]
fn create_fake_bundle(
    root: &Path,
    name: &str,
    info_plist: &[u8],
    icon_file: (&str, &[u8]),
) -> PathBuf {
    let app = root.join(format!("{name}.app"));
    let res = app.join("Contents").join("Resources");
    fs::create_dir_all(&res).unwrap();
    fs::write(app.join("Contents").join("Info.plist"), info_plist).unwrap();
    fs::write(res.join(icon_file.0), icon_file.1).unwrap();
    app
}

#[test]
fn extracts_64x64_png_chunk_preferred_over_other_sizes_from_icns() {
    let png16 = make_test_png(16, 16);
    let png64 = make_test_png(64, 64);
    let png256 = make_test_png(256, 256);
    let icns = make_test_icns(&[(b"icp4", &png16), (b"ic08", &png256), (b"ic11", &png64)]);
    let (extracted, w, h) = extract_png_from_icns(&icns).expect("png extracted");
    assert_eq!((w, h), (64, 64));
    assert_eq!(extracted, png64);
}

#[test]
fn parses_xml_and_binary_info_plist_icon_names() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIconFile</key><string>App&amp;Icon</string>
  <key>CFBundleIconName</key><string>AppIcon</string>
</dict></plist>"#;
    assert_eq!(
        parse_xml_plist_icon_names(xml),
        vec!["App&Icon".to_string(), "AppIcon".to_string()]
    );

    let bplist = make_test_bplist(&[
        ("CFBundleIdentifier", "com.example.Demo"),
        ("CFBundleIconFile", "CustomIcon.icns"),
        ("CFBundleIconName", "DemoAppIcon"),
    ]);
    assert_eq!(
        parse_bplist_icon_names(&bplist),
        vec!["CustomIcon.icns".to_string(), "DemoAppIcon".to_string()]
    );
}

#[test]
fn rejects_traversal_non_app_outside_roots_and_symlinks() {
    let tmp = tempfile::tempdir().unwrap();
    let allowed = tmp.path().join("Applications");
    let outside = tmp.path().join("Documents");
    fs::create_dir_all(&allowed).unwrap();
    fs::create_dir_all(&outside).unwrap();

    let png64 = make_test_png(64, 64);
    let icns = make_test_icns(&[(b"icp6", &png64)]);
    let xml = br#"<plist><dict><key>CFBundleIconFile</key><string>AppIcon</string></dict></plist>"#;
    let outside_app = create_fake_bundle(&outside, "Secret", xml, ("AppIcon.icns", &icns));

    let resolver = NativeAppIconResolver::with_config(
        tmp.path().join("cache"),
        vec![allowed.clone()],
        64,
        1024 * 1024,
    );

    // Traversal rejected
    assert_eq!(
        resolver.resolve_bundle_path("/Applications/../Documents/Secret.app", false),
        Err(AppIconError::InvalidPath)
    );
    // Non-.app rejected
    assert_eq!(
        resolver.resolve_bundle_path(&allowed.join("NotAnApp").to_string_lossy(), false),
        Err(AppIconError::InvalidPath)
    );
    // Outside allowed root rejected
    assert_eq!(
        resolver.resolve_bundle_path(&outside_app.to_string_lossy(), false),
        Err(AppIconError::InvalidPath)
    );
    // P1-1 regression: a NONEXISTENT path outside allowed roots (e.g. ~/Documents or /Volumes)
    // MUST return InvalidPath (lexical rejection BEFORE any fs::symlink_metadata syscall),
    // never NotFound, guaranteeing zero macOS TCC prompts.
    assert_eq!(
        resolver.resolve_bundle_path("/nonexistent/Documents/Secret.app", false),
        Err(AppIconError::InvalidPath)
    );
    assert_eq!(
        resolver.resolve_bundle_path(&outside.join("DoesNotExist.app").to_string_lossy(), false),
        Err(AppIconError::InvalidPath)
    );
    // Sibling prefix collision (/ApplicationsEvil) must also be rejected lexically.
    assert_eq!(
        resolver.resolve_bundle_path(
            &tmp.path()
                .join("ApplicationsEvil")
                .join("Fake.app")
                .to_string_lossy(),
            false
        ),
        Err(AppIconError::InvalidPath)
    );
    // A nonexistent path INSIDE an allowed root returns NotFound.
    assert_eq!(
        resolver.resolve_bundle_path(&allowed.join("MissingAllowed.app").to_string_lossy(), false),
        Err(AppIconError::NotFound)
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        // Symlinked .app bundle rejected
        let sym_app = allowed.join("Linked.app");
        symlink(&outside_app, &sym_app).unwrap();
        assert_eq!(
            resolver.resolve_bundle_path(&sym_app.to_string_lossy(), false),
            Err(AppIconError::InvalidPath)
        );

        // Bundle with symlinked icon file escaping Resources rejected
        let secret_png = outside.join("leak.png");
        fs::write(&secret_png, &png64).unwrap();
        let trap_app = allowed.join("Trap.app");
        let trap_res = trap_app.join("Contents").join("Resources");
        fs::create_dir_all(&trap_res).unwrap();
        fs::write(
            trap_app.join("Contents").join("Info.plist"),
            br#"<plist><dict><key>CFBundleIconFile</key><string>AppIcon.png</string></dict></plist>"#,
        )
        .unwrap();
        symlink(&secret_png, trap_res.join("AppIcon.png")).unwrap();
        assert_eq!(
            resolver.resolve_bundle_path(&trap_app.to_string_lossy(), false),
            Err(AppIconError::NotFound)
        );
    }
}

#[test]
fn caches_and_evicts_oldest_entries_when_over_cap() {
    let tmp = tempfile::tempdir().unwrap();
    let allowed = tmp.path().join("Applications");
    let cache_dir = tmp.path().join("cache");
    fs::create_dir_all(&allowed).unwrap();

    let png64 = make_test_png(64, 64);
    let icns = make_test_icns(&[(b"ic11", &png64)]);
    let bplist = make_test_bplist(&[("CFBundleIconFile", "AppIcon")]);

    let app1 = create_fake_bundle(&allowed, "One", &bplist, ("AppIcon.icns", &icns));
    let app2 = create_fake_bundle(&allowed, "Two", &bplist, ("AppIcon.icns", &icns));
    let app3 = create_fake_bundle(&allowed, "Three", &bplist, ("AppIcon.icns", &icns));

    // Cap at 2 entries to prove LRU eviction
    let resolver =
        NativeAppIconResolver::with_config(cache_dir.clone(), vec![allowed], 2, 1024 * 1024);

    let f1 = resolver
        .resolve_bundle_path(&app1.to_string_lossy(), false)
        .expect("app1 icon");
    assert!(valid_icon_cache_filename(&f1));
    assert_eq!(fs::read(cache_dir.join(&f1)).unwrap(), png64);

    std::thread::sleep(Duration::from_millis(5));
    let f2 = resolver
        .resolve_bundle_path(&app2.to_string_lossy(), false)
        .expect("app2 icon");
    assert_ne!(f1, f2);

    // Touch f1 via lookup_cached_bundle_path so f2 becomes the LRU victim
    std::thread::sleep(Duration::from_millis(5));
    assert_eq!(
        resolver.lookup_cached_bundle_path(&app1.to_string_lossy()),
        Some(f1.clone())
    );

    std::thread::sleep(Duration::from_millis(5));
    let f3 = resolver
        .resolve_bundle_path(&app3.to_string_lossy(), false)
        .expect("app3 icon");
    assert!(cache_dir.join(&f3).exists());
    assert!(
        cache_dir.join(&f1).exists(),
        "recently accessed f1 retained"
    );
    assert!(!cache_dir.join(&f2).exists(), "oldest f2 evicted");
}

#[test]
fn poisoned_icon_cache_allows_recording_an_access() {
    let dir = tempfile::tempdir().unwrap();
    let resolver = NativeAppIconResolver::new(dir.path());
    std::thread::scope(|scope| {
        let state = &resolver.state;
        assert!(
            scope
                .spawn(move || {
                    let _guard = state.lock().unwrap();
                    panic!("poison icon cache");
                })
                .join()
                .is_err()
        );
    });
    resolver.record_access("icon.png");
    assert!(
        resolver
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .last_access_ms
            .contains_key("icon.png")
    );
}
