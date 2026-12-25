package si.goat.mobile.features.settings.bot.connectapps

import si.goat.mobile.features.settings.SettingsConnectorApproval
import si.goat.mobile.features.settings.bot.ConnectorAccount
import si.goat.mobile.features.settings.bot.ConnectorAuthMode

/** What an app is for. The computer names it with [wire]; the chips show only topics that have an app. */
enum class ConnectAppTopic(val wire: String) {
    PRODUCTIVITY("productivity"),
    COMMUNICATION("communication"),
    DEVELOPER("developer"),
    DESIGN("design"),
    DEVICE("device"),
    ;

    companion object {
        fun of(wire: String?): ConnectAppTopic? = entries.firstOrNull { it.wire == wire?.trim()?.lowercase() }
    }
}

/** An app the computer knows about, installed or not (goat2-contracts connector.rs StarterCatalogEntry). */
internal data class CatalogApp(
    val id: String,
    val name: String,
    val description: String = "",
    val authMode: ConnectorAuthMode = ConnectorAuthMode.UNKNOWN,
    val ready: Boolean = true,
    val macOnly: Boolean = false,
    val channelPlatform: String? = null,
    val topic: ConnectAppTopic? = null,
    /** Null when the computer is older than the field. */
    val featured: Boolean? = null,
    /** True once the computer signs in with GOAT's own client, so nobody has to bring one. */
    val managedClient: Boolean = false,
    val googleWorkspace: Boolean = false,
    /** The app cannot be connected by anyone yet: its provider has not approved GOAT, or it is not released. */
    val unavailable: Boolean = false,
)

/** An app that is set up on the computer (connector.rs ConnectorManifestRecord). */
internal data class InstalledApp(
    val id: String,
    val presetId: String? = null,
    val name: String = id,
    val enabled: Boolean = true,
    val setupState: String = "",
    val health: String = "",
    val healthDetail: String? = null,
    val oauth: Boolean = false,
    /** True for a server on Google's own address too, whoever added it. */
    val googleWorkspace: Boolean = false,
    val surfaceHash: String = "",
    val accounts: List<ConnectorAccount> = emptyList(),
    /** [ConnectAppsCore.needsReauth], [ConnectAppsCore.isSignedOut] and [ConnectAppsCore.hasFailed]. */
    val needsReauth: Boolean = false,
    val signedOut: Boolean = false,
    val failed: Boolean = false,
)

internal data class AppChannel(val platform: String, val name: String, val connected: Boolean)

/**
 * This app shows, before a Google app is disconnected, what the computer will delete and that it cannot be undone. False until that sheet
 * exists: an install without it keeps Google apps shut, also for a newer computer that sends everything else. Turn it on with the sheet.
 */
internal const val GOOGLE_DISCONNECT_PURGE_CONFIRMATION_UI_IMPLEMENTED = false

/** Everything about apps one computer sent in one answer. */
internal data class ConnectAppsInput(
    val catalog: List<CatalogApp> = emptyList(),
    val installed: List<InstalledApp> = emptyList(),
    val channels: List<AppChannel> = emptyList(),
    val approvals: List<SettingsConnectorApproval> = emptyList(),
    /** Null when the computer is older than the field. */
    val recommendedIds: List<String>? = null,
    /** False on every computer that does not say otherwise: an app that is not installed is then added there. */
    val phoneCanInstallCatalog: Boolean = false,
    /** What a connector asks to be allowed, by connector. */
    val reviewTools: Map<String, List<String>> = emptyMap(),
    /** Connectors that already have the person's own sign-in client. */
    val ownClientIds: Set<String> = emptySet(),
    val aiTransfer: HostAiTransfer? = null,
    val aiTransferPerBot: Map<String, HostAiTransfer> = emptyMap(),
    val aiTransferUnlistedBot: HostAiTransfer? = null,
    /** By provider entry, voice and background ones included. */
    val aiTransferPerProvider: Map<String, HostAiTransfer> = emptyMap(),
    /** The computer deletes what it kept of a Google app when the person disconnects it. False on every computer that does not say so. */
    val googleDisconnectPurgeSupported: Boolean = false,
    /** What this app can do, never read from the computer's answer. Tests set it to reach the open gate. */
    val googleDisconnectPurgeConfirmationUIImplemented: Boolean = GOOGLE_DISCONNECT_PURGE_CONFIRMATION_UI_IMPLEMENTED,
) {
    /**
     * The release gate: a new Google connection needs a consent that the computer can tie to one AI, a disconnect that deletes the data,
     * and a sheet in this app that says so first. Until all three are there, nothing here starts one.
     */
    val googleConnectionsOpen: Boolean
        get() = googleDisconnectPurgeConfirmationUIImplemented && googleDisconnectPurgeSupported && aiTransfer?.fingerprint != null

    /** This app has no sheet for Google apps yet, so it does not offer the ones nobody uses. */
    val googleAppsUnreleased: Boolean get() = !googleDisconnectPurgeConfirmationUIImplemented

    /** Leaving a Google app deletes data that cannot be brought back, and this app has no sheet that says so. The computer has to do it. */
    val googleDisconnectNeedsComputer: Boolean get() = googleDisconnectPurgeSupported && !googleDisconnectPurgeConfirmationUIImplemented
}

