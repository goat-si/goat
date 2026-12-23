//! What a Connect Apps screen draws. Every value is a code, an ID, a count or a name the host sent. Each app
//! translates the codes itself, so nothing here is display text.

use std::collections::BTreeMap;

use serde::Serialize;

/// The one state a person sees for an app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectAppState {
    NotConnected,
    Connecting,
    Connected,
    NeedsReauth,
    Failed,
    Cancelled,
    PendingApproval,
    NeedsReconsent,
}

/// Why an app is in its state, where the state alone does not say it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectAppStateReason {
    /// In the catalog, and not on the computer.
    NotInstalled,
    /// Installed, and nobody has signed in yet.
    SignInRequired,
    /// Was signed in before.
    SignedOut,
    SessionExpired,
    /// A person switched the app off.
    TurnedOff,
    /// A person declined the install.
    InstallDeclined,
    /// Installed, needs no sign-in, and the host has not verified it yet.
    NotVerified,
    Stopped,
    ChannelNotConnected,
    Installing,
    SigningIn,
    Verifying,
    /// The host's check after sign-in failed.
    CheckFailed,
    Refused,
    Unreachable,
    InstallFailed,
    /// The app reported a failed sign-in.
    SignInFailed,
    /// The provider has not approved GOAT yet, so the app cannot be connected.
    NeedsProviderApproval,
    /// GOAT has not released this app yet.
    NotReleased,
    /// A host state this version does not know.
    Unknown,
}

/// Something that works right now. The order in an item is the order of importance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectAppAction {
    /// Install, then sign in.
    Connect,
    /// Install an app that needs no sign-in.
    Install,
    /// Explain that the app is added on the computer. There is no phone route.
    AddOnComputer,
    /// Save the person's own OAuth client, install when `install_first` says so, then sign in.
    SetUpClient,
    /// Replace the saved OAuth client ID (`client_change`), install when it says so, then sign in.
    ChangeClient,
    /// Start a sign-in. Pass the ID of the account that needs it, or of the default account when none does. Without an ID
    /// the host signs in an account named `default`.
    SignIn,
    /// Finish a running sign-in with the address the browser ended on.
    PasteCallback,
    /// Sign out. Pass an account ID, or every account is signed out.
    SignOut,
    Enable,
    Disable,
    /// Approve or decline the waiting install (`approval`).
    ReviewApproval,
    /// Accept the changed tools (`reconsent_surface_hash`).
    ReviewConsent,
    Remove,
    /// Explain that the computer is where this is fixed. There is no phone route.
    ManageOnComputer,
    /// Open the page of this channel.
    OpenChannel,
    OpenSourceControl,
}

/// Topic of an app. `Other` holds apps whose topic is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectAppCategory {
    Productivity,
    Communication,
    Developer,
    Design,
    Device,
    Other,
}

impl ConnectAppCategory {
    /// Every category in the order screens show them.
    pub const ALL: [Self; 6] = [
        Self::Productivity,
        Self::Communication,
        Self::Developer,
        Self::Design,
        Self::Device,
        Self::Other,
    ];

    /// The wire code, also used by search.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Productivity => "productivity",
            Self::Communication => "communication",
            Self::Developer => "developer",
            Self::Design => "design",
            Self::Device => "device",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectAppKind {
    /// From the host's catalog.
    CatalogApp,
    /// Added by a person or a bot, outside the catalog.
    CustomApp,
    /// Slack, Discord, Telegram, GitHub.
    Channel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectAppSetupKind {
    /// Sign-in works only after a person enters their own OAuth client ID.
    NeedsClientSetup,
    /// A client ID is saved and can be replaced.
    ChangeClient,
}

/// What a person has to agree to before Google Workspace data may go to an AI model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GoogleAiTransferPolicy {
    /// Not a Google Workspace app.
    None,
    /// Personal plan: confirm that training is off, and consent. Also the rule when the plan is not known.
    PersonalPlanConfirm,
    /// Google data is blocked, on the free Gemini API or for another reason. The host enforces it. Every policy that ends
    /// in `_blocked` and that this version does not know reads as this one.
    FreeGeminiBlocked,
    /// Commercial plan or API without training: consent.
    CommercialOrApiConfirm,
    /// A model on the computer. Nothing is sent out.
    LocalOnly,
}

/// What a consent is bound to. When any part changes, the person is asked again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoogleAiTransferFingerprint {
    /// The host's own value, which its consent and attestation routes ask for.
    pub host_fingerprint: Option<String>,
    pub provider_id: Option<String>,
    /// An opaque digest. Never show it.
    pub account_id: Option<String>,
    pub plan_tier: Option<String>,
}

