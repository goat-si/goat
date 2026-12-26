//! Phone capabilities and live-view admission.

use super::*;

/// Environment switch for paired-phone live view (`GOAT2_MOBILE_LIVE_VIEW`), read once per phone
/// router; see [MobileLiveView] for its values.
pub const MOBILE_LIVE_VIEW_ENV: &str = "GOAT2_MOBILE_LIVE_VIEW";

/// What a paired phone may do with live view on this host (Part 6A-4).
///
/// A paired phone is the owner's own device (owner mandate 2026-12-16: the person sees and
/// controls everything on every surface), so by default it watches and takes over both the
/// agent's browser tabs and its desktop (computer use) windows, sends input and navigates browser
/// live view by URL, exactly like the owner's account-verified hosted web. Frames stay paced and
/// size-capped (`BrowserViewerAsk::clamped`, `ViewerAsk::clamped`) and bounded per connection and
/// host-wide (`ws::MAX_PREVIEW_SUBS_PER_CONNECTION`, `ws::MAX_PREVIEW_SUBS_PER_HOST`); watching
/// needs `orchestration:read`, takeover, input and navigation need `orchestration:operate`
/// (`phone_policy`), and every request still passes the host's `remoteLiveAccess` setting
/// (`live_access::admit` in `connection/dispatch.rs`), so the person at the machine can make
/// phones view-only or cut them off per surface. This switch only narrows that default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MobileLiveView {
    /// `GOAT2_MOBILE_LIVE_VIEW=0` (or false/no/off, or any value not listed here): nothing.
    Off,
    /// `GOAT2_MOBILE_LIVE_VIEW=browser`: browser tab frames, browser takeover/input and URL
    /// navigation; no desktop (computer use) frames or control.
    BrowserView,
    /// Unset (the default), empty, or `1`/`true`/`yes`/`on`/`full`: browser and desktop frames,
    /// takeover, input and browser navigation.
    Full,
}

impl MobileLiveView {
    /// Parses the switch value: unset or empty is [MobileLiveView::Full]; unknown values fail
    /// closed to [MobileLiveView::Off].
    pub fn parse(raw: Option<&str>) -> Self {
        let Some(raw) = raw else {
            return Self::Full;
        };
        match raw.trim().to_ascii_lowercase().as_str() {
            "browser" => Self::BrowserView,
            "" | "1" | "true" | "yes" | "on" | "full" => Self::Full,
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

    /// Whether this mode admits a live-view frame (other frames are not live view: true). Paired
    /// phones and the owner's hosted web get the same answer; scopes and `remoteLiveAccess` are
    /// checked after this.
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
            // Browser live view navigation by URL (browser surface only).
            // Browser live view navigation by URL and closing a browser tab (browser surface only).
            ClientFrame::LiveViewNavigate { .. } | ClientFrame::LiveViewCloseTab { .. } => {
                self != Self::Off
            }
            _ => true,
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
    /// Loopback HTTP port of this running host (verified via [super::live_host_bound_port] or
    /// injected in tests). Used for phone Connectors OAuth redirect URI resolution and scoped
    /// phone device preview proxying; never exposes `HttpGuard` or CORS onto the phone router.
    pub host_bound_port: Option<u16>,
    /// The device service that Android companion apps connect to over this router.
    pub devices: Option<Arc<goat2_host_device::DeviceService>>,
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
        // Model picker stars a paired phone may save (update_settings.setModelFavorites, #6330).
        PHONE_CAP_MODEL_FAVORITES.to_owned(),
        "usage_ledger".to_owned(),
        // Bot chat tabs (#4246): bot_chat_tab and BotProfile.chatTabs (host_status.botChatTabs).
        "bot_chat_tabs".to_owned(),
        goat2_contracts::QUOTED_REPLY_CAPABILITY.to_owned(),
        // An owner phone's model change of a Pool-mapped bot on the Hub, relayed by this host.
        PHONE_CAP_HUB_BOT_MODEL.to_owned(),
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
    capabilities.extend(project_move_capability(crate::ws::peer::MESH_CAPABILITIES));
    MeshHello {
        protocol_version: PHONE_PROTOCOL,
        min_protocol_version: PHONE_MIN_PROTOCOL,
        capabilities,
        host_version: goat2_host_kit::build_info::version(),
    }
}

/// Tells phones that this host moves threads to projects (`set_thread_project`, #7315) exactly when it tells other
/// machines so.
pub(super) fn project_move_capability(mesh: &[&str]) -> Option<String> {
    mesh.iter()
        .find(|cap| **cap == PHONE_CAP_PROJECT_MOVE)
        .map(|cap| (*cap).to_owned())
}

pub(super) const PHONE_CAP_PROJECT_MOVE: &str = "ui_thread_control.set_project/1";

/// The phone capability of a host whose phone policy accepts the person's memory and Dreaming settings
/// (memory on/off, retention, L1 approval, automatic Dreaming, Dreaming provider consent) from a
/// paired phone holding `settings:write`. An older host refuses them, so the phone shows them read-only.
pub const PHONE_CAP_MEMORY_SETTINGS: &str = "host_memory_settings";

/// The phone capability of a host that keeps model picker stars (`HostSettings.modelFavorites`) and
/// takes `update_settings.setModelFavorites` from a paired phone holding `settings:write` (#6330). The
/// settings feed leaves an empty list out, so this is how a phone tells such a host from an older one.
pub const PHONE_CAP_MODEL_FAVORITES: &str = "model_favorites";

/// The phone capability of a host that relays a paired owner phone's model change of a
/// Pool-mapped bot to the Hub (`update_bot` with `machine` and `expectedPoolOwner`,
/// phone_roster.rs). An older host refuses it, so the phone keeps the Hub bot's model read-only.
pub const PHONE_CAP_HUB_BOT_MODEL: &str = "hub_bot_model";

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
    hello
        .capabilities
        .push(goat2_contracts::LAUNCH_PAGES_CAPABILITY.to_owned());
    hello
        .capabilities
        .push(goat2_contracts::CROSS_MACHINE_LAUNCH_PAGES_CAPABILITY.to_owned());
    hello
        .capabilities
        .push(goat2_contracts::DESCENDANT_PAGES_CAPABILITY.to_owned());
    hello
        .capabilities
        .push(goat2_contracts::FLEET_THREAD_PAGES_CAPABILITY.to_owned());
    hello
        .capabilities
        .push(goat2_contracts::ARCHIVED_PAGES_CAPABILITY.to_owned());
    hello
        .capabilities
        .push(goat2_contracts::ZERO_IDLE_BOOTSTRAP_CAPABILITY.to_owned());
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