/** What only this phone knows, by app id: a sign-in it started and how the last one ended. */
internal data class ConnectAppsLocal(
    val connecting: Set<String> = emptySet(),
    val failed: Set<String> = emptySet(),
    val cancelled: Set<String> = emptySet(),
    /** Connected Google apps whose AI provider, account or plan is no longer the one the person agreed to. */
    val reconfirm: Set<String> = emptySet(),
    /** The ruling for the bot in use has no fingerprint of its own, so a yes could not be kept and [ConnectAppsInput.googleConnectionsOpen] is not enough. */
    val googleRulingMissing: Boolean = false,
)

enum class ConnectAppState {
    NOT_CONNECTED,
    CONNECTING,
    CONNECTED,
    SIGN_IN_AGAIN,
    FAILED,
    CANCELLED,
    PENDING_APPROVAL,
    NEEDS_RECONSENT,
}

/** The one thing a person can do next. [ADD_ON_COMPUTER], [UNAVAILABLE], [CONNECTING] and [MANAGE] are said, never pressed. */
enum class ConnectAppAction(val pressable: Boolean) {
    CONNECT(true),
    SIGN_IN(true),

    /** A sign-in that needs the person's own client first. */
    SET_UP(true),
    CONNECTING(false),
    MANAGE(false),
    SIGN_IN_AGAIN(true),
    RETRY(true),
    REVIEW(true),
    ADD_ON_COMPUTER(false),
    UNAVAILABLE(false),
}

/** How signing in starts. [GUIDED_CLIENT] turns into [ONE_TAP] as soon as the computer has a client of GOAT's own. */
enum class ConnectSignInMode { NONE, ONE_TAP, GUIDED_CLIENT }

internal data class ConnectApp(
    val id: String,
    val name: String,
    val state: ConnectAppState,
    val action: ConnectAppAction,
    /** The connector on the computer, null while the app is not installed or is a channel. */
    val connectorId: String? = null,
    val topic: ConnectAppTopic? = null,
    val signInMode: ConnectSignInMode = ConnectSignInMode.NONE,
    val channelPlatform: String? = null,
    val accounts: List<ConnectorAccount> = emptyList(),
    /** Connected, and one of several accounts is signed out. Never set for an app that takes no sign-in now. */
    val needsReauth: Boolean = false,
    /** The computer's own words, only for [ConnectAppState.FAILED]. */
    val failureDetail: String? = null,
    val approval: SettingsConnectorApproval? = null,
    val turnedOff: Boolean = false,
    val macOnly: Boolean = false,
    /** Added on the computer by address or command, so GOAT has no description of it. */
    val custom: Boolean = false,
    val canInstall: Boolean = false,
    /** Google asks for a clear yes before its data goes to an AI provider (Workspace API user data policy, Limited Use). */
    val sharesGoogleData: Boolean = false,
    /** Connected, but the yes was given for another AI provider, account or plan. */
    val reconfirm: Boolean = false,
    /** What the app asks to be allowed, while [ConnectAppState.NEEDS_RECONSENT]. */
    val reviewTools: List<String> = emptyList(),
    val hasOwnClient: Boolean = false,
    /** Nobody can connect it yet, so no way to a sign-in is offered, not even to someone who has it. */
    val unavailable: Boolean = false,
    /** [ConnectAppsInput.googleDisconnectNeedsComputer] for this app: no sign-out and no disconnect from here. */
    val disconnectOnComputer: Boolean = false,
    val surfaceHash: String = "",
    /** The account the next sign-in is for, when it is not simply the first one. */
    val signedOutAccountId: String? = null,
    /** Known to both pages, so its rules hold, but not offered in the list: a Google app nobody uses while [ConnectAppsInput.googleAppsUnreleased]. */
    val isUnlisted: Boolean = false,
) {
    val installed: Boolean get() = connectorId != null

    /** Said on the row before anything is pressed: this app wants more than a sign-in. */
    val needsOwnClient: Boolean
        get() = signInMode == ConnectSignInMode.GUIDED_CLIENT && !hasOwnClient && (action == ConnectAppAction.SET_UP || action == ConnectAppAction.CONNECT)
    val signedIn: Boolean get() = signInMode != ConnectSignInMode.NONE && accounts.any { !it.needsSignIn }
}

internal data class ConnectAppsView(
    val apps: List<ConnectApp> = emptyList(),
    val connectedCount: Int = 0,
    val showReauthDot: Boolean = false,
    val topics: List<ConnectAppTopic> = emptyList(),
    val recommendedIds: List<String> = emptyList(),
    val featuredIds: List<String> = emptyList(),
) {
    /** What the list and its search show. */
    val listed: List<ConnectApp> get() = apps.filterNot { it.isUnlisted }

    fun app(id: String?): ConnectApp? = apps.firstOrNull { it.id == id }
}
