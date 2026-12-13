use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::{Mutex, Notify};

use super::*;

#[test]
fn binary_envelope_17_byte_header_roundtrip_and_validation() {
    let payload = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0xFF, 0xD9];
    let env = ControlMediaFrameEnvelope::media(
        ControlMediaSurface::Desktop,
        ControlMediaCodec::Jpeg,
        FLAG_KEYFRAME | FLAG_TAKEOVER_ACTIVE,
        42,
        1280,
        720,
        15_432,
        2,
        payload.clone(),
    )
    .expect("valid media envelope");

    let encoded = env.encode().expect("encode media envelope");
    assert_eq!(encoded.len(), CONTROL_MEDIA_HEADER_BYTES + payload.len());
    assert_eq!(encoded[0], CONTROL_MEDIA_PROTOCOL_VERSION);
    assert_eq!(encoded[1], ControlMediaSurface::Desktop.as_u8());
    assert_eq!(encoded[2], ControlMediaCodec::Jpeg.as_u8());
    assert_eq!(encoded[3], FLAG_KEYFRAME | FLAG_TAKEOVER_ACTIVE);
    assert_eq!(
        u32::from_be_bytes([encoded[4], encoded[5], encoded[6], encoded[7]]),
        42
    );
    assert_eq!(u16::from_be_bytes([encoded[8], encoded[9]]), 1280);
    assert_eq!(u16::from_be_bytes([encoded[10], encoded[11]]), 720);
    assert_eq!(
        u32::from_be_bytes([encoded[12], encoded[13], encoded[14], encoded[15]]),
        15_432
    );
    assert_eq!(encoded[16], 2);
    assert_eq!(&encoded[CONTROL_MEDIA_HEADER_BYTES..], payload.as_slice());

    let decoded = ControlMediaFrameEnvelope::decode(&encoded).expect("decode roundtrip");
    assert_eq!(decoded, env);
    assert!(decoded.is_media_pixels());
    assert!(!decoded.is_private_wipe());

    // Private wipe is strictly 17 bytes with 0-byte payload.
    let wipe = ControlMediaFrameEnvelope::private_wipe(ControlMediaSurface::Browser, 7, 10, 0);
    let wipe_bytes = wipe.encode().expect("encode wipe");
    assert_eq!(wipe_bytes.len(), CONTROL_MEDIA_HEADER_BYTES);
    let wipe_decoded = ControlMediaFrameEnvelope::decode(&wipe_bytes).expect("decode wipe");
    assert!(wipe_decoded.is_private_wipe());
    assert!(!wipe_decoded.is_media_pixels());
    assert!(wipe_decoded.payload.is_empty());

    // Reject truncated, wrong version, unknown surface/codec, invalid flags, invalid stage, and
    // private-wipe carrying pixel bytes.
    assert_eq!(
        ControlMediaFrameEnvelope::decode(&[0u8; 16]),
        Err(EnvelopeError::TooShort { len: 16 })
    );
    let mut bad_ver = encoded.clone();
    bad_ver[0] = 99;
    assert_eq!(
        ControlMediaFrameEnvelope::decode(&bad_ver),
        Err(EnvelopeError::UnsupportedVersion { version: 99 })
    );
    let mut bad_surface = encoded.clone();
    bad_surface[1] = 9;
    assert_eq!(
        ControlMediaFrameEnvelope::decode(&bad_surface),
        Err(EnvelopeError::UnknownSurface { raw: 9 })
    );
    let mut bad_codec = encoded.clone();
    bad_codec[2] = 9;
    assert_eq!(
        ControlMediaFrameEnvelope::decode(&bad_codec),
        Err(EnvelopeError::UnknownCodec { raw: 9 })
    );
    let mut bad_flags = encoded.clone();
    bad_flags[3] = 0x80;
    assert_eq!(
        ControlMediaFrameEnvelope::decode(&bad_flags),
        Err(EnvelopeError::InvalidFlags { flags: 0x80 })
    );
    let mut bad_stage = encoded.clone();
    bad_stage[16] = 4;
    assert_eq!(
        ControlMediaFrameEnvelope::decode(&bad_stage),
        Err(EnvelopeError::InvalidCadenceStage { stage: 4 })
    );
    let mut wipe_with_bytes = wipe_bytes.clone();
    wipe_with_bytes.push(0xAA);
    assert_eq!(
        ControlMediaFrameEnvelope::decode(&wipe_with_bytes),
        Err(EnvelopeError::PrivateWipeWithPayload { len: 1 })
    );
}

