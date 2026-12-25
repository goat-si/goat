package si.goat.mobile.core.auth

import si.goat.mobile.core.transport.FleetStatus

/**
 * Pairing, host routing, preferences, and volatile cache presentation models.
 */
enum class ConnectionRouteKind(val label: String) {
    DIRECT_LAN("Direct LAN"),
    TAILSCALE("Tailscale"),
    PEN_RELAY("Pen Relay"),
    OFFLINE("Offline"),
}

data class HostConnectionSummary(
    val id: String,
    val name: String,
    val routeKind: ConnectionRouteKind,
    val endpointSummary: String,
    val isActive: Boolean,
    val isOnline: Boolean,
    val authExpired: Boolean = false,
    val latencyMs: Int? = null,
    val activeBotCount: Int = 0,
    val activeThreadCount: Int = 0,
    val waitingCount: Int = 0,
    val runningCount: Int = 0,
    /** RN fleetModel.ts:75-95; null derives presence from isOnline. */
    val fleetStatus: FleetStatus? = null,
    /** The other ids computers know this one by, such as its Pen node id. [id] is the one this phone uses. */
    val nodeIds: Set<String> = emptySet(),
) {
    /** Whether [machine] is an id of this computer. */
    fun isMachine(machine: String): Boolean = machine == id || machine in nodeIds
}

sealed interface PairingState {
    data class Unbound(val reason: String) : PairingState

    data object Ready : PairingState

    data class Submitting(val sourceLabel: String) : PairingState

    data class Failed(val message: String) : PairingState

    data class AuthExpired(
        val environmentName: String,
        val message: String,
    ) : PairingState

    data class Paired(
        val environmentName: String,
        val routeKind: ConnectionRouteKind = ConnectionRouteKind.PEN_RELAY,
    ) : PairingState
}

/**
 * What this device's local alerts show on the lock screen, RN's two-state goatBotLockScreenPreview
 * (apps/mobile/src/persistence/mobile-preferences.ts, state/preferences.ts lockScreenPreviewOf). [SAFE_GENERIC] shows
 * only "GOAT" and the kind of update; [FULL] shows thread names and the computer's redacted preview, and only after
 * the person chose it on this device (Settings > Notifications > Hide message content on lock screen).
 */
enum class NotificationPrivacyMode(val wireName: String) {
    SAFE_GENERIC("safe_generic"),
    FULL("full"),
    ;

    companion object {
        /**
         * Fails closed: only a stored "full" is [FULL]. Unset, unknown and the older Android values
         * ("thread_title_only", "full_preview") read as [SAFE_GENERIC].
         */
        fun fromStored(raw: String?): NotificationPrivacyMode = if (raw == FULL.wireName) FULL else SAFE_GENERIC
    }
}

enum class AppThemeMode(val label: String) {
    SYSTEM("System"),
    LIGHT("Light"),
    DARK("Dark"),
}

