//! Inbound byte progress and the negotiated compression of one socket.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP};
use goat2_mobile_transport::pen::client::PenClientError;
use tokio::io::{AsyncWriteExt, DuplexStream};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::Role;

use super::lifecycle::run_active_ws_session;
use super::manager::SocketSlot;
use super::progress::{CountingIo, upgrade_counted};
use super::{
    PenCloseEvent, PenCompression, PenInboundProgress, PenListenerError, PenPathKind,
    PenSocketListener, PenTransportConfig, PenTransportManager,
};

struct Ignores;

impl PenSocketListener for Ignores {
    fn on_open(&self, _: String, _: u64, _: PenPathKind) -> Result<(), PenListenerError> {
        Ok(())
    }
    fn on_text_frame(&self, _: String, _: u64, _: String) -> Result<(), PenListenerError> {
        Ok(())
    }
    fn on_binary_frame(&self, _: String, _: u64, _: Vec<u8>) -> Result<(), PenListenerError> {
        Ok(())
    }
    fn on_close(&self, _: PenCloseEvent) -> Result<(), PenListenerError> {
        Ok(())
    }
}

fn manager() -> Arc<PenTransportManager> {
    PenTransportManager::new(PenTransportConfig::default()).expect("manager")
}

fn slot(manager: &PenTransportManager) -> Arc<SocketSlot> {
    manager.insert_test_active_slot_with_listener("s", false, Arc::new(Ignores))
}

/// The host's end of an open socket whose session runs. It takes raw bytes, so a test decides where a frame is cut.
async fn open(manager: &Arc<PenTransportManager>, slot: &Arc<SocketSlot>) -> DuplexStream {
    let (phone, host) = tokio::io::duplex(1024 * 1024);
    let io = CountingIo::new(phone, Arc::clone(&slot.inbound));
    let ws = WebSocketStream::from_raw_socket(io, Role::Client, None).await;
    tokio::spawn(run_active_ws_session(
        manager.debug_inner(),
        Arc::clone(slot),
        ws,
        None,
    ));
    host
}

/// An unmasked text frame, as a server sends it.
fn text_frame(text: &str) -> Vec<u8> {
    let mut frame = vec![0x81, 127];
    frame.extend_from_slice(&(text.len() as u64).to_be_bytes());
    frame.extend_from_slice(text.as_bytes());
    frame
}

async fn progress_when(
    manager: &PenTransportManager,
    is_reached: impl Fn(&PenInboundProgress) -> bool,
) -> PenInboundProgress {
    let reached = async {
        loop {
            let progress = manager.inbound_progress("s".into()).expect("open socket");
            if is_reached(&progress) {
                return progress;
            }
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), reached)
        .await
        .expect("the bytes were counted")
}

#[tokio::test]
async fn a_frame_shows_as_progress_before_it_is_complete() {
    let manager = manager();
    let slot = slot(&manager);
    let mut host = open(&manager, &slot).await;
    let start = manager.inbound_progress("s".into()).expect("open socket");
    assert_eq!((start.generation, start.bytes, start.frames), (1, 0, 0));

    let frame = text_frame(&"x".repeat(200_000));
    let (first, rest) = frame.split_at(50_000);
    host.write_all(first).await.expect("first part");
    let progress = progress_when(&manager, |p| p.bytes == 50_000).await;
    assert_eq!(progress.frames, 0, "the frame is still arriving");

    host.write_all(rest).await.expect("rest");
    let progress = progress_when(&manager, |p| p.frames == 1).await;
    assert_eq!(progress.bytes, frame.len() as u64);
    assert_eq!(manager.inbound_progress("other".into()), None);
}

#[tokio::test]
async fn idle_time_starts_again_with_every_byte() {
    let manager = manager();
    let slot = slot(&manager);
    let mut host = open(&manager, &slot).await;
    let idle = progress_when(&manager, |p| p.idle_ms >= 40).await;
    assert_eq!(
        idle.bytes, 0,
        "nothing arrived, so the time since the start counts"
    );
    host.write_all(&text_frame("hello")[..4])
        .await
        .expect("part");
    let progress = progress_when(&manager, |p| p.bytes == 4).await;
    assert!(progress.idle_ms < idle.idle_ms, "{progress:?}");
}

