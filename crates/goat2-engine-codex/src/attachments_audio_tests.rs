use super::*;
use serde_json::json;

fn bmff_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = (8 + payload.len()) as u32;
    let mut out = Vec::with_capacity(size as usize);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

fn bmff_box64(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = (16 + payload.len()) as u64;
    let mut out = Vec::with_capacity(size as usize);
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn bmff_box_eof(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

fn bmff_trak(handler: &[u8; 4]) -> Vec<u8> {
    let mut hdlr_payload = vec![0u8; 12];
    hdlr_payload[8..12].copy_from_slice(handler);
    let mdia = bmff_box(b"mdia", &bmff_box(b"hdlr", &hdlr_payload));
    bmff_box(b"trak", &mdia)
}

fn bmff_mvhd_v0(timescale: u32, duration: u32) -> Vec<u8> {
    let mut payload = vec![0u8; 20];
    payload[12..16].copy_from_slice(&timescale.to_be_bytes());
    payload[16..20].copy_from_slice(&duration.to_be_bytes());
    bmff_box(b"mvhd", &payload)
}

fn ogg_bos_page(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(28 + payload.len());
    out.extend_from_slice(b"OggS");
    out.push(0); // version
    out.push(0x02); // BOS
    out.extend_from_slice(&[0u8; 20]); // granule, serial, seq, crc
    out.push(1); // 1 segment
    out.push(payload.len() as u8);
    out.extend_from_slice(payload);
    out
}

fn ebml_vint_size(len: usize) -> Vec<u8> {
    if len < 127 {
        vec![0x80 | (len as u8)]
    } else {
        let v = 0x4000u16 | (len as u16);
        v.to_be_bytes().to_vec()
    }
}

fn ebml_elem(id: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(id);
    out.extend_from_slice(&ebml_vint_size(payload.len()));
    out.extend_from_slice(payload);
    out
}

fn synthetic_webm(track_types: &[u8], duration_ms: Option<f64>) -> Vec<u8> {
    let doc_type = ebml_elem(&[0x42, 0x82], b"webm");
    let ebml_hdr = ebml_elem(&[0x1A, 0x45, 0xDF, 0xA3], &doc_type);
    let mut tracks_payload = Vec::new();
    for &tt in track_types {
        let track_type = ebml_elem(&[0x83], &[tt]);
        tracks_payload.extend_from_slice(&ebml_elem(&[0xAE], &track_type));
    }
    let mut seg_payload = Vec::new();
    if let Some(ms) = duration_ms {
        let scale = ebml_elem(&[0x2A, 0xD7, 0xB1], &1_000_000u32.to_be_bytes());
        let dur = ebml_elem(&[0x44, 0x89], &ms.to_be_bytes());
        let mut info_payload = scale;
        info_payload.extend_from_slice(&dur);
        seg_payload.extend_from_slice(&ebml_elem(&[0x15, 0x49, 0xA9, 0x66], &info_payload));
    }
    seg_payload.extend_from_slice(&ebml_elem(&[0x16, 0x54, 0xAE, 0x6B], &tracks_payload));
    let mut out = ebml_hdr;
    out.extend_from_slice(&ebml_elem(&[0x18, 0x53, 0x80, 0x67], &seg_payload));
    out
}

fn synthetic_wav(channels: u16, sample_rate: u32, bits_per_sample: u16, data_len: u32) -> Vec<u8> {
    let block_align = channels * (bits_per_sample / 8);
    let byte_rate = sample_rate * u32::from(block_align);
    let mut out = Vec::with_capacity(44);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36u32.saturating_add(data_len)).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out
}

fn make_attachment(name: &str, mime_type: &str, duration_ms: Option<u64>) -> ChatAttachment {
    ChatAttachment {
        kind: ChatAttachmentType::File,
        id: name.into(),
        name: name.into(),
        mime_type: mime_type.into(),
        size_bytes: 0,
        blob: None,
        duration_ms,
        width: None,
        height: None,
    }
}

fn make_input(attachments: Vec<ChatAttachment>) -> EngineInput {
    EngineInput {
        input_id: goat2_contracts::InputId::new("a"),
        kind: goat2_engine_api::EngineInputKind::Prompt,
        text: "".into(),
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        attachments,
    }
}

#[test]
fn audio_alias_bounds_headers_and_budget() {
    let dir = std::env::temp_dir().join(format!("codex-audio-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let base = dir.clone();
    let resolver: AttachmentResolver = Arc::new(move |_, a, _| {
        Some(ResolvedAttachment {
            path: base.join(&a.name),
            bytes: None,
        })
    });
    let mib = 1024 * 1024;
    let webm = synthetic_webm(&[2], None);
    let mut ogg = ogg_bos_page(b"OpusHead\x01\x02");
    // Append a non-BOS Ogg page so trailing sparse bytes follow a valid BOS header sequence.
    let mut ogg_cont = ogg_bos_page(b"OpusTags");
    ogg_cont[5] = 0x00;
    ogg.extend_from_slice(&ogg_cont);
    let mut attachments = Vec::new();
    for (name, header, size) in [
        ("a.weba", webm.as_slice(), webm.len() as u64),
        ("large.weba", webm.as_slice(), 8 * mib + 1),
        ("empty.wav", &b""[..], 0),
        ("bad.wav", &b"text"[..], 48 * mib),
        ("huge.wav", &b"RIFF1234WAVE"[..], 51 * mib),
        ("alias.oga", ogg.as_slice(), 8 * mib),
        ("ok.wav", &b"RIFF1234WAVE"[..], 41 * mib),
        ("over.mp3", &b"ID3"[..], mib),
        ("ignored.flac", &b"fLaC"[..], 4),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, header).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_len(size)
            .unwrap();
        attachments.push(ChatAttachment {
            kind: ChatAttachmentType::File,
            id: "test".into(),
            name: name.into(),
            mime_type: "application/octet-stream".into(),
            size_bytes: 0,
            blob: None,
            duration_ms: None,
            width: None,
            height: None,
        });
    }
    let input = make_input(attachments);
    let mut items = vec![];
    let thread = ThreadId::new("test");
    append_codex_audio_inputs(
        &thread,
        std::slice::from_ref(&input),
        Some(&resolver),
        &mut items,
    )
    .unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(
        serde_json::to_value(&items[0]).unwrap(),
        json!({"type":"audio","url":format!("data:audio/webm;base64,{}",base64(&webm))})
    );
    assert!(matches!(&items[1],UserInput::Audio{url} if url.starts_with("data:audio/ogg;base64,")));
    assert_eq!(
        serde_json::to_value(&items[2]).unwrap(),
        json!({"type":"localAudio","path":dir.join("ok.wav")})
    );
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(
        append_codex_audio_inputs(&thread, &[input], Some(&resolver), &mut items).unwrap_err(),
        "Failed to read attachment 'test'."
    );
}

#[test]
fn mp4_validates_tracks_including_64bit_and_eof_moov_boxes() {
    let dir = std::env::temp_dir().join(format!("codex-audio-mp4-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let base = dir.clone();
    let resolver: AttachmentResolver = Arc::new(move |_, a, _| {
        Some(ResolvedAttachment {
            path: base.join(&a.name),
            bytes: None,
        })
    });

    let ftyp = bmff_box(b"ftyp", b"M4A \0\0\0\0M4A ");
    let mdat = bmff_box64(b"mdat", &[0u8; 32]);
    let audio_trak = bmff_trak(b"soun");
    let video_trak = bmff_trak(b"vide");

    // 1. Standard 32-bit moov with audio track.
    let mut valid_m4a = ftyp.clone();
    valid_m4a.extend_from_slice(&bmff_box(b"moov", &audio_trak));
    // 2. 64-bit moov after 64-bit mdat.
    let mut valid_64_m4a = ftyp.clone();
    valid_64_m4a.extend_from_slice(&mdat);
    valid_64_m4a.extend_from_slice(&bmff_box64(b"moov", &audio_trak));
    // 3. Size-0-to-EOF moov with audio track.
    let mut valid_eof_m4a = ftyp.clone();
    valid_eof_m4a.extend_from_slice(&mdat);
    valid_eof_m4a.extend_from_slice(&bmff_box_eof(b"moov", &audio_trak));
    // 4. Disguised video-only file with .m4a extension.
    let mut video_only_m4a = ftyp.clone();
    video_only_m4a.extend_from_slice(&bmff_box(b"moov", &video_trak));
    // 5. Disguised video+audio file inside size-0-to-EOF moov.
    let mut muxed_eof_payload = audio_trak.clone();
    muxed_eof_payload.extend_from_slice(&video_trak);
    let mut muxed_eof_m4a = ftyp.clone();
    muxed_eof_m4a.extend_from_slice(&bmff_box_eof(b"moov", &muxed_eof_payload));
    // 6. MP4 missing moov completely.
    let mut no_moov_m4a = ftyp.clone();
    no_moov_m4a.extend_from_slice(&mdat);

    let files = [
        ("valid.m4a", valid_m4a, "audio/mp4"),
        ("valid64.m4a", valid_64_m4a, "audio/mp4"),
        ("valid_eof.m4a", valid_eof_m4a, "audio/mp4"),
        ("disguised_video.m4a", video_only_m4a, "audio/mp4"),
        ("disguised_muxed_eof.m4a", muxed_eof_m4a, "audio/mp4"),
        ("no_moov.m4a", no_moov_m4a, "audio/mp4"),
    ];
    let mut attachments = Vec::new();
    for (name, data, mime) in files {
        std::fs::write(dir.join(name), data).unwrap();
        attachments.push(make_attachment(name, mime, None));
    }

    let mut items = Vec::new();
    append_codex_audio_inputs(
        &ThreadId::new("mp4"),
        &[make_input(attachments)],
        Some(&resolver),
        &mut items,
    )
    .unwrap();

    let admitted: Vec<String> = items
        .iter()
        .filter_map(|item| match item {
            UserInput::LocalAudio { path } => {
                path.file_name().and_then(|n| n.to_str()).map(str::to_owned)
            }
            _ => None,
        })
        .collect();
    assert_eq!(admitted, vec!["valid.m4a", "valid64.m4a", "valid_eof.m4a"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ogg_and_webm_reject_disguised_video_tracks() {
    let dir = std::env::temp_dir().join(format!("codex-audio-ogw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let base = dir.clone();
    let resolver: AttachmentResolver = Arc::new(move |_, a, _| {
        Some(ResolvedAttachment {
            path: base.join(&a.name),
            bytes: None,
        })
    });

    let mut theora_plus_vorbis = ogg_bos_page(b"\x80theora\x03\x02\x01");
    theora_plus_vorbis.extend_from_slice(&ogg_bos_page(b"\x01vorbis\0\0\0\0"));

    let cases = [
        (
            "good_opus.ogg",
            ogg_bos_page(b"OpusHead\x01\x02"),
            "audio/ogg",
        ),
        (
            "good_vorbis.ogg",
            ogg_bos_page(b"\x01vorbis\0\0\0\0"),
            "audio/ogg",
        ),
        (
            "bad_theora.ogg",
            ogg_bos_page(b"\x80theora\x03\x02\x01"),
            "audio/ogg",
        ),
        ("bad_muxed.ogg", theora_plus_vorbis, "audio/ogg"),
        ("bad_vp8.ogg", ogg_bos_page(b"OVP80\x01\x00"), "audio/ogg"),
        ("good_audio.webm", synthetic_webm(&[2], None), "audio/webm"),
        ("bad_video.webm", synthetic_webm(&[1], None), "audio/webm"),
        (
            "bad_muxed.webm",
            synthetic_webm(&[2, 1], None),
            "audio/webm",
        ),
        (
            "bad_no_audio.webm",
            synthetic_webm(&[0x11], None),
            "audio/webm",
        ),
    ];
    let mut attachments = Vec::new();
    for (name, data, mime) in cases {
        std::fs::write(dir.join(name), data).unwrap();
        attachments.push(make_attachment(name, mime, None));
    }

    let mut items = Vec::new();
    append_codex_audio_inputs(
        &ThreadId::new("ogw"),
        &[make_input(attachments)],
        Some(&resolver),
        &mut items,
    )
    .unwrap();

    let admitted: Vec<String> = items
        .iter()
        .filter_map(|item| match item {
            UserInput::LocalAudio { path } => {
                path.file_name().and_then(|n| n.to_str()).map(str::to_owned)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        admitted,
        vec!["good_opus.ogg", "good_vorbis.ogg", "good_audio.webm"]
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn decoded_pcm16_budget_rejects_oversized_wav_and_container_durations_with_actionable_error() {
    let dir = std::env::temp_dir().join(format!("codex-audio-pcm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let base = dir.clone();
    let resolver: AttachmentResolver = Arc::new(move |_, a, _| {
        Some(ResolvedAttachment {
            path: base.join(&a.name),
            bytes: None,
        })
    });

    // 1. 8 kHz 8-bit mono WAV: 12 MiB raw (< 50 MiB cap), but 1572.864s -> 72 MiB at 24 kHz PCM16 (> 64 MiB).
    let oversized_wav = synthetic_wav(1, 8_000, 8, 12 * 1024 * 1024);
    std::fs::write(dir.join("long_8khz.wav"), &oversized_wav).unwrap();
    let mut items = Vec::new();
    let err = append_codex_audio_inputs(
        &ThreadId::new("pcm"),
        &[make_input(vec![make_attachment(
            "long_8khz.wav",
            "audio/wav",
            None,
        )])],
        Some(&resolver),
        &mut items,
    )
    .unwrap_err();
    assert!(err.contains("64 MiB"), "{err}");
    assert!(err.contains("24 kHz PCM16"), "{err}");
    assert!(items.is_empty());

    // 2. Short valid 24 kHz 16-bit mono WAV (10 seconds = 480,000 bytes decoded) succeeds.
    let short_wav = synthetic_wav(1, 24_000, 16, 480_000);
    std::fs::write(dir.join("short.wav"), &short_wav).unwrap();
    append_codex_audio_inputs(
        &ThreadId::new("pcm"),
        &[make_input(vec![make_attachment(
            "short.wav",
            "audio/wav",
            None,
        )])],
        Some(&resolver),
        &mut items,
    )
    .unwrap();
    assert_eq!(items.len(), 1);

    // 3. Two 15-minute WAVs each fit individually (~41.2 MiB decoded) but exceed 64 MiB cumulatively.
    let fifteen_min_wav = synthetic_wav(1, 8_000, 8, 15 * 60 * 8_000);
    std::fs::write(dir.join("part1.wav"), &fifteen_min_wav).unwrap();
    std::fs::write(dir.join("part2.wav"), &fifteen_min_wav).unwrap();
    let mut multi_items = Vec::new();
    let err = append_codex_audio_inputs(
        &ThreadId::new("pcm"),
        &[make_input(vec![
            make_attachment("part1.wav", "audio/wav", None),
            make_attachment("part2.wav", "audio/wav", None),
        ])],
        Some(&resolver),
        &mut multi_items,
    )
    .unwrap_err();
    assert!(err.contains("64 MiB"), "{err}");
    assert!(err.contains("part2.wav"), "{err}");

    // 4. Oversized MP4 via mvhd duration (1,500 seconds -> ~68.7 MiB decoded PCM16).
    let ftyp = bmff_box(b"ftyp", b"M4A \0\0\0\0M4A ");
    let mut moov_payload = bmff_mvhd_v0(1_000, 1_500_000);
    moov_payload.extend_from_slice(&bmff_trak(b"soun"));
    let mut long_m4a = ftyp;
    long_m4a.extend_from_slice(&bmff_box(b"moov", &moov_payload));
    std::fs::write(dir.join("long.m4a"), &long_m4a).unwrap();
    let err = append_codex_audio_inputs(
        &ThreadId::new("pcm"),
        &[make_input(vec![make_attachment(
            "long.m4a",
            "audio/mp4",
            None,
        )])],
        Some(&resolver),
        &mut Vec::new(),
    )
    .unwrap_err();
    assert!(err.contains("64 MiB"), "{err}");

    // 5. Oversized WebM via Info duration (1,500,000 ms).
    let long_webm = synthetic_webm(&[2], Some(1_500_000.0));
    std::fs::write(dir.join("long.webm"), &long_webm).unwrap();
    let err = append_codex_audio_inputs(
        &ThreadId::new("pcm"),
        &[make_input(vec![make_attachment(
            "long.webm",
            "audio/webm",
            None,
        )])],
        Some(&resolver),
        &mut Vec::new(),
    )
    .unwrap_err();
    assert!(err.contains("64 MiB"), "{err}");

    let _ = std::fs::remove_dir_all(dir);
}