#[test]
fn adaptive_cadence_4_stages_dedup_and_instant_wake() {
    let mut cadence = AdaptiveCadence::new();
    assert_eq!(cadence.stage(), CadenceStage::Active);
    assert_eq!(cadence.interval(), Duration::from_millis(100));

    // First payload always emits at Active.
    assert_eq!(
        cadence.observe_payload(b"frame-a"),
        DedupDecision::Changed {
            stage: CadenceStage::Active
        }
    );

    // Consecutive duplicates escalate through Warm (5), Idle (12), DeepIdle (20).
    for i in 1..=DEEP_IDLE_THRESHOLD {
        let decision = cadence.observe_payload(b"frame-a");
        let expected_stage = if i >= DEEP_IDLE_THRESHOLD {
            CadenceStage::DeepIdle
        } else if i >= IDLE_THRESHOLD {
            CadenceStage::Idle
        } else if i >= WARM_THRESHOLD {
            CadenceStage::Warm
        } else {
            CadenceStage::Active
        };
        assert_eq!(
            decision,
            DedupDecision::Duplicate {
                stage: expected_stage,
                unchanged_streak: i,
            }
        );
    }
    assert_eq!(cadence.stage(), CadenceStage::DeepIdle);
    assert_eq!(cadence.interval(), Duration::from_millis(2_500));

    // Takeover input wakes immediately back to Active (100ms).
    cadence.wake_active();
    assert_eq!(cadence.stage(), CadenceStage::Active);
    assert_eq!(cadence.interval(), Duration::from_millis(100));

    // Pixel change emits and stays Active.
    assert_eq!(
        cadence.observe_payload(b"frame-b"),
        DedupDecision::Changed {
            stage: CadenceStage::Active
        }
    );

    // Reset (e.g. after PrivateWipe) forces same payload to emit again.
    cadence.reset();
    assert_eq!(
        cadence.observe_payload(b"frame-b"),
        DedupDecision::Changed {
            stage: CadenceStage::Active
        }
    );
}

