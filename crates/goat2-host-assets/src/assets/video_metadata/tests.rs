use super::*;
use std::io::Write;

fn mp4_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
    out.extend_from_slice(fourcc);
    out.extend_from_slice(payload);
    out
}

fn mp4_box64(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + payload.len());
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(fourcc);
    out.extend_from_slice(&((16 + payload.len()) as u64).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn ftyp(brand: &[u8; 4]) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(brand);
    payload.extend_from_slice(&0u32.to_be_bytes());
    payload.extend_from_slice(brand);
    mp4_box(b"ftyp", &payload)
}

fn mvhd_v0(timescale: u32, duration: u32) -> Vec<u8> {
    let mut p = vec![0u8; 20];
    p[0] = 0; // version 0
    p[12..16].copy_from_slice(&timescale.to_be_bytes());
    p[16..20].copy_from_slice(&duration.to_be_bytes());
    mp4_box(b"mvhd", &p)
}

fn mvhd_v1(timescale: u32, duration: u64) -> Vec<u8> {
    let mut p = vec![0u8; 32];
    p[0] = 1; // version 1
    p[20..24].copy_from_slice(&timescale.to_be_bytes());
    p[24..32].copy_from_slice(&duration.to_be_bytes());
    mp4_box(b"mvhd", &p)
}

fn tkhd_v0(width: u32, height: u32, rotated_90: bool) -> Vec<u8> {
    let mut p = vec![0u8; 84];
    p[0] = 0;
    if rotated_90 {
        // 90 deg rotation matrix: a=0, b=0x00010000, c=-0x00010000, d=0
        p[44..48].copy_from_slice(&0x0001_0000i32.to_be_bytes());
        p[52..56].copy_from_slice(&(-0x0001_0000i32).to_be_bytes());
    } else {
        // Identity matrix: a=0x00010000, d=0x00010000
        p[40..44].copy_from_slice(&0x0001_0000i32.to_be_bytes());
        p[56..60].copy_from_slice(&0x0001_0000i32.to_be_bytes());
    }
    p[76..80].copy_from_slice(&(width << 16).to_be_bytes());
    p[80..84].copy_from_slice(&(height << 16).to_be_bytes());
    mp4_box(b"tkhd", &p)
}

fn tkhd_v1(width: u32, height: u32) -> Vec<u8> {
    let mut p = vec![0u8; 96];
    p[0] = 1;
    p[52..56].copy_from_slice(&0x0001_0000i32.to_be_bytes());
    p[68..72].copy_from_slice(&0x0001_0000i32.to_be_bytes());
    p[88..92].copy_from_slice(&(width << 16).to_be_bytes());
    p[92..96].copy_from_slice(&(height << 16).to_be_bytes());
    mp4_box(b"tkhd", &p)
}

fn hdlr(handler: &[u8; 4]) -> Vec<u8> {
    let mut p = vec![0u8; 24];
    p[8..12].copy_from_slice(handler);
    mp4_box(b"hdlr", &p)
}

fn stsd_visual(width: u16, height: u16) -> Vec<u8> {
    let mut p = vec![0u8; 44];
    p[4..8].copy_from_slice(&1u32.to_be_bytes()); // entry_count = 1
    p[8..12].copy_from_slice(&36u32.to_be_bytes()); // entry_size = 36
    p[12..16].copy_from_slice(b"avc1");
    p[40..42].copy_from_slice(&width.to_be_bytes());
    p[42..44].copy_from_slice(&height.to_be_bytes());
    mp4_box(b"stsd", &p)
}

fn ebml_vint_size(val: u64) -> Vec<u8> {
    if val < 0x7F {
        vec![(val as u8) | 0x80]
    } else if val < 0x3FFF {
        let v = (val as u16) | 0x4000;
        v.to_be_bytes().to_vec()
    } else {
        let v = (val as u32) | 0x1000_0000;
        v.to_be_bytes().to_vec()
    }
}

fn ebml_el(id: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(id);
    out.extend_from_slice(&ebml_vint_size(payload.len() as u64));
    out.extend_from_slice(payload);
    out
}

fn ebml_el_unknown(id: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(id);
    out.extend_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    out.extend_from_slice(payload);
    out
}