#[tokio::test]
async fn an_upgraded_socket_counts_the_upgrade_too() {
    let manager = manager();
    let slot = slot(&manager);
    let (phone, host) = tokio::io::duplex(64 * 1024);
    let second = Duration::from_secs(10);
    let (upgraded, accepted) = tokio::join!(
        upgrade_counted(phone, &slot, "node", "/ws", second),
        tokio_tungstenite::accept_async(host),
    );
    assert!(upgraded.is_ok() && accepted.is_ok());
    let progress = manager.inbound_progress("s".into()).expect("open socket");
    assert!(progress.bytes > 0, "{progress:?}");
}

#[tokio::test]
async fn an_upgrade_ends_with_its_time_limit_or_a_cancel() {
    let manager = manager();
    let slot = slot(&manager);
    let (phone, _host) = tokio::io::duplex(1024);
    let limit = Duration::from_millis(20);
    let ended = upgrade_counted(phone, &slot, "node", "/ws", limit).await;
    assert!(matches!(ended, Err(PenClientError::Timeout)));

    let (phone, _host) = tokio::io::duplex(1024);
    let ended = upgrade_counted(phone, &slot, "node", "//ws", limit).await;
    assert!(matches!(ended, Err(PenClientError::Transport(_))));

    slot.trigger_cancel();
    let (phone, _host) = tokio::io::duplex(1024);
    let limit = Duration::from_secs(600);
    let ended = upgrade_counted(phone, &slot, "node", "/ws", limit).await;
    assert!(matches!(ended, Err(PenClientError::Canceled)));
}

#[tokio::test]
async fn compression_is_what_the_host_granted() {
    let reply = |granted: &[&str]| {
        serde_json::json!({"type": "transport_negotiated", "reqId": "r", "granted": granted})
            .to_string()
    };
    let cases = [
        (vec![], PenCompression::Declined),
        (vec![CLIENT_WS_ZSTD_CAP], PenCompression::Granted),
        (
            vec![CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP],
            PenCompression::GrantedWithDictionary,
        ),
        // A reply with something nobody offered grants nothing.
        (
            vec![CLIENT_WS_ZSTD_CAP, "made.up/1"],
            PenCompression::Declined,
        ),
    ];
    // Android offers everything at once, iOS only the compression.
    for with_terminal in [true, false] {
        for (granted, expected) in &cases {
            let manager = manager();
            let slot = slot(&manager);
            let mut host = open(&manager, &slot).await;
            let compression = || manager.compression("s".into());
            assert_eq!(compression(), Some(PenCompression::NotOffered));
            if with_terminal {
                manager.offer_transport_capabilities("s".into(), "r".into(), true, false, true)
            } else {
                manager.offer_client_ws_zstd("s".into(), "r".into(), false)
            }
            .expect("offer");
            assert_eq!(compression(), Some(PenCompression::Offered));
            host.write_all(&text_frame(&reply(granted)))
                .await
                .expect("reply");
            progress_when(&manager, |p| p.frames == 1).await;
            // The frame is counted right before its grant is read.
            let settled = async {
                while compression() == Some(PenCompression::Offered) {
                    tokio::task::yield_now().await;
                }
            };
            tokio::time::timeout(Duration::from_secs(10), settled)
                .await
                .expect("the reply was read");
            assert_eq!(compression().as_ref(), Some(expected), "{granted:?}");
        }
    }
    assert_eq!(manager().compression("s".into()), None);
}

#[tokio::test]
async fn an_answer_nobody_can_read_grants_nothing() {
    for (with_zstd, expected) in [
        (true, PenCompression::Declined),
        (false, PenCompression::NotOffered),
    ] {
        let manager = manager();
        let slot = slot(&manager);
        let mut host = open(&manager, &slot).await;
        manager
            .offer_transport_capabilities("s".into(), "r".into(), with_zstd, false, true)
            .expect("offer");
        let reply = r#"{"type":"transport_negotiated","reqId":"r","granted":"client_ws.zstd/1"}"#;
        host.write_all(&text_frame(reply)).await.expect("reply");
        let is_settled = || slot.terminal_binary.lock().expect("lock").is_settled();
        let settled = async {
            while !is_settled() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), settled)
            .await
            .expect("the reply was read");
        assert_eq!(manager.compression("s".into()), Some(expected));
    }
}

#[tokio::test]
async fn an_offer_without_zstd_is_no_offer_of_compression() {
    let manager = manager();
    let _slot = slot(&manager);
    let offered = manager.offer_terminal_binary("s".into(), "r".into());
    offered.expect("offer");
    let compression = manager.compression("s".into());
    assert_eq!(compression, Some(PenCompression::NotOffered));
}
