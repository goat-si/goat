//! Phone capabilities and live-view admission.

use super::*;

/// Environment switch for paired-phone live view (`GOAT2_MOBILE_LIVE_VIEW`), read once per phone
/// router; see [MobileLiveView] for its values.
pub const MOBILE_LIVE_VIEW_ENV: &str = "GOAT2_MOBILE_LIVE_VIEW";

/// What a paired phone may do with live view on this host (Part 6A-4).
///
/// Watching and driving an agent's browser tab is on by default (owner 2026-12-16: the owner's
/// phone signs in and uses Gmail there too): frames are the owner's live browser frames
/// (`screen::live_frames`, the page as it is), paced and size-capped by `BrowserViewerAsk::clamped`
/// (<= 10 fps, <= 960 px, <= 256 KiB per frame), bounded per connection and host-wide
/// (`ws::MAX_PREVIEW_SUBS_PER_CONNECTION`, `ws::MAX_PREVIEW_SUBS_PER_HOST`), and need
/// `orchestration:read`; browser takeover and input need `orchestration:operate` and this host's
/// remote live access allowing control. Desktop (computer use) frames and takeover stay opt-in: they
/// show arbitrary desktop windows, and the CUA takeover slice is still landing
/// (docs/lanes/goat2_mobile_live_view.md S3+S4). URL navigation stays off for paired phones (Rule 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MobileLiveView {
    /// `GOAT2_MOBILE_LIVE_VIEW=0` (or false/no/off, or any value not listed here): nothing.
    Off,
    /// Unset (the default) or `browser`: browser tab frames, takeover and input; no desktop.
    BrowserView,
    /// `GOAT2_MOBILE_LIVE_VIEW=1` (or true/yes/on/full): browser and desktop frames plus takeover.
    Full,
}

impl MobileLiveView {
    /// Parses the switch value; unknown values fail closed to [MobileLiveView::Off].
    pub fn parse(raw: Option<&str>) -> Self {
        let Some(raw) = raw else {
            return Self::BrowserView;
        };
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "browser" => Self::BrowserView,
            "1" | "true" | "yes" | "on" | "full" => Self::Full,
            _ => Self::Off,
        }
    }

    /// The explicit test override: `true` is [MobileLiveView::Full], `false` is [MobileLiveView::Off].
    pub fn from_full(full: bool) -> Self {
        if full { Self::Full } else { Self::Off }
    }

    /// Hello capabilities this mode advertises.
    pub fn capabilities(self) -> &'static [&'static str] {
        match self {
            Self::Off => &[],
            Self::BrowserView => &["browser_preview_frames", "live_view_control"],
            Self::Full => &[
                "preview_frames",
                "browser_preview_frames",
                "live_view_control",
                "desktop_live_view_control",
            ],
        }
    }

    /// Whether this mode admits a live-view frame (other frames are not live view: true).
    pub fn admits(self, frame: &ClientFrame) -> bool {
        match frame {
            ClientFrame::SubscribePreviewFrames { surface, .. } => match self {
                Self::Full => true,
                Self::BrowserView => {
                    *surface == Some(goat2_contracts::PreviewFrameSurface::Browser)
                }
                Self::Off => false,
            },
            ClientFrame::LiveViewTakeControl { surface, .. }
            | ClientFrame::LiveViewReleaseControl { surface, .. }
            | ClientFrame::LiveViewInput { surface, .. } => {
                self == Self::Full
                    || (self == Self::BrowserView
                        && *surface == goat2_contracts::PreviewFrameSurface::Browser)
            }
            // Rule 6: paired phones never navigate browser live view by URL.
            ClientFrame::LiveViewNavigate { .. } => false,
            _ => true,
        }
    }

    /// Client-aware live-view admission: preserves paired-phone Rule 6 and view-only defaults,
    /// while admitting owner `account_verified` hosted-web sessions for browser live control and
    /// URL navigation (still subject to `live_access` and `orchestration:operate`).
    pub fn admits_for_client(self, frame: &ClientFrame, account_verified: bool) -> bool {
        if !account_verified {
            return self.admits(frame);
        }
        match frame {
            ClientFrame::LiveViewNavigate { .. } => self != Self::Off,
            ClientFrame::LiveViewTakeControl { surface, .. }
            | ClientFrame::LiveViewReleaseControl { surface, .. }
            | ClientFrame::LiveViewInput { surface, .. } => {
                self == Self::Full
                    || (self == Self::BrowserView
                        && *surface == goat2_contracts::PreviewFrameSurface::Browser)
            }
            _ => self.admits(frame),
        }
    }
}

/// Reads [MOBILE_LIVE_VIEW_ENV] once (callers store the result; see [PhoneApp]).
pub fn mobile_live_view_mode() -> MobileLiveView {
    MobileLiveView::parse(std::env::var(MOBILE_LIVE_VIEW_ENV).ok().as_deref())
}