fn make_webm(timestamp_scale: Option<u64>, duration_f64: Option<f64>, w: u16, h: u16) -> Vec<u8> {
    let ebml_hdr = ebml_el(&[0x1A, 0x45, 0xDF, 0xA3], &ebml_el(&[0x42, 0x82], b"webm"));
    let mut info_body = Vec::new();
    if let Some(scale) = timestamp_scale {
        info_body.extend_from_slice(&ebml_el(&[0x2A, 0xD7, 0xB1], &scale.to_be_bytes()));
    }
    if let Some(d) = duration_f64 {
        info_body.extend_from_slice(&ebml_el(&[0x44, 0x89], &d.to_be_bytes()));
    }
    let info = ebml_el(&[0x15, 0x49, 0xA9, 0x66], &info_body);

    // Audio track first (TrackType = 2), followed by Video track (TrackType = 1).
    let audio_entry = ebml_el(&[0xAE], &ebml_el(&[0x83], &[2]));
    let mut video_body = Vec::new();
    video_body.extend_from_slice(&ebml_el(&[0xB0], &w.to_be_bytes()));
    video_body.extend_from_slice(&ebml_el(&[0xBA], &h.to_be_bytes()));
    let mut video_entry_body = Vec::new();
    // Put Video element before TrackType to verify order independence.
    video_entry_body.extend_from_slice(&ebml_el(&[0xE0], &video_body));
    video_entry_body.extend_from_slice(&ebml_el(&[0x83], &[1]));
    let video_entry = ebml_el(&[0xAE], &video_entry_body);

    let mut tracks_body = Vec::new();
    tracks_body.extend_from_slice(&audio_entry);
    tracks_body.extend_from_slice(&video_entry);
    let tracks = ebml_el(&[0x16, 0x54, 0xAE, 0x6B], &tracks_body);

    let mut seg_body = Vec::new();
    seg_body.extend_from_slice(&info);
    seg_body.extend_from_slice(&tracks);
    let segment = ebml_el(&[0x18, 0x53, 0x80, 0x67], &seg_body);

    let mut out = Vec::new();
    out.extend_from_slice(&ebml_hdr);
    out.extend_from_slice(&segment);
    out
}

#[test]
fn parses_mp4_v0_mvhd_and_tkhd_ignoring_audio_track() {
    let audio_trak = mp4_box(
        b"trak",
        &[tkhd_v0(640, 480, false), mp4_box(b"mdia", &hdlr(b"soun"))].concat(),
    );
    let video_trak = mp4_box(
        b"trak",
        &[tkhd_v0(1280, 720, false), mp4_box(b"mdia", &hdlr(b"vide"))].concat(),
    );
    let moov = mp4_box(
        b"moov",
        &[mvhd_v0(1000, 15_000), audio_trak, video_trak].concat(),
    );
    let mp4 = [ftyp(b"isom"), moov].concat();
    assert_eq!(
        sniff_video_metadata(&mp4),
        Some(VideoMetadata {
            duration_ms: Some(15_000),
            width: Some(1280),
            height: Some(720),
        })
    );
}

#[test]
fn parses_mp4_v1_mvhd_and_tkhd_plus_stsd_fallback() {
    // tkhd has 0x0 so parser must fall back to stsd VisualSampleEntry.
    let stbl = mp4_box(b"stbl", &stsd_visual(1920, 1080));
    let minf = mp4_box(b"minf", &stbl);
    let mdia = mp4_box(b"mdia", &[hdlr(b"vide"), minf].concat());
    let video_trak = mp4_box(b"trak", &[tkhd_v1(0, 0), mdia].concat());
    let moov = mp4_box(b"moov", &[mvhd_v1(90_000, 1_350_000), video_trak].concat());
    let mov = [ftyp(b"qt  "), moov].concat();
    assert_eq!(
        sniff_video_metadata(&mov),
        Some(VideoMetadata {
            duration_ms: Some(15_000),
            width: Some(1920),
            height: Some(1080),
        })
    );
}

#[test]
fn parses_mp4_rotated_90_deg_display_dimensions() {
    let video_trak = mp4_box(
        b"trak",
        &[tkhd_v0(1920, 1080, true), mp4_box(b"mdia", &hdlr(b"vide"))].concat(),
    );
    let moov = mp4_box(b"moov", &[mvhd_v0(1000, 3_250), video_trak].concat());
    let mp4 = [ftyp(b"mp42"), moov].concat();
    assert_eq!(
        sniff_video_metadata(&mp4),
        Some(VideoMetadata {
            duration_ms: Some(3_250),
            width: Some(1080),
            height: Some(1920),
        })
    );
}

