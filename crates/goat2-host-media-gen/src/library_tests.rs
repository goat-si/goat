use super::*;
use goat2_contracts::MediaOperation;
fn png(alpha: bool) -> Vec<u8> {
    let pixel = if alpha {
        image::Rgba([1, 2, 3, 100])
    } else {
        image::Rgba([1, 2, 3, 255])
    };
    let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(8, 8, pixel));
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}
fn item(
    lib: &MediaLibrary,
    id: usize,
    origin: MediaLibraryOrigin,
    kind: MediaKind,
) -> MediaLibraryItem {
    let id = format!("ml_{id:032x}");
    let path = if origin == MediaLibraryOrigin::Studio {
        lib.write_blob(&id, "png", &png(false)).unwrap()
    } else {
        let path = lib
            .data_dir
            .join("threads/thr_1/blobs")
            .join(format!("{id}.png"));
        atomic_write(&path, &png(false)).unwrap();
        path
    };
    MediaLibraryItem {
        id,
        kind,
        operation: MediaOperation::GenerateImage,
        origin,
        provider: "test".into(),
        model: "test".into(),
        prompt: "test".into(),
        revised_prompt: None,
        aspect_ratio: None,
        width: Some(8),
        height: Some(8),
        duration_ms: None,
        has_audio: None,
        resolution: None,
        quality: None,
        output_format: None,
        transparent_background: None,
        mime_type: "image/png".into(),
        size_bytes: 1,
        sha256: "test".into(),
        created_at_ms: 100,
        saved: false,
        thread_id: Some("thr_1".into()),
        attachment_id: Some("att".into()),
        source_item_id: None,
        input_path: path.to_string_lossy().into_owned(),
        file_name: "goat-image.png".into(),
        url: None,
        thumb_url: None,
        urls_expire_at_ms: None,
    }
}
#[test]
fn listing_filters_paging_saving_and_delete_preserve_thread_blob() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = MediaLibrary::new(tmp.path()).unwrap();
    let a = item(&lib, 1, MediaLibraryOrigin::Studio, MediaKind::Image);
    let b = item(&lib, 2, MediaLibraryOrigin::Thread, MediaKind::Video);
    lib.record(a.clone(), None).unwrap();
    lib.record(b.clone(), None).unwrap();
    lib.set_saved(&a.id, true).unwrap().unwrap();
    let page = lib.list(None, None, None, 1).unwrap();
    assert_eq!(page.total, 2);
    assert_eq!(page.items[0].id, b.id);
    let second = lib
        .list(None, None, page.next_cursor.as_deref(), 1)
        .unwrap();
    assert_eq!(second.items[0].id, a.id);
    assert!(second.next_cursor.is_none());
    assert_eq!(
        lib.list(Some(MediaKind::Image), Some(true), None, 60)
            .unwrap()
            .total,
        1
    );
    assert!(lib.delete(&a.id).unwrap());
    assert!(!Path::new(&a.input_path).exists());
    assert!(lib.delete(&b.id).unwrap());
    assert!(Path::new(&b.input_path).exists());
    assert!(!lib.delete(&b.id).unwrap());
}
#[test]
fn listing_drops_records_for_missing_thread_blobs() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = MediaLibrary::new(tmp.path()).unwrap();
    let entry = item(&lib, 3, MediaLibraryOrigin::Thread, MediaKind::Image);
    lib.record(entry.clone(), None).unwrap();
    fs::remove_file(&entry.input_path).unwrap();
    assert_eq!(lib.list(None, None, None, 60).unwrap().total, 0);
    assert!(lib.get(&entry.id).unwrap().is_none());
}
#[cfg(unix)]
#[test]
fn library_refuses_symlinked_storage_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(data.join("media-gen")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, data.join("media-gen/library")).unwrap();
    assert!(MediaLibrary::new(&data).is_err());
    fs::remove_file(data.join("media-gen/library")).unwrap();
    let lib = MediaLibrary::new(&data).unwrap();
    std::os::unix::fs::symlink(&outside, lib.root.join("blobs")).unwrap();
    assert!(
        lib.write_blob(&format!("ml_{:032x}", 1), "png", b"x")
            .is_err()
    );
    assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
}
#[test]
fn thumbnails_cache_and_corrupt_index_recovery() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = MediaLibrary::new(tmp.path()).unwrap();
    let a = item(&lib, 1, MediaLibraryOrigin::Studio, MediaKind::Image);
    let (bytes, mime) = lib.thumbnail(&a).unwrap();
    assert_eq!(mime, "image/jpeg");
    assert!(!bytes.is_empty());
    fs::write(&a.input_path, png(true)).unwrap();
    assert_eq!(lib.thumbnail(&a).unwrap().1, "image/jpeg");
    let b = item(&lib, 2, MediaLibraryOrigin::Studio, MediaKind::Image);
    fs::write(&b.input_path, png(true)).unwrap();
    assert_eq!(lib.thumbnail(&b).unwrap().1, "image/png");
    fs::write(lib.root.join("index.json"), b"broken").unwrap();
    assert_eq!(lib.list(None, None, None, 60).unwrap().total, 0);
    assert!(
        fs::read_dir(&lib.root)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e
                .file_name()
                .to_string_lossy()
                .starts_with("index.json.corrupt-"))
    );
}
#[test]
fn cap_prunes_oldest_unsaved_and_keeps_saved() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = MediaLibrary::new(tmp.path()).unwrap();
    let mut saved = item(&lib, 1, MediaLibraryOrigin::Studio, MediaKind::Image);
    saved.saved = true;
    saved.created_at_ms = 0;
    let mut old = item(&lib, 2, MediaLibraryOrigin::Studio, MediaKind::Image);
    old.created_at_ms = 1;
    let mut items = vec![saved.clone(), old.clone()];
    for n in 3..=5000 {
        let mut i = old.clone();
        i.id = format!("ml_{n:032x}");
        i.input_path = lib.blob_path(&i.id, "png").to_string_lossy().into_owned();
        i.created_at_ms = n as u64;
        items.push(i);
    }
    lib.write_index(&Index { version: 1, items }).unwrap();
    let mut new = item(&lib, 5001, MediaLibraryOrigin::Studio, MediaKind::Image);
    new.created_at_ms = 5001;
    lib.record(new, None).unwrap();
    let index = lib.read_index().unwrap();
    assert_eq!(index.items.len(), 5000);
    assert!(index.items.iter().any(|i| i.id == saved.id));
    assert!(!index.items.iter().any(|i| i.id == old.id));
    assert!(!Path::new(&old.input_path).exists());
    assert!(Path::new(&saved.input_path).exists());
}
#[test]
fn saved_capacity_does_not_destroy_the_new_output() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = MediaLibrary::new(tmp.path()).unwrap();
    let mut saved = item(&lib, 1, MediaLibraryOrigin::Studio, MediaKind::Image);
    saved.saved = true;
    let items = (0..MAX_ITEMS)
        .map(|n| {
            let mut entry = saved.clone();
            entry.id = format!("ml_{n:032x}");
            entry
        })
        .collect();
    lib.write_index(&Index { version: 1, items }).unwrap();
    let entry = item(&lib, 5001, MediaLibraryOrigin::Studio, MediaKind::Image);
    assert!(lib.record(entry.clone(), None).is_err());
    assert!(Path::new(&entry.input_path).is_file());
    assert_eq!(lib.read_index().unwrap().items.len(), MAX_ITEMS);
}
#[test]
fn input_retention_keeps_latest_200() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = MediaLibrary::new(tmp.path()).unwrap();
    let dir = lib.data_dir.join("media-gen/inputs");
    fs::create_dir_all(&dir).unwrap();
    for n in 0..200 {
        fs::write(dir.join(format!("{n:03}.png")), png(false)).unwrap();
    }
    let newest = lib.save_input(&png(false)).unwrap();
    assert_eq!(fs::read_dir(dir).unwrap().count(), 200);
    assert!(Path::new(&newest.path).exists());
}
#[test]
fn input_upload_sniffs_and_is_confined() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = MediaLibrary::new(tmp.path()).unwrap();
    let upload = lib.save_input(&png(false)).unwrap();
    assert_eq!(upload.mime_type, "image/png");
    let roots = crate::inputs::InputRoots {
        workspace_root: None,
        thread_blobs_dir: None,
        data_dir: Some(tmp.path().to_path_buf()),
        fenced: None,
    };
    assert!(
        crate::inputs::read_image_input(&upload.path, &roots, MEDIA_GENERATED_IMAGE_MAX_BYTES)
            .is_ok()
    );
    assert!(lib.save_input(b"not an image").is_err());
    assert!(
        lib.save_input(&vec![0; MEDIA_GENERATED_IMAGE_MAX_BYTES + 1])
            .is_err()
    );
    let secret = tmp.path().join("secret");
    fs::write(&secret, png(false)).unwrap();
    assert!(
        crate::inputs::read_image_input(
            secret.to_str().unwrap(),
            &roots,
            MEDIA_GENERATED_IMAGE_MAX_BYTES
        )
        .is_err()
    );
}

