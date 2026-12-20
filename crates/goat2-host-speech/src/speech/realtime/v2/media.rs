//! Live v2 media backend dispatch (`CodexWebrtc`, `OpenaiWebrtc`, `GeminiPcm`, `XaiPcm`, `LocalStt`).
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    LiveV2Code as Code, LiveV2Features, LiveV2Format, LiveV2Id as Id, LiveV2Media, LiveV2Offer,
    LiveV2Start, LiveVoiceByokHandshake, LiveVoiceByokProvider,
};
use goat2_engine_codex::realtime::{
    CodexRealtimeBridge, CodexRealtimeStartRequest, DEFAULT_SDP_HANDSHAKE_TIMEOUT,
    RealtimeNotification, ThreadRealtimeInitialItem,
};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::timeout;

use super::super::{
    BRIDGE_STOP_TIMEOUT, COORDINATOR_CONTEXT_PROMPT,
    byok::ByokSessionRequest,
    gemini, grok_realtime,
    ws::{self, LocalEvent},
};
use super::{MEDIA_QUEUE, Rx, startup::text};
use crate::speech::live_action::LiveResult;
use crate::speech::{SpeechService, SpeechSessionConfig};

#[derive(Default)]
pub(super) struct Media {
    pub(super) pcm: Option<mpsc::Sender<Vec<u8>>>,
    pub(super) codex: Rx<RealtimeNotification>,
    pub(super) bridge: Option<Arc<CodexRealtimeBridge>>,
    pub(super) gemini: Rx<gemini::Event>,
    pub(super) commands: Option<mpsc::Sender<gemini::Command>>,
    pub(super) local: Rx<LocalEvent>,
    pub(super) workers: JoinSet<LiveResult<()>>,
}

impl Media {
    pub(super) async fn open(
        &mut self,
        service: Arc<SpeechService>,
        req: &LiveV2Start,
        session: &Id,
        features: &LiveV2Features,
        initial_items: Vec<ThreadRealtimeInitialItem>,
        stop: watch::Receiver<bool>,
    ) -> LiveResult<LiveV2Media> {
        let manager = service.live_voice();
        match &req.media {
            LiveV2Offer::CodexWebrtc { offer } => {
                let starter = manager
                    .codex_starter
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let started = starter
                    .start(CodexRealtimeStartRequest {
                        sdp_offer: offer.as_str().to_owned(),
                        voice: text(&req.voice),
                        model: text(&req.model),
                        prompt: Some(COORDINATOR_CONTEXT_PROMPT.to_owned()),
                        voice_session_id: session.as_str().to_owned(),
                        initial_items,
                        client_version: env!("CARGO_PKG_VERSION").to_owned(),
                        sdp_timeout: DEFAULT_SDP_HANDSHAKE_TIMEOUT,
                    })
                    .await
                    .map_err(|_| Code::ProviderError)?;
                self.bridge = started.bridge.map(Arc::new);
                self.codex = started.events;
                Ok(LiveV2Media::CodexWebrtc {
                    answer: goat2_contracts::LiveV2Sdp::new(started.sdp_answer)
                        .ok_or(Code::ProviderError)?,
                })
            }
            LiveV2Offer::OpenaiWebrtc { offer } => {
                let broker = manager
                    .byok_broker
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let live_settings = service.settings().live_voice;
                let voice =
                    text(&req.voice).or_else(|| live_settings.voices.get("openai").cloned());
                let LiveVoiceByokHandshake::WebrtcSdp { sdp_answer } = broker
                    .negotiate(ByokSessionRequest {
                        provider: LiveVoiceByokProvider::Openai,
                        initial_items,
                        model: text(&req.model),
                        voice,
                        sdp_offer: Some(offer.as_str().to_owned()),
                    })
                    .await
                    .map_err(|_| Code::ProviderError)?;
                Ok(LiveV2Media::OpenaiWebrtc {
                    answer: goat2_contracts::LiveV2Sdp::new(sdp_answer)
                        .ok_or(Code::ProviderError)?,
                })
            }
            LiveV2Offer::GeminiPcm { .. } => {
                let live_settings = service.settings().live_voice;
                let model_override = live_settings.models.get("gemini").map(String::as_str);
                let saved_voice = live_settings.voices.get("gemini").map(String::as_str);
                let live = gemini::connect(
                    service.data_dir(),
                    model_override,
                    saved_voice,
                    req,
                    !features.work_scopes.is_empty(),
                    &initial_items,
                )
                .await?;
                let (tx, rx) = mpsc::channel(MEDIA_QUEUE);
                let (commands, cmd_rx) = mpsc::channel(16);
                let (events, ev_rx) = mpsc::channel(MEDIA_QUEUE);
                self.pcm = Some(tx);
                self.commands = Some(commands);
                self.gemini = Some(ev_rx);
                self.workers.spawn(live.run(rx, cmd_rx, events));
                Ok(LiveV2Media::GeminiPcm {
                    format: LiveV2Format::Pcm16,
                    sample_rate_hz: 24000.try_into().map_err(|_| Code::InvalidFrame)?,
                })
            }
            LiveV2Offer::XaiPcm { .. } => {
                let live_settings = service.settings().live_voice;
                let saved_voice = live_settings.voices.get("xai").map(String::as_str);
                let live = grok_realtime::connect(
                    service.data_dir(),
                    saved_voice,
                    req,
                    !features.work_scopes.is_empty(),
                    &initial_items,
                )
                .await?;
                let (tx, rx) = mpsc::channel(MEDIA_QUEUE);
                let (commands, cmd_rx) = mpsc::channel(16);
                let (events, ev_rx) = mpsc::channel(MEDIA_QUEUE);
                self.pcm = Some(tx);
                self.commands = Some(commands);
                self.gemini = Some(ev_rx);
                self.workers.spawn(live.run(rx, cmd_rx, events));
                Ok(LiveV2Media::XaiPcm {
                    format: LiveV2Format::Pcm16,
                    sample_rate_hz: 24000.try_into().map_err(|_| Code::InvalidFrame)?,
                })
            }
            LiveV2Offer::LocalStt {
                format,
                sample_rate_hz,
            } => {
                let config = SpeechSessionConfig {
                    sample_rate_hz: sample_rate_hz.get(),
                    locale: text(&req.locale),
                };
                let (tx, rx) = mpsc::channel(MEDIA_QUEUE);
                let (events, ev_rx) = mpsc::channel(MEDIA_QUEUE);
                self.pcm = Some(tx);
                self.local = Some(ev_rx);
                let guard = service
                    .try_begin_backend_op()
                    .map_err(|_| Code::TransportUnavailable)?;
                let sid = session.as_str().to_owned();
                self.workers.spawn(async move {
                    let _guard = guard;
                    ws::local_v2(service, sid, config, rx, events, stop).await
                });
                Ok(LiveV2Media::LocalStt {
                    format: *format,
                    sample_rate_hz: *sample_rate_hz,
                })
            }
        }
    }

    pub(super) async fn shutdown(&mut self) {
        self.pcm.take();
        self.commands.take();
        if self.local.is_none() {
            self.workers.abort_all();
        }
        let _ = timeout(Duration::from_secs(2), async {
            while self.workers.join_next().await.is_some() {}
        })
        .await;
        if let Some(bridge) = self.bridge.take().and_then(Arc::into_inner) {
            let _ = timeout(BRIDGE_STOP_TIMEOUT, bridge.stop()).await;
        }
    }
}