#[test]
fn seeks_past_large_mdat_to_trailing_moov_without_reading_mdat_payload() {
    // Build a file whose `mdat` is 2 MiB (4x larger than MAX_VIDEO_HEADER_READ_BYTES)
    // followed by a trailing `moov` box. If the parser read `mdat`, it would blow the 512 KiB cap.
    let video_trak = mp4_box(
        b"trak",
        &[tkhd_v0(1280, 720, false), mp4_box(b"mdia", &hdlr(b"vide"))].concat(),
    );
    let moov = mp4_box(b"moov", &[mvhd_v0(600, 9_000), video_trak].concat());
    let mdat_payload = vec![0xABu8; 2 * 1024 * 1024];
    let mdat = mp4_box64(b"mdat", &mdat_payload);

    let mut file = tempfile::tempfile().expect("tempfile");
    file.write_all(&ftyp(b"isom")).expect("write ftyp");
    file.write_all(&mdat).expect("write mdat");
    file.write_all(&moov).expect("write moov");
    file.flush().expect("flush");

    assert_eq!(
        sniff_video_metadata_from_file(&mut file),
        Some(VideoMetadata {
            duration_ms: Some(15_000),
            width: Some(1280),
            height: Some(720),
        })
    );
}

#[test]
fn parses_webm_f64_and_f32_duration_and_unknown_size_segment() {
    let webm = make_webm(Some(500_000), Some(30_000.0), 1280, 720);
    assert_eq!(
        sniff_video_metadata(&webm),
        Some(VideoMetadata {
            duration_ms: Some(15_000),
            width: Some(1280),
            height: Some(720),
        })
    );

    // f32 Duration + default TimestampScale (1_000_000 ns) + unknown-size Segment.
    let ebml_hdr = ebml_el(&[0x1A, 0x45, 0xDF, 0xA3], &ebml_el(&[0x42, 0x82], b"webm"));
    let dur_f32 = 1000.0f32.to_be_bytes();
    let info = ebml_el(&[0x15, 0x49, 0xA9, 0x66], &ebml_el(&[0x44, 0x89], &dur_f32));
    let video = ebml_el(
        &[0xE0],
        &[
            ebml_el(&[0xB0], &32u16.to_be_bytes()),
            ebml_el(&[0xBA], &24u16.to_be_bytes()),
        ]
        .concat(),
    );
    let track_entry = ebml_el(&[0xAE], &[ebml_el(&[0x83], &[1]), video].concat());
    let tracks = ebml_el(&[0x16, 0x54, 0xAE, 0x6B], &track_entry);
    let segment = ebml_el_unknown(&[0x18, 0x53, 0x80, 0x67], &[info, tracks].concat());
    let stream_webm = [ebml_hdr, segment].concat();
    assert_eq!(
        sniff_video_metadata(&stream_webm),
        Some(VideoMetadata {
            duration_ms: Some(1_000),
            width: Some(32),
            height: Some(24),
        })
    );
}