#[tokio::test]
async fn dual_queue_drops_stale_media_prioritizes_control_and_clears_slot_atomically_on_wipe_and_revoke()
 {
    let queue = DualMediaQueue::new(ControlMediaSurface::Desktop);

    // Push 3 rapid binary frames into the 1-slot media buffer -> first 2 dropped, latest kept.
    assert!(queue.push_binary_frame(vec![1, 1, 1], 10, false));
    assert!(queue.push_binary_frame(vec![2, 2, 2], 10, false));
    assert!(queue.push_binary_frame(vec![3, 3, 3], 10, false));
    assert_eq!(queue.dropped_frames(), 2);
    assert!(queue.has_pending_media());

    // Push a high-priority control signal -> MUST drain BEFORE the media frame.
    assert!(queue.push_signal(ControlSignal::JsonText(r#"{"type":"ack"}"#.to_owned())));

    let first = queue.next_item().await.expect("control signal first");
    assert_eq!(
        first,
        OutboundMediaItem::Signal(ControlSignal::JsonText(r#"{"type":"ack"}"#.to_owned()))
    );

    let second = queue.next_item().await.expect("latest binary frame second");
    assert!(matches!(
        second,
        OutboundMediaItem::BinaryFrame { ref bytes, gate_generation: 10, .. } if bytes == &vec![3, 3, 3]
    ));

    // Queue a new pixel frame, then trigger PrivateWipe -> slot cleared atomically, PrivateWipe
    // delivered, and subsequent Unavailable refusal does NOT overwrite sticky undelivered PrivateWipe.
    assert!(queue.push_binary_frame(vec![9, 9, 9], 11, false));
    assert!(queue.has_pending_media());
    queue.push_private_wipe(ControlMediaSurface::Desktop, 5, 0);
    assert!(!queue.has_pending_media());
    queue.push_signal(ControlSignal::Unavailable {
        surface: ControlMediaSurface::Desktop,
        reason: "paused".to_owned(),
        seq: 6,
        cadence_stage: 0,
    });

    let wipe = queue.next_item().await.expect("private wipe");
    assert!(matches!(
        wipe,
        OutboundMediaItem::Signal(ControlSignal::PrivateWipe {
            surface: ControlMediaSurface::Desktop,
            ..
        })
    ));

    // Queue a frame then revoke -> slot cleared atomically and Revoked item yielded immediately.
    assert!(queue.push_binary_frame(vec![8, 8, 8], 12, false));
    assert!(queue.has_pending_media());
    queue.revoke("session_revoked");
    assert!(!queue.has_pending_media());
    assert!(queue.is_revoked());
    assert_eq!(
        queue.next_item().await,
        Some(OutboundMediaItem::Revoked {
            reason: "session_revoked".to_owned()
        })
    );
}

struct FakeCaptureSource {
    started: AtomicUsize,
    stopped: AtomicUsize,
    captures: AtomicU32,
    sample: Mutex<CapturedMediaSample>,
    captured_notify: Notify,
}

impl FakeCaptureSource {
    fn new(sample: CapturedMediaSample) -> Arc<Self> {
        Arc::new(Self {
            started: AtomicUsize::new(0),
            stopped: AtomicUsize::new(0),
            captures: AtomicU32::new(0),
            sample: Mutex::new(sample),
            captured_notify: Notify::new(),
        })
    }
}

#[async_trait]
impl ControlMediaCaptureSource for FakeCaptureSource {
    async fn capture(&self, _key: &ControlMediaStreamKey) -> CapturedMediaSample {
        self.captures.fetch_add(1, Ordering::AcqRel);
        let sample = self.sample.lock().await.clone();
        self.captured_notify.notify_waiters();
        sample
    }

    fn on_stream_started(&self, _key: &ControlMediaStreamKey) {
        self.started.fetch_add(1, Ordering::AcqRel);
    }

    fn on_stream_stopped(&self, _key: &ControlMediaStreamKey) {
        self.stopped.fetch_add(1, Ordering::AcqRel);
    }
}

#[tokio::test]
async fn subscriber_driven_zero_idle_capture_and_instant_revocation() {
    let source = FakeCaptureSource::new(CapturedMediaSample::Frame {
        codec: ControlMediaCodec::Jpeg,
        width: 320,
        height: 200,
        payload: vec![0xFF, 0xD8, 0x01, 0x02, 0xFF, 0xD9],
    });
    let hub = ControlMediaStreamHub::with_source(source.clone());

    // Zero subscribers -> zero active streams and zero captures.
    assert_eq!(hub.active_capture_streams(), 0);
    assert_eq!(source.started.load(Ordering::Acquire), 0);
    assert_eq!(source.captures.load(Ordering::Acquire), 0);

    let key = ControlMediaStreamKey::new(ControlMediaSurface::Desktop, "thr_1", "win_1");
    let sub = hub
        .subscribe(key.clone(), "sess_1")
        .expect("subscribe succeeds");
    assert_eq!(source.started.load(Ordering::Acquire), 1);

    // First captured frame arrives as a valid 17-byte-framed binary envelope.
    let item = sub.queue().next_item().await.expect("first binary frame");
    let OutboundMediaItem::BinaryFrame { bytes, .. } = item else {
        panic!("expected binary frame, got {item:?}");
    };
    let decoded = ControlMediaFrameEnvelope::decode(&bytes).expect("valid 17-byte envelope");
    assert_eq!(decoded.surface, ControlMediaSurface::Desktop);
    assert_eq!(decoded.width, 320);
    assert_eq!(decoded.height, 200);
    assert_eq!(decoded.seq, 1);

    // Takeover requires acquiring the lease first.
    assert_eq!(
        hub.authorize_takeover_input(&key, "sess_1"),
        Err("not_in_control")
    );
    let lease_gen = hub
        .acquire_takeover(&key, "sess_1")
        .expect("acquire takeover");
    assert_eq!(hub.authorize_takeover_input(&key, "sess_1"), Ok(lease_gen));
    assert_eq!(
        hub.authorize_takeover_input(&key, "other_sess"),
        Err("not_in_control")
    );

    // Revoking session atomically releases takeover, clears slot, yields Revoked, and fences
    // re-registration with the same session_id.
    assert!(hub.revoke_session("sess_1", "session_revoked"));
    assert_eq!(
        hub.authorize_takeover_input(&key, "sess_1"),
        Err("session_revoked")
    );
    assert_eq!(
        sub.queue().next_item().await,
        Some(OutboundMediaItem::Revoked {
            reason: "session_revoked".to_owned()
        })
    );
    assert!(hub.is_session_revoked("sess_1"));
    assert!(hub.subscribe(key.clone(), "sess_1").is_err());

    // Dropping the last subscriber immediately stops capture (zero-idle).
    drop(sub);
    assert_eq!(source.stopped.load(Ordering::Acquire), 1);
    let captures_at_stop = source.captures.load(Ordering::Acquire);
    tokio::task::yield_now().await;
    assert_eq!(hub.active_capture_streams(), 0);
    assert_eq!(source.captures.load(Ordering::Acquire), captures_at_stop);
}
