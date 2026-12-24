package si.goat.mobile.core.ffi

import si.goat.mobile.designsystem.theme.RustMobileThemePaletteTokens
import si.goat.mobile.features.bots.BotPaletteColor
import si.goat.mobile.features.bots.RustDerivedBotFace

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings
 * (`expo.modules.goatpenrs.core.*`) are absent. Zero reflection; release builds always compile
 * `src/uniffiDirect/java` instead (`-PgoatRequireNativeFfi=true`).
 */
internal object DirectCoreUtilityUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    sealed interface AvatarPathResult {
        data class Valid(val canonicalPath: String) : AvatarPathResult
        data object Rejected : AvatarPathResult
    }

    fun canonicalHostWsMethod(method: String): String? = null
    fun threadBaselineScopeKey(environmentId: String, threadId: String): String? = null
    fun legacyThreadBaselineScopeKey(environmentId: String, threadId: String): String? = null
    fun validateBotAvatarPath(path: String): AvatarPathResult? = null
    fun isValidBotAvatarPath(path: String): Boolean? = null
    fun deriveBotFace(botId: String): RustDerivedBotFace = BotFaceStandIn.derive(botId)
    fun botColorPalette(): List<BotPaletteColor> = BotFaceStandIn.palette
    fun botColorHex(raw: String?): String? = BotFaceStandIn.hexOf(raw)
    fun penForgetPaths(): Boolean = false
    fun penRetireTunnels(): Int? = null
    fun normalizeMobileThemeId(rawId: String): String? = null
    fun resolveMobileThemePalette(themeId: String, isDark: Boolean): RustMobileThemePaletteTokens? = null
}