#[test]
fn rejects_malformed_truncated_oversized_and_non_video_inputs_without_panicking() {
    // Empty, short, non-video
    assert_eq!(sniff_video_metadata(b""), None);
    assert_eq!(sniff_video_metadata(b"not a video at all"), None);
    assert_eq!(sniff_video_metadata(b"\x89PNG\r\n\x1a\n12345678"), None);
    // Image-only HEIC/AVIF ftyp rejected
    assert_eq!(sniff_video_metadata(&ftyp(b"avif")), None);
    assert_eq!(sniff_video_metadata(&ftyp(b"heic")), None);
    // Bogus box size < 8 (size = 4)
    assert_eq!(
        sniff_video_metadata(&[0, 0, 0, 4, b'm', b'o', b'o', b'v']),
        None
    );
    // Oversized box extending beyond EOF
    assert_eq!(
        sniff_video_metadata(&[0x7F, 0xFF, 0xFF, 0xFF, b'm', b'o', b'o', b'v', 0, 0]),
        None
    );
    // 64-bit extended box with size < 16 (zero-advance / invalid)
    assert_eq!(
        sniff_video_metadata(&[0, 0, 0, 1, b'm', b'o', b'o', b'v', 0, 0, 0, 0, 0, 0, 0, 8]),
        None
    );
    // Corrupt zero timescale & zero dimensions
    let bad_moov = mp4_box(
        b"moov",
        &[
            mvhd_v0(0, 1000),
            mp4_box(
                b"trak",
                &[tkhd_v0(0, 0, false), mp4_box(b"mdia", &hdlr(b"vide"))].concat(),
            ),
        ]
        .concat(),
    );
    assert_eq!(
        sniff_video_metadata(&[ftyp(b"isom"), bad_moov].concat()),
        None
    );
    // Truncated EBML & NaN duration
    assert_eq!(sniff_video_metadata(&[0x1A, 0x45, 0xDF, 0xA3]), None);
    assert_eq!(
        sniff_video_metadata(&[0x1A, 0x45, 0xDF, 0xA3, 0x00, 0x00, 0x00, 0x00]),
        None
    );
    let nan_webm = make_webm(Some(1_000_000), Some(f64::NAN), 0, 0);
    assert_eq!(sniff_video_metadata(&nan_webm), None);
    let inf_webm = make_webm(Some(1_000_000), Some(f64::INFINITY), 0, 0);
    assert_eq!(sniff_video_metadata(&inf_webm), None);
    // Deeply nested ISO boxes (16 > MAX_ISO_DEPTH) must terminate safely
    let mut nested = mvhd_v0(1000, 5000);
    for _ in 0..16 {
        nested = mp4_box(b"moov", &nested);
    }
    let _ = sniff_video_metadata(&nested);
    // Many empty free boxes (> MAX_ISO_BOXES) must hit box cap safely
    let mut many = ftyp(b"isom");
    for _ in 0..(MAX_ISO_BOXES + 32) {
        many.extend_from_slice(&mp4_box(b"free", &[]));
    }
    many.extend_from_slice(&mp4_box(b"moov", &mvhd_v0(1000, 5000)));
    assert_eq!(sniff_video_metadata(&many), None);
}

#[test]
fn parses_fragmented_mp4_mehd_and_mdhd_fallbacks() {
    // Fragmented MP4: mvhd.duration == 0, mvex/mehd carries the total duration.
    let mut mehd_p = vec![0u8; 8];
    mehd_p[4..8].copy_from_slice(&12_500u32.to_be_bytes());
    let mvex = mp4_box(b"mvex", &mp4_box(b"mehd", &mehd_p));
    let video_trak = mp4_box(
        b"trak",
        &[tkhd_v0(800, 600, false), mp4_box(b"mdia", &hdlr(b"vide"))].concat(),
    );
    let moov = mp4_box(b"moov", &[mvhd_v0(1000, 0), mvex, video_trak].concat());
    let fmp4 = [ftyp(b"isom"), moov].concat();
    assert_eq!(
        sniff_video_metadata(&fmp4),
        Some(VideoMetadata {
            duration_ms: Some(12_500),
            width: Some(800),
            height: Some(600),
        })
    );

    // mvhd unknown duration (u32::MAX), mdhd carries the video track duration.
    let mut mdhd_p = vec![0u8; 20];
    mdhd_p[12..16].copy_from_slice(&1000u32.to_be_bytes());
    mdhd_p[16..20].copy_from_slice(&4_200u32.to_be_bytes());
    let mdia = mp4_box(
        b"mdia",
        &[mp4_box(b"mdhd", &mdhd_p), hdlr(b"vide")].concat(),
    );
    let trak = mp4_box(b"trak", &[tkhd_v0(640, 360, false), mdia].concat());
    let moov2 = mp4_box(b"moov", &[mvhd_v0(1000, u32::MAX), trak].concat());
    assert_eq!(
        sniff_video_metadata(&[ftyp(b"mp42"), moov2].concat()),
        Some(VideoMetadata {
            duration_ms: Some(4_200),
            width: Some(640),
            height: Some(360),
        })
    );
}