/// The Google consent rule for one AI provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoogleAiTransferState {
    pub policy: GoogleAiTransferPolicy,
    /// `None` when the host names no plan. Then ask every time.
    pub fingerprint: Option<GoogleAiTransferFingerprint>,
    /// `providerInstanceId` for the host's paid key route.
    pub provider_instance_id: Option<String>,
    /// The host's code for its choice, such as `unknown_provider_or_plan`.
    pub reason: Option<String>,
    /// Offer the paid key statement. Only ever true while the policy is `FreeGeminiBlocked`.
    pub can_attest_paid_gemini_key: bool,
    /// The host has the statement. The policy alone decides what is allowed.
    pub paid_gemini_key_attested: bool,
}

/// The person's own OAuth client: what to enter, and where it goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectAppSetup {
    pub kind: ConnectAppSetupKind,
    /// `google` for Google Workspace apps.
    pub provider: Option<&'static str>,
    /// Slot names for `POST /api/connectors/vault-secret`.
    pub required_secret_slots: Vec<&'static str>,
    pub optional_secret_slots: Vec<&'static str>,
    /// The app has to be installed before sign-in.
    pub install_first: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectAppAccount {
    pub id: String,
    /// `None` when the host only repeats the account ID.
    pub label: Option<String>,
    /// The email address the account is signed in with. `None` when the host does not send one.
    pub display_email: Option<String>,
    pub is_default: bool,
    /// This account is signed out. [ConnectAppItem::needs_reauth] says what that means for the app.
    pub needs_sign_in: bool,
}