/// Optional host HTTP/WS services mounted alongside `/ws` on the paired-phone router.
#[derive(Clone, Default)]
pub struct PhoneServices {
    pub assets: Option<Arc<AssetService>>,
    pub uploads: Option<Arc<AttachmentUploads>>,
    pub speech: Option<Arc<SpeechService>>,
    pub push_target:
        Option<Arc<dyn Fn() -> Option<goat2_contracts::PhonePushTarget> + Send + Sync>>,
    /// ART-UX: the artifact render and storage routes (`/api/artifacts/render/...`,
    /// `/api/artifacts/storage/...`), so the owner's hosted web reads a render it opened through the
    /// same Pen session; a render token and a bridge handle still gate every request.
    pub artifacts: Option<axum::Router>,
    /// Data directory for owner-paired mobile `/api/account/{status,logout,unbind,delete}` routes.
    pub account_data_dir: Option<std::path::PathBuf>,
    /// Optional prebuilt account router (tests injecting a mock Pen client).
    pub account_router: Option<axum::Router>,
    /// Optional shared registry for ephemeral QR-approved temporary web sessions.
    pub temp_web_sessions: Option<Arc<goat2_host_mesh::temp_web_sessions::TemporaryWebSessions>>,
}

/// This host's [MeshHello] carried inside [HostFrame::PhoneHello].
pub fn phone_mesh_hello() -> MeshHello {
    MeshHello {
        protocol_version: PHONE_PROTOCOL,
        min_protocol_version: PHONE_MIN_PROTOCOL,
        capabilities: Vec::new(),
        host_version: goat2_host_kit::build_info::version(),
    }
}

/// Builds [MeshHello] advertising the tunnel/media/command capabilities mounted on this phone router.
pub fn phone_mesh_hello_for(services: &PhoneServices) -> MeshHello {
    phone_mesh_hello_for_mode(services, mobile_live_view_mode())
}

/// Builds [MeshHello] with an explicit full/off live-view override (tests; `true` is
/// [MobileLiveView::Full]) without touching process-wide env vars.
pub fn phone_mesh_hello_for_live_view(
    services: &PhoneServices,
    mobile_live_view: bool,
) -> MeshHello {
    phone_mesh_hello_for_mode(services, MobileLiveView::from_full(mobile_live_view))
}

/// Builds [MeshHello] for an explicit [MobileLiveView] mode.
pub fn phone_mesh_hello_for_mode(services: &PhoneServices, live_view: MobileLiveView) -> MeshHello {
    let mut capabilities = vec![
        "secret_requests".to_owned(),
        "computer_use_stop".to_owned(),
        "host_memory".to_owned(),
        // Memory and Dreaming settings a paired phone may change (phone_policy.rs, #5921).
        PHONE_CAP_MEMORY_SETTINGS.to_owned(),
        "usage_ledger".to_owned(),
        // Bot chat tabs (#4246): bot_chat_tab and BotProfile.chatTabs (host_status.botChatTabs).
        "bot_chat_tabs".to_owned(),
        crate::ws::peer::MESH_CAP_EFFECTIVE_CWD.to_owned(),
    ];
    if services.assets.is_some() || services.uploads.is_some() || services.speech.is_some() {
        capabilities.push("http_tunnel".to_owned());
    }
    if services.assets.is_some() && services.uploads.is_some() {
        capabilities.push("attachments".to_owned());
    }
    if services
        .speech
        .as_ref()
        .is_some_and(|speech| speech.is_backend_attached())
    {
        capabilities.push("speech".to_owned());
    }
    capabilities.extend(live_view.capabilities().iter().map(|cap| (*cap).to_owned()));
    MeshHello {
        protocol_version: PHONE_PROTOCOL,
        min_protocol_version: PHONE_MIN_PROTOCOL,
        capabilities,
        host_version: goat2_host_kit::build_info::version(),
    }
}

/// The phone capability of a host whose phone policy accepts the person's memory and Dreaming settings
/// (memory on/off, retention, L1 approval, automatic Dreaming, Dreaming provider consent) from a
/// paired phone holding `settings:write`. An older host refuses them, so the phone shows them read-only.
pub const PHONE_CAP_MEMORY_SETTINGS: &str = "host_memory_settings";

/// The phone capability of a host that serves the `slack_channel` command's phone-safe ops
/// ([slack_channel_policy]).
pub const PHONE_CAP_SLACK_CHANNEL: &str = "slack_channel";

/// [phone_mesh_hello_for] plus push/1 when this host serves it (lane goat2_perf_host_push: `set_push`
/// and `subscribe_cards.options`), and `slack_channel` when it serves Slack.
pub fn phone_hello_for(services: &PhoneServices, push: bool, slack_channel: bool) -> MeshHello {
    phone_hello_for_live_view(services, push, slack_channel, mobile_live_view_mode())
}

pub(super) fn phone_hello_for_live_view(
    services: &PhoneServices,
    push: bool,
    slack_channel: bool,
    live_view: MobileLiveView,
) -> MeshHello {
    let mut hello = phone_mesh_hello_for_mode(services, live_view);
    if push {
        hello
            .capabilities
            .push(goat2_contracts::PUSH_CAPABILITY.to_owned());
    }
    if slack_channel {
        hello.capabilities.push(PHONE_CAP_SLACK_CHANNEL.to_owned());
    }
    hello
}