#[test]
fn video_attachment_candidate_filters_mime_and_generic_extensions() {
    assert!(is_video_attachment_candidate("video/mp4", "clip.bin"));
    assert!(is_video_attachment_candidate(
        "video/mp4; codecs=avc1",
        "clip"
    ));
    assert!(is_video_attachment_candidate("video/webm", "x"));
    assert!(is_video_attachment_candidate("video/quicktime", "x"));
    assert!(is_video_attachment_candidate("video/x-matroska", "x"));
    assert!(is_video_attachment_candidate(
        "application/octet-stream",
        "recording.MOV"
    ));
    assert!(is_video_attachment_candidate("", "demo.webm"));
    assert!(!is_video_attachment_candidate("image/png", "fake.mp4"));
    assert!(!is_video_attachment_candidate("text/plain", "notes.mp4"));
    assert!(!is_video_attachment_candidate(
        "application/octet-stream",
        "archive.tar.gz"
    ));
}

#[cfg(unix)]
#[test]
fn thread_blob_video_sniff_reads_plain_blob_and_refuses_symlinks() {
    use crate::assets::AssetService;
    use crate::store::LaneAStore;
    use goat2_contracts::{BlobRef, ThreadId};
    use std::sync::Arc;

    let temp = tempfile::tempdir().expect("tempdir");
    let (store, _) = LaneAStore::open(temp.path()).expect("open store");
    let threads = temp.path().join("threads");
    let tid = ThreadId::new("vid-symlink-test");
    let blobs = threads.join(tid.as_str()).join("blobs");
    std::fs::create_dir_all(&blobs).expect("mkdir blobs");

    let webm = make_webm(Some(1_000_000), Some(2_500.0), 640, 480);
    let plain_path = blobs.join("clip.webm");
    std::fs::write(&plain_path, &webm).expect("write plain");
    let outside = temp.path().join("outside.webm");
    std::fs::write(&outside, &webm).expect("write outside");
    let link_path = blobs.join("link.webm");
    std::os::unix::fs::symlink(&outside, &link_path).expect("symlink");

    let assets = AssetService::new(threads, Arc::new(store), Some(temp.path().to_owned()));
    assert_eq!(
        assets.sniff_thread_blob_video_metadata(
            &tid,
            &BlobRef {
                path: "blobs/clip.webm".into(),
                size_bytes: webm.len() as u64,
            },
        ),
        Some(VideoMetadata {
            duration_ms: Some(2_500),
            width: Some(640),
            height: Some(480),
        })
    );
    // Symlink inside blobs/ must be refused.
    assert_eq!(
        assets.sniff_thread_blob_video_metadata(
            &tid,
            &BlobRef {
                path: "blobs/link.webm".into(),
                size_bytes: webm.len() as u64,
            },
        ),
        None
    );
    // Path traversal must be refused.
    assert_eq!(
        assets.sniff_thread_blob_video_metadata(
            &tid,
            &BlobRef {
                path: "blobs/../outside.webm".into(),
                size_bytes: webm.len() as u64,
            },
        ),
        None
    );
}