/// The waiting install a person can decide on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectAppApproval {
    pub approval_id: String,
    pub approval_hash: String,
    /// The host refuses a decision after this time.
    pub expires_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectAppItem {
    /// `app:<connector ID>` or `channel:<platform>`. It stays the same when an app is installed.
    pub key: String,
    pub id: String,
    pub kind: ConnectAppKind,
    pub display_name: String,
    pub preset_id: Option<String>,
    pub channel_platform: Option<String>,
    pub category: ConnectAppCategory,
    pub capabilities: Vec<&'static str>,
    pub featured: bool,
    pub macos_only: bool,
    /// GOAT's own approved OAuth client signs this app in, so a person enters nothing.
    pub managed_oauth_client: bool,
    /// On the computer. For a channel, connected.
    pub installed: bool,
    pub enabled: bool,
    pub state: ConnectAppState,
    pub state_reason: Option<ConnectAppStateReason>,
    /// A person has to sign in or consent again. Counted in `needs_reauth_count`. Also true for an app
    /// with one signed-out account, which keeps its state: a working app stays `Connected` and counts as connected, because its
    /// other accounts still work. `signedOutAccountRule` in the shared fixture has every case.
    pub needs_reauth: bool,
    pub allowed_actions: Vec<ConnectAppAction>,
    /// Set while sign-in cannot start without it.
    pub setup: Option<ConnectAppSetup>,
    /// Set together with `ChangeClient`.
    pub client_change: Option<ConnectAppSetup>,
    /// A person has to agree that data goes from Google to an AI model before the Google sign-in starts. True for every
    /// Google Workspace app, in every state.
    pub requires_google_ai_transfer_consent: bool,
    pub google_ai_transfer_policy: GoogleAiTransferPolicy,
    /// The next fields are the parts of [GoogleAiTransferState] for this app.
    pub google_ai_transfer_fingerprint: Option<GoogleAiTransferFingerprint>,
    pub google_ai_transfer_provider_instance_id: Option<String>,
    pub google_ai_transfer_reason: Option<String>,
    pub can_attest_paid_gemini_key: bool,
    pub paid_gemini_key_attested: bool,
    pub accounts: Vec<ConnectAppAccount>,
    pub approval: Option<ConnectAppApproval>,
    /// `expectedSurfaceHash` for `ReviewConsent`.
    pub reconsent_surface_hash: Option<String>,
    /// Tools to show before `ReviewConsent`, when the host lists them.
    pub review_tools: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectAppsStatus {
    Ready,
    /// The computer answered and has no apps to show.
    Empty,
    /// The computer cannot be reached. Items are the last known ones and offer no action.
    Offline,
    /// No snapshot has arrived yet.
    NotLoaded,
}

/// Why `items` is empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectAppsEmptyReason {
    NoApps,
    NoConnectedApps,
    NoMatches,
    Offline,
    NotLoaded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectAppsView {
    #[default]
    All,
    /// Only what `connected_count` counts.
    Connected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectAppsSectionKind {
    Recommended,
    Featured,
    Category,
    /// One flat list, for a search, a chosen category or the connected view.
    Results,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectAppsSection {
    pub kind: ConnectAppsSectionKind,
    pub category: Option<ConnectAppCategory>,
    /// Keys into `items`. A recommended or featured app is also in its category.
    pub item_keys: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectAppsCategoryCount {
    pub category: ConnectAppCategory,
    pub count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectAppsMachine {
    pub machine_id: Option<String>,
    /// False when the host does not say so.
    pub phone_can_install_catalog: bool,
}

/// The Connect Apps view model for one computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectAppsProjection {
    pub machine: ConnectAppsMachine,
    pub status: ConnectAppsStatus,
    pub empty_reason: Option<ConnectAppsEmptyReason>,
    pub view: ConnectAppsView,
    pub category: Option<ConnectAppCategory>,
    /// The search text that was applied, with extra spaces removed.
    pub search: String,
    /// Connected and healthy connectors plus connected channels, whatever the filter shows.
    pub connected_count: usize,
    /// Apps that need a person to sign in or consent again, whatever the filter shows.
    pub needs_reauth_count: usize,
    pub show_reauth_dot: bool,
    /// Categories with at least one app in this view, before search.
    pub categories: Vec<ConnectAppsCategoryCount>,
    pub sections: Vec<ConnectAppsSection>,
    pub items: Vec<ConnectAppItem>,
    /// The rule for the bot in the query, or for the computer.
    pub google_ai_transfer: GoogleAiTransferState,
    /// The rule of every bot the host lists, by bot ID, whatever bot the query names.
    pub google_ai_transfer_per_bot: BTreeMap<String, GoogleAiTransferState>,
    /// The rule for a bot that is not in that map: the one of the computer, or a stricter one when the bot rules cannot be
    /// read. It does not look at the provider of the bot. A client that knows the provider also applies the rule in
    /// `google_ai_transfer_per_provider`, and the stricter of the two counts.
    pub google_ai_transfer_unlisted_bot: GoogleAiTransferState,
    /// Rules of other providers by the host's key, such as `live-voice:openai`.
    pub google_ai_transfer_per_provider: BTreeMap<String, GoogleAiTransferState>,
    /// The rule for a provider that is not in that map.
    pub google_ai_transfer_unlisted_provider: GoogleAiTransferState,
    /// Records left out because they have no usable ID.
    pub skipped_record_count: usize,
}