#[test]
fn thread_callers_read_only_their_own_blobs_while_the_studio_reads_the_library() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = MediaLibrary::new(tmp.path()).unwrap();
    let data_dir = fs::canonicalize(tmp.path()).unwrap();
    let upload = lib.save_input(&png(false)).unwrap();
    let studio_blob = lib
        .write_blob(&format!("ml_{:032x}", 7), "png", &png(false))
        .unwrap();
    let own = data_dir.join("threads/thr_1/blobs/own.png");
    let other = data_dir.join("threads/thr_2/blobs/other.png");
    atomic_write(&own, &png(false)).unwrap();
    atomic_write(&other, &png(false)).unwrap();
    let read = |path: &Path, roots: &crate::inputs::InputRoots| {
        crate::inputs::read_image_input(
            &path.to_string_lossy(),
            roots,
            MEDIA_GENERATED_IMAGE_MAX_BYTES,
        )
        .is_ok()
    };
    let thread = crate::inputs::InputRoots {
        workspace_root: None,
        thread_blobs_dir: Some(data_dir.join("threads/thr_1/blobs")),
        data_dir: Some(data_dir.clone()),
        fenced: None,
    };
    assert!(read(&own, &thread), "a thread reads its own blobs");
    assert!(
        !read(&other, &thread),
        "a thread never reads another thread's blobs"
    );
    assert!(
        !read(&studio_blob, &thread),
        "a thread never reads studio library blobs"
    );
    assert!(
        !read(Path::new(&upload.path), &thread),
        "a thread never reads studio uploads"
    );
    let studio = crate::inputs::InputRoots {
        workspace_root: None,
        thread_blobs_dir: None,
        data_dir: Some(data_dir.clone()),
        fenced: None,
    };
    assert!(read(&own, &studio) && read(&other, &studio));
    assert!(read(&studio_blob, &studio) && read(Path::new(&upload.path), &studio));
}

#[test]
fn thumbnail_rejects_oversized_dimension_image() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = MediaLibrary::new(tmp.path()).unwrap();
    let wide_img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        16_385,
        1,
        image::Rgba([1, 2, 3, 255]),
    ));
    let mut wide_png = Cursor::new(Vec::new());
    wide_img
        .write_to(&mut wide_png, image::ImageFormat::Png)
        .unwrap();
    let mut entry = item(&lib, 99, MediaLibraryOrigin::Studio, MediaKind::Image);
    let path = lib
        .write_blob(&entry.id, "png", wide_png.get_ref())
        .unwrap();
    entry.input_path = path.to_string_lossy().into_owned();
    assert!(
        lib.thumbnail(&entry).is_err(),
        "thumbnail must enforce image decode dimension limits"
    );
}
