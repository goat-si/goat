package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiBotAvatarPathException
import expo.modules.goatpenrs.core.FfiBotColorSource
import expo.modules.goatpenrs.core.botColorPalette as nativeBotColorPalette
import expo.modules.goatpenrs.core.canonicalHostWsMethod as nativeCanonicalHostWsMethod
import expo.modules.goatpenrs.core.deriveBotFace as nativeDeriveBotFace
import expo.modules.goatpenrs.core.isValidBotAvatarPath as nativeIsValidBotAvatarPath
import expo.modules.goatpenrs.core.legacyThreadBaselineScopeKey as nativeLegacyThreadBaselineScopeKey
import expo.modules.goatpenrs.core.normalizeMobileThemeId as nativeNormalizeMobileThemeId
import expo.modules.goatpenrs.core.penForgetPaths as nativePenForgetPaths
import expo.modules.goatpenrs.core.penRetireTunnels as nativePenRetireTunnels
import expo.modules.goatpenrs.core.resolveBotColor as nativeResolveBotColor
import expo.modules.goatpenrs.core.resolveMobileThemePalette as nativeResolveMobileThemePalette
import expo.modules.goatpenrs.core.threadBaselineScopeKey as nativeThreadBaselineScopeKey
import expo.modules.goatpenrs.core.validateBotAvatarPath as nativeValidateBotAvatarPath
import si.goat.mobile.designsystem.theme.RustMobileThemePaletteTokens
import si.goat.mobile.features.bots.BotPaletteColor
import si.goat.mobile.features.bots.RustDerivedBotFace

/**
 * Direct compile-time UniFFI adapters (zero reflection, 100% R8-safe) for core top-level Rust
 * utility functions used across transport, cache scope keys, bot avatar validation, and theme tokens.
 */
internal object DirectCoreUtilityUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    sealed interface AvatarPathResult {
        data class Valid(val canonicalPath: String) : AvatarPathResult
        data object Rejected : AvatarPathResult
    }

    fun canonicalHostWsMethod(method: String): String? =
        try { nativeCanonicalHostWsMethod(method) } catch (_: LinkageError) { null }

    fun threadBaselineScopeKey(environmentId: String, threadId: String): String? =
        try { nativeThreadBaselineScopeKey(environmentId, threadId) } catch (_: LinkageError) { null }

    fun legacyThreadBaselineScopeKey(environmentId: String, threadId: String): String? =
        try { nativeLegacyThreadBaselineScopeKey(environmentId, threadId) } catch (_: LinkageError) { null }

    fun validateBotAvatarPath(path: String): AvatarPathResult? =
        try {
            AvatarPathResult.Valid(nativeValidateBotAvatarPath(path))
        } catch (_: LinkageError) {
            null
        } catch (_: FfiBotAvatarPathException) {
            AvatarPathResult.Rejected
        }

    fun isValidBotAvatarPath(path: String): Boolean? =
        try { nativeIsValidBotAvatarPath(path) } catch (_: LinkageError) { null }

    fun deriveBotFace(botId: String): RustDerivedBotFace = nativeDeriveBotFace(botId).let {
        RustDerivedBotFace(it.shape, it.shapeIndex.toInt(), it.paletteId, it.paletteIndex.toInt(), it.accentHex, it.accentForegroundHex, it.isGoat)
    }

    fun botColorPalette(): List<BotPaletteColor> = nativeBotColorPalette().map { BotPaletteColor(it.id, it.label, it.hex) }

    fun botColorHex(raw: String?): String? = nativeResolveBotColor(raw).takeIf { it.source != FfiBotColorSource.FALLBACK }?.hex

    fun penForgetPaths(): Boolean =
        try {
            nativePenForgetPaths()
            true
        } catch (_: LinkageError) {
            false
        }

    fun penRetireTunnels(): Int? =
        try {
            nativePenRetireTunnels().toInt()
        } catch (_: LinkageError) {
            null
        }

    fun normalizeMobileThemeId(rawId: String): String? =
        try { nativeNormalizeMobileThemeId(rawId).name } catch (_: LinkageError) { null }

    fun resolveMobileThemePalette(themeId: String, isDark: Boolean): RustMobileThemePaletteTokens? =
        try {
            val raw = nativeResolveMobileThemePalette(themeId, isDark)
            RustMobileThemePaletteTokens(
                id = raw.id,
                label = raw.label,
                isDark = raw.isDark,
                screen = raw.screen,
                canvas = raw.canvas,
                surface = raw.surface,
                surfaceRaised = raw.surfaceRaised,
                card = raw.card,
                groupedCard = raw.groupedCard,
                sidebar = raw.sidebar,
                recessedTray = raw.recessedTray,
                border = raw.border,
                foreground = raw.foreground,
                foregroundMuted = raw.foregroundMuted,
                foregroundTertiary = raw.foregroundTertiary,
                primary = raw.primary,
                primaryForeground = raw.primaryForeground,
                accent = raw.accent,
                focus = raw.focus,
                statusOnline = raw.statusOnline,
                error = raw.error,
                errorSurface = raw.errorSurface,
                warning = raw.warning,
                warningSurface = raw.warningSurface,
                prOpen = raw.prOpen,
                prOpenSurface = raw.prOpenSurface,
                prMerged = raw.prMerged,
                prMergedSurface = raw.prMergedSurface,
                prClosed = raw.prClosed,
                prClosedSurface = raw.prClosedSurface,
                prDraft = raw.prDraft,
                prDraftSurface = raw.prDraftSurface,
                terminalBackground = raw.terminalBackground,
                terminalForeground = raw.terminalForeground,
                terminalMuted = raw.terminalMuted,
            )
        } catch (_: LinkageError) {
            null
        }
}