data class AppPreferences(
    val themeMode: AppThemeMode = AppThemeMode.SYSTEM,
    val themeId: String = DEFAULT_THEME_ID,
    val lightThemeId: String = themeId,
    val darkThemeId: String = themeId,
    val dynamicColorEnabled: Boolean = false,
    val notificationPrivacy: NotificationPrivacyMode = NotificationPrivacyMode.SAFE_GENERIC,
) {
    /**
     * Resolves the normalized theme id for the given appearance (`lightThemeId` or `darkThemeId`).
     * Mirrors RN `AppearancePreferencesProvider.tsx:139-144`.
     */
    fun activeThemeId(darkTheme: Boolean): String =
        normalizeThemeId(if (darkTheme) darkThemeId else lightThemeId)

    /**
     * True when Material You system colors apply to [darkTheme] on Android 12+ (SDK 31+).
     * Respects per-appearance `"material-you"` ids and preserves the legacy single-toggle flag
     * when neither appearance overrides with a non-stock curated palette.
     */
    fun isMaterialYouActive(darkTheme: Boolean, sdkInt: Int): Boolean {
        if (sdkInt < 31) return false
        val active = activeThemeId(darkTheme)
        if (active == MATERIAL_YOU_THEME_ID) return true
        return dynamicColorEnabled &&
            normalizeThemeId(lightThemeId) == DEFAULT_THEME_ID &&
            normalizeThemeId(darkThemeId) == DEFAULT_THEME_ID
    }

    /**
     * Legacy single-theme check kept for callers without an explicit appearance flag.
     */
    fun isMaterialYouActive(sdkInt: Int): Boolean =
        sdkInt >= 31 && (
            normalizeThemeId(themeId) == MATERIAL_YOU_THEME_ID ||
                normalizeThemeId(lightThemeId) == MATERIAL_YOU_THEME_ID ||
                normalizeThemeId(darkThemeId) == MATERIAL_YOU_THEME_ID ||
                dynamicColorEnabled
            )

    @Deprecated(
        message = "Updates only the active appearance; use withThemeIdForAppearance(darkTheme, rawThemeId) so Light and Dark themes are updated independently.",
        replaceWith = ReplaceWith("withThemeIdForAppearance(darkTheme, rawThemeId)"),
    )
    fun withThemeId(rawThemeId: String, systemDarkTheme: Boolean = false): AppPreferences {
        val activeDark = when (themeMode) {
            AppThemeMode.DARK -> true
            AppThemeMode.LIGHT -> false
            AppThemeMode.SYSTEM -> systemDarkTheme
        }
        return withThemeIdForAppearance(darkTheme = activeDark, rawThemeId = rawThemeId)
    }

    fun withThemeIdForAppearance(darkTheme: Boolean, rawThemeId: String): AppPreferences {
        val normalized = normalizeThemeId(rawThemeId)
        val legacyMaterialYouBoth = dynamicColorEnabled &&
            normalizeThemeId(lightThemeId) == DEFAULT_THEME_ID &&
            normalizeThemeId(darkThemeId) == DEFAULT_THEME_ID
        val currentLight = if (legacyMaterialYouBoth) MATERIAL_YOU_THEME_ID else normalizeThemeId(lightThemeId)
        val currentDark = if (legacyMaterialYouBoth) MATERIAL_YOU_THEME_ID else normalizeThemeId(darkThemeId)
        val nextLight = if (darkTheme) currentLight else normalized
        val nextDark = if (darkTheme) normalized else currentDark
        return copy(
            themeId = normalized,
            lightThemeId = nextLight,
            darkThemeId = nextDark,
            dynamicColorEnabled = nextLight == MATERIAL_YOU_THEME_ID && nextDark == MATERIAL_YOU_THEME_ID,
        )
    }

    fun withDynamicColorEnabled(enabled: Boolean): AppPreferences {
        if (enabled) {
            return copy(
                themeId = MATERIAL_YOU_THEME_ID,
                lightThemeId = MATERIAL_YOU_THEME_ID,
                darkThemeId = MATERIAL_YOU_THEME_ID,
                dynamicColorEnabled = true,
            )
        }
        val nextLight = normalizeThemeId(lightThemeId).let {
            if (it == MATERIAL_YOU_THEME_ID) DEFAULT_THEME_ID else it
        }
        val nextDark = normalizeThemeId(darkThemeId).let {
            if (it == MATERIAL_YOU_THEME_ID) DEFAULT_THEME_ID else it
        }
        val nextTheme = normalizeThemeId(themeId).let {
            if (it == MATERIAL_YOU_THEME_ID) DEFAULT_THEME_ID else it
        }
        return copy(
            themeId = nextTheme,
            lightThemeId = nextLight,
            darkThemeId = nextDark,
            dynamicColorEnabled = false,
        )
    }

    companion object {
        const val DEFAULT_THEME_ID = "stock"
        const val MATERIAL_YOU_THEME_ID = "material-you"

        fun normalizeThemeId(raw: String?): String {
            val cleaned = raw?.trim()?.lowercase().orEmpty()
            return when (cleaned) {
                "", "default", "stock", "goat-code", "goat-code-light", "goat-code-dark" -> DEFAULT_THEME_ID
                "goat-chat", "goat-chat-light", "goat-chat-dark" -> "goat-chat"
                "grove" -> "grove"
                "ocean" -> "ocean"
                "ember" -> "ember"
                "iris" -> "iris"
                MATERIAL_YOU_THEME_ID -> MATERIAL_YOU_THEME_ID
                else -> DEFAULT_THEME_ID
            }
        }
    }
}

data class ClientCacheSummary(
    val volatileBytes: Long = 0L,
    val cachedThreadsCount: Int = 0,
    val cachedMessagesCount: Int = 0,
    val durableMetadataPreserved: Boolean = true,
    val lastClearedLabel: String? = null,
)

sealed interface CoreActionResult {
    data object Accepted : CoreActionResult

    data class QueuedOffline(
        val outboxId: String,
        val message: String,
    ) : CoreActionResult

    data class Unavailable(val reason: String) : CoreActionResult

    /** [reason] carries the host's machine-readable refusal code when it sends one (e.g. "request_not_found"). */
    data class Rejected(
        val message: String,
        val reason: String? = null,
        /** The threads of a many-thread action that failed; null when all of them did. */
        val failedThreadIds: Set<String>? = null,
    ) : CoreActionResult
}