#[test]
fn parses_iso_size_zero_eof_box_rotation_180_270_and_v1_mehd_mdhd() {
    // size == 0 trailing moov box extending to EOF, with 180-deg matrix (no swap)
    let mut tkhd_180 = vec![0u8; 84];
    tkhd_180[40..44].copy_from_slice(&(-0x0001_0000i32).to_be_bytes());
    tkhd_180[56..60].copy_from_slice(&(-0x0001_0000i32).to_be_bytes());
    tkhd_180[76..80].copy_from_slice(&(1280u32 << 16).to_be_bytes());
    tkhd_180[80..84].copy_from_slice(&(720u32 << 16).to_be_bytes());
    let trak_180 = mp4_box(
        b"trak",
        &[
            mp4_box(b"tkhd", &tkhd_180),
            mp4_box(b"mdia", &hdlr(b"vide")),
        ]
        .concat(),
    );
    let moov_payload = [mvhd_v0(1000, 7_500), trak_180].concat();
    let mut size_zero_moov = Vec::with_capacity(8 + moov_payload.len());
    size_zero_moov.extend_from_slice(&0u32.to_be_bytes());
    size_zero_moov.extend_from_slice(b"moov");
    size_zero_moov.extend_from_slice(&moov_payload);
    let mp4_eof = [ftyp(b"isom"), size_zero_moov].concat();
    assert_eq!(
        sniff_video_metadata(&mp4_eof),
        Some(VideoMetadata {
            duration_ms: Some(7_500),
            width: Some(1280),
            height: Some(720),
        })
    );

    // 270-deg rotation matrix (swaps axes) + v1 64-bit mehd
    let mut tkhd_270 = vec![0u8; 84];
    tkhd_270[44..48].copy_from_slice(&(-0x0001_0000i32).to_be_bytes());
    tkhd_270[52..56].copy_from_slice(&0x0001_0000i32.to_be_bytes());
    tkhd_270[76..80].copy_from_slice(&(1920u32 << 16).to_be_bytes());
    tkhd_270[80..84].copy_from_slice(&(1080u32 << 16).to_be_bytes());
    let trak_270 = mp4_box(
        b"trak",
        &[
            mp4_box(b"tkhd", &tkhd_270),
            mp4_box(b"mdia", &hdlr(b"vide")),
        ]
        .concat(),
    );
    let mut mehd_v1 = vec![0u8; 12];
    mehd_v1[0] = 1;
    mehd_v1[4..12].copy_from_slice(&9_000u64.to_be_bytes());
    let mvex = mp4_box(b"mvex", &mp4_box(b"mehd", &mehd_v1));
    let moov_270 = mp4_box(b"moov", &[mvhd_v0(1000, 0), mvex, trak_270].concat());
    assert_eq!(
        sniff_video_metadata(&[ftyp(b"mp42"), moov_270].concat()),
        Some(VideoMetadata {
            duration_ms: Some(9_000),
            width: Some(1080),
            height: Some(1920),
        })
    );
}

#[test]
fn parses_live_webm_without_duration_and_bounds_cluster_and_element_caps() {
    // Live WebM: no Duration element, valid dimensions only.
    let live = make_webm(Some(1_000_000), None, 640, 360);
    assert_eq!(
        sniff_video_metadata(&live),
        Some(VideoMetadata {
            duration_ms: None,
            width: Some(640),
            height: Some(360),
        })
    );

    // Cluster skipping (2 clusters before Info/Tracks succeeds without reading cluster payloads).
    let ebml_hdr = ebml_el(&[0x1A, 0x45, 0xDF, 0xA3], &ebml_el(&[0x42, 0x82], b"webm"));
    let big_cluster = ebml_el(&[0x1F, 0x43, 0xB6, 0x75], &vec![0u8; 1024]);
    let info = ebml_el(
        &[0x15, 0x49, 0xA9, 0x66],
        &ebml_el(&[0x44, 0x89], &5_000.0f64.to_be_bytes()),
    );
    let mut seg_2 = Vec::new();
    for _ in 0..2 {
        seg_2.extend_from_slice(&big_cluster);
    }
    seg_2.extend_from_slice(&info);
    let ok_clustered = [ebml_hdr.clone(), ebml_el(&[0x18, 0x53, 0x80, 0x67], &seg_2)].concat();
    assert_eq!(
        sniff_video_metadata(&ok_clustered),
        Some(VideoMetadata {
            duration_ms: Some(5_000),
            width: None,
            height: None,
        })
    );

    // Too many Clusters (> MAX_EBML_SKIPPED_CLUSTERS) stops safely.
    let mut seg_many = Vec::new();
    for _ in 0..(MAX_EBML_SKIPPED_CLUSTERS + 2) {
        seg_many.extend_from_slice(&big_cluster);
    }
    seg_many.extend_from_slice(&info);
    let capped_clustered = [
        ebml_hdr.clone(),
        ebml_el(&[0x18, 0x53, 0x80, 0x67], &seg_many),
    ]
    .concat();
    assert_eq!(sniff_video_metadata(&capped_clustered), None);

    // Excessive Void elements (> MAX_EBML_ELEMENTS) stops safely.
    let void_el = ebml_el(&[0xEC], &[]);
    let mut seg_voids = Vec::new();
    for _ in 0..(MAX_EBML_ELEMENTS + 16) {
        seg_voids.extend_from_slice(&void_el);
    }
    seg_voids.extend_from_slice(&info);
    let capped_voids = [ebml_hdr, ebml_el(&[0x18, 0x53, 0x80, 0x67], &seg_voids)].concat();
    assert_eq!(sniff_video_metadata(&capped_voids), None);
}
