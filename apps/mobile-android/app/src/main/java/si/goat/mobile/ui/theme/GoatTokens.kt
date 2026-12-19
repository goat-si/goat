package si.goat.mobile.ui.theme

import androidx.compose.material3.ColorScheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/**
 * GOAT 2 Native Android design tokens.
 *
 * Design invariants:
 * - Neutral chrome, semantic color only: primary CTAs, selected pills, tabs, and switches stay
 *   theme-relative ink (`#0D0D0D` light / `#ECECEC` dark).
 * - Hue is reserved strictly for focus/links (`#115EA6`/`#339CFF`), status (`attention`,
 *   `statusOnline`, `warning`, `danger`), and PR state badges.
 * - Recessed Precision surfaces (DESIGN.md §2.1, §10.2): the screen is the recessed well and cards
 *   rest on it. Dark: `#0B0B0D` obsidian well, `#141418` card, `#1C1C22` subtle surface,
 *   `#26262E` hairline. Light: `#F1F2F4` porcelain well, `#FFFFFF` card, `#E8EAEE` subtle
 *   surface, `#D8DCE3` hairline. Never pure `#000000`.
 * - Flat opaque surfaces: zero gradients on cards and zero one-sided accent stripes.
 * - Every text token keeps WCAG AA (>= 4.5:1) on screen, card and groupedCard, and every control
 *   token keeps >= 3:1 (RecessedPrecisionTokensTest).
 */
@Immutable
data class GoatColorTokens(
    val isDark: Boolean,
    // Neutral surfaces & borders
    val screen: Color,
    val card: Color,
    val groupedCard: Color,
    val border: Color,
    val divider: Color,
    val navSurface: Color,
    val navSelectedIndicator: Color,
    // Neutral ink & text hierarchy
    val foreground: Color,
    val foregroundMuted: Color,
    val foregroundTertiary: Color,
    val primary: Color,
    val onPrimary: Color,
    val secondarySurface: Color,
    val onSecondarySurface: Color,
    val switchActiveTrack: Color,
    val switchActiveThumb: Color,
    val switchInactiveTrack: Color,
    val switchInactiveThumb: Color,
    // Semantic focus & links
    val focus: Color,
    val link: Color,
    // Semantic status tokens (flat surface + border + foreground triplets)
    val attention: Color,
    val attentionSurface: Color,
    val statusOnline: Color,
    val statusOnlineSurface: Color,
    val warning: Color,
    val warningSurface: Color,
    val warningBorder: Color,
    val danger: Color,
    val dangerSurface: Color,
    val dangerBorder: Color,
    // Pull Request state badges
    val prOpen: Color,
    val prOpenSurface: Color,
    val prClosed: Color,
    val prClosedSurface: Color,
    val prMerged: Color,
    val prMergedSurface: Color,
    val prDraft: Color,
    val prDraftSurface: Color,
    // Diff & Terminal semantic tokens (1:1 mirror of iOS SSOT GoatTokens.swift)
    val diffAddForeground: Color,
    val diffAddSurface: Color,
    val diffRemoveForeground: Color,
    val diffRemoveSurface: Color,
    val diffHunkForeground: Color,
    val diffHunkSurface: Color,
    val terminalCanvas: Color,
    val terminalForeground: Color,
    val terminalMuted: Color,
) {
    fun toMaterialColorScheme(): ColorScheme =
        if (isDark) {
            darkColorScheme(
                primary = primary,
                onPrimary = onPrimary,
                primaryContainer = groupedCard,
                onPrimaryContainer = foreground,
                secondary = secondarySurface,
                onSecondary = onSecondarySurface,
                secondaryContainer = navSelectedIndicator,
                onSecondaryContainer = foreground,
                tertiary = focus,
                onTertiary = onPrimary,
                background = screen,
                onBackground = foreground,
                surface = screen,
                onSurface = foreground,
                surfaceVariant = card,
                onSurfaceVariant = foregroundMuted,
                surfaceContainerLowest = screen,
                surfaceContainerLow = card,
                surfaceContainer = card,
                surfaceContainerHigh = groupedCard,
                surfaceContainerHighest = groupedCard,
                outline = border,
                outlineVariant = divider,
                error = danger,
                onError = onPrimary,
                errorContainer = dangerSurface,
                onErrorContainer = danger,
            )
        } else {
            lightColorScheme(
                primary = primary,
                onPrimary = onPrimary,
                primaryContainer = groupedCard,
                onPrimaryContainer = foreground,
                secondary = secondarySurface,
                onSecondary = onSecondarySurface,
                secondaryContainer = navSelectedIndicator,
                onSecondaryContainer = foreground,
                tertiary = focus,
                onTertiary = onPrimary,
                background = screen,
                onBackground = foreground,
                surface = screen,
                onSurface = foreground,
                surfaceVariant = card,
                onSurfaceVariant = foregroundMuted,
                surfaceContainerLowest = card,
                surfaceContainerLow = screen,
                surfaceContainer = card,
                surfaceContainerHigh = groupedCard,
                surfaceContainerHighest = groupedCard,
                outline = border,
                outlineVariant = divider,
                error = danger,
                onError = onPrimary,
                errorContainer = dangerSurface,
                onErrorContainer = danger,
            )
        }
}

object GoatTokens {
    // Canonical hex constants (tested in GoatTokensAndNavigationTest)
    val LightPrimaryInk = Color(0xFF0D0D0D)
    val DarkPrimaryInk = Color(0xFFECECEC)

    // Recessed Precision dark: obsidian well -> card -> subtle surface -> hairline.
    val DarkScreen = Color(0xFF0B0B0D)
    val DarkCard = Color(0xFF141418)
    val DarkGroupedCard = Color(0xFF1C1C22)
    val DarkBorder = Color(0xFF26262E)

    // Recessed Precision light: porcelain well with pure white cards resting in it.
    val LightScreen = Color(0xFFF1F2F4)
    val LightCard = Color(0xFFFFFFFF)
    val LightGroupedCard = Color(0xFFE8EAEE)
    val LightBorder = Color(0xFFD8DCE3)

    // DESIGN.md §2.2 --signal-needs (light) keeps >= 4.5:1 on the #E8EAEE subtle surface.
    val LightFocus = Color(0xFF115EA6)
    val DarkFocus = Color(0xFF339CFF)

    // DESIGN.md §2.2 --signal-warning / --signal-success (light) for AA on the porcelain well.
    val LightAttention = Color(0xFF9A4708)
    val DarkAttention = Color(0xFFFBBF24)

    val LightStatusOnline = Color(0xFF0F6D43)
    val DarkStatusOnline = Color(0xFF34D399)

    val LightDanger = Color(0xFFC10007)
    val LightPrMerged = Color(0xFF7C3AED)
    val LightPrDraft = Color(0xFF555E6B)
    val DarkPrDraft = Color(0xFFA8A8A8)

    // DESIGN.md §2.2 --fg-faint (light); dark tertiary stays neutral grey.
    val LightTertiaryInk = Color(0xFF555E6B)
    val DarkTertiaryInk = Color(0xFF8A8A93)

    val LightColors = GoatColorTokens(
        isDark = false,
        screen = LightScreen,
        card = LightCard,
        groupedCard = LightGroupedCard,
        border = LightBorder,
        divider = Color(0xFFE2E5EA),
        navSurface = Color(0xFFF6F6F8),
        navSelectedIndicator = Color(0xFFE0E4EB),
        foreground = LightPrimaryInk,
        foregroundMuted = Color(0xFF4B5563),
        foregroundTertiary = LightTertiaryInk,
        primary = LightPrimaryInk,
        onPrimary = Color(0xFFFFFFFF),
        secondarySurface = LightGroupedCard,
        onSecondarySurface = LightPrimaryInk,
        switchActiveTrack = LightPrimaryInk,
        switchActiveThumb = Color(0xFFFFFFFF),
        switchInactiveTrack = LightBorder,
        switchInactiveThumb = Color(0xFF52525B),
        focus = LightFocus,
        link = LightFocus,
        attention = LightAttention,
        attentionSurface = Color(0x1F9A4708),
        statusOnline = LightStatusOnline,
        statusOnlineSurface = Color(0x1A0F6D43),
        warning = LightAttention,
        warningSurface = Color(0xFFFEF3E2),
        warningBorder = Color(0x529A4708),
        danger = LightDanger,
        dangerSurface = Color(0xFFFDECEC),
        dangerBorder = Color(0x52C10007),
        prOpen = LightStatusOnline,
        prOpenSurface = Color(0x1A0F6D43),
        prClosed = LightDanger,
        prClosedSurface = Color(0x1AC10007),
        prMerged = LightPrMerged,
        prMergedSurface = Color(0x1A7C3AED),
        prDraft = LightPrDraft,
        prDraftSurface = Color(0x1A555E6B),
        diffAddForeground = Color(0xFF047857),
        diffAddSurface = Color(0xFFECFDF5),
        diffRemoveForeground = Color(0xFFB91C1C),
        diffRemoveSurface = Color(0xFFFEF2F2),
        diffHunkForeground = Color(0xFF0169CC),
        diffHunkSurface = Color(0xFFEFF6FF),
        terminalCanvas = Color(0xFF16171A),
        terminalForeground = Color(0xFFECECEC),
        terminalMuted = Color(0xFFA3A3A3),
    )

    val DarkColors = GoatColorTokens(
        isDark = true,
        screen = DarkScreen,
        card = DarkCard,
        groupedCard = DarkGroupedCard,
        border = DarkBorder,
        divider = Color(0xFF1F1F26),
        navSurface = Color(0xFF101013),
        navSelectedIndicator = Color(0xFF2A2A33),
        foreground = DarkPrimaryInk,
        foregroundMuted = Color(0xFFA8A8A8),
        foregroundTertiary = DarkTertiaryInk,
        primary = DarkPrimaryInk,
        onPrimary = DarkScreen,
        secondarySurface = DarkGroupedCard,
        onSecondarySurface = DarkPrimaryInk,
        switchActiveTrack = DarkPrimaryInk,
        switchActiveThumb = DarkScreen,
        switchInactiveTrack = DarkGroupedCard,
        switchInactiveThumb = Color(0xFFA8A8A8),
        focus = DarkFocus,
        link = DarkFocus,
        attention = DarkAttention,
        attentionSurface = Color(0x26FBBF24),
        statusOnline = DarkStatusOnline,
        statusOnlineSurface = Color(0x2434D399),
        warning = DarkAttention,
        warningSurface = Color(0xFF332914),
        warningBorder = Color(0x52FBBF24),
        danger = Color(0xFFF87171),
        dangerSurface = Color(0xFF381D20),
        dangerBorder = Color(0x52F87171),
        prOpen = DarkStatusOnline,
        prOpenSurface = Color(0x2434D399),
        prClosed = Color(0xFFF87171),
        prClosedSurface = Color(0x24F87171),
        prMerged = Color(0xFFA78BFA),
        prMergedSurface = Color(0x24A78BFA),
        prDraft = DarkPrDraft,
        prDraftSurface = Color(0x24A8A8A8),
        diffAddForeground = Color(0xFF34D399),
        diffAddSurface = Color(0xFF132A22),
        diffRemoveForeground = Color(0xFFF87171),
        diffRemoveSurface = Color(0xFF30181A),
        diffHunkForeground = Color(0xFF60A5FA),
        diffHunkSurface = Color(0xFF192433),
        terminalCanvas = Color(0xFF101013),
        terminalForeground = Color(0xFFECECEC),
        terminalMuted = Color(0xFFA3A3A3),
    )

    /**
     * Maps Android 12+ Material You Dynamic Color into [GoatColorTokens] while strictly keeping
     * primary controls, switches, and selection chrome neutral ink (never wallpaper-colored CTAs).
     */
    fun applyDynamicColor(
        dynamicScheme: ColorScheme,
        darkTheme: Boolean,
    ): GoatColorTokens {
        val base = if (darkTheme) DarkColors else LightColors
        val safeScreen = if (darkTheme && dynamicScheme.background == Color.Black) {
            DarkScreen
        } else {
            dynamicScheme.background
        }
        val safeCard = if (darkTheme && dynamicScheme.surfaceContainerLow == Color.Black) {
            DarkCard
        } else {
            dynamicScheme.surfaceContainerLow
        }
        return base.copy(
            screen = safeScreen,
            card = safeCard,
            groupedCard = dynamicScheme.surfaceContainerHigh,
            border = dynamicScheme.outlineVariant,
            navSurface = dynamicScheme.surfaceContainer,
            // Neutral ink controls & semantic status hues remain locked to base tokens.
            primary = base.primary,
            onPrimary = base.onPrimary,
            switchActiveTrack = base.switchActiveTrack,
            switchActiveThumb = base.switchActiveThumb,
            navSelectedIndicator = base.navSelectedIndicator,
        )
    }

    // Geometry & Touch Targets
    val MinTouchTarget: Dp = 48.dp
    val HeaderRowHeight: Dp = 52.dp
    val HeaderEdgePadding: Dp = 16.dp
    val HeaderActionGap: Dp = 4.dp
    val CardRadius: Dp = 16.dp
    val ExpandedCardRadius: Dp = 22.dp
    val PairingCardRadius: Dp = 24.dp
    val SheetRadius: Dp = 28.dp
    val BorderWidth: Dp = 1.dp

    // Adaptive Layout Breakpoints
    val MediumBreakpoint: Dp = 600.dp
    val ExpandedBreakpoint: Dp = 840.dp

    // Typography: Roboto (FontFamily.SansSerif) + tabular numerals (`tnum`) for numeric data.
    val TabularFontFeature = "tnum"

    val TypographySet = Typography(
        headlineSmall = TextStyle(
            fontFamily = FontFamily.SansSerif,
            fontWeight = FontWeight.SemiBold,
            fontSize = 20.sp,
            lineHeight = 26.sp,
            letterSpacing = (-0.2).sp,
        ),
        titleLarge = TextStyle(
            fontFamily = FontFamily.SansSerif,
            fontWeight = FontWeight.SemiBold,
            fontSize = 18.sp,
            lineHeight = 24.sp,
        ),
        titleMedium = TextStyle(
            fontFamily = FontFamily.SansSerif,
            fontWeight = FontWeight.SemiBold,
            fontSize = 15.sp,
            lineHeight = 20.sp,
        ),
        bodyLarge = TextStyle(
            fontFamily = FontFamily.SansSerif,
            fontWeight = FontWeight.Normal,
            fontSize = 15.sp,
            lineHeight = 22.sp,
        ),
        bodyMedium = TextStyle(
            fontFamily = FontFamily.SansSerif,
            fontWeight = FontWeight.Normal,
            fontSize = 14.sp,
            lineHeight = 20.sp,
        ),
        bodySmall = TextStyle(
            fontFamily = FontFamily.SansSerif,
            fontWeight = FontWeight.Normal,
            fontSize = 12.sp,
            lineHeight = 16.sp,
            fontFeatureSettings = TabularFontFeature,
        ),
        labelLarge = TextStyle(
            fontFamily = FontFamily.SansSerif,
            fontWeight = FontWeight.Medium,
            fontSize = 14.sp,
            lineHeight = 20.sp,
            fontFeatureSettings = TabularFontFeature,
        ),
        labelMedium = TextStyle(
            fontFamily = FontFamily.SansSerif,
            fontWeight = FontWeight.Medium,
            fontSize = 12.sp,
            lineHeight = 16.sp,
            fontFeatureSettings = TabularFontFeature,
        ),
        labelSmall = TextStyle(
            fontFamily = FontFamily.SansSerif,
            fontWeight = FontWeight.Medium,
            fontSize = 11.sp,
            lineHeight = 14.sp,
            fontFeatureSettings = TabularFontFeature,
        ),
    )

    val TabularNumericStyle = TextStyle(
        fontFamily = FontFamily.SansSerif,
        fontWeight = FontWeight.Medium,
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontFeatureSettings = TabularFontFeature,
    )

    val MonoStyle = TextStyle(
        fontFamily = FontFamily.Monospace,
        fontWeight = FontWeight.Normal,
        fontSize = 13.sp,
        lineHeight = 18.sp,
        fontFeatureSettings = TabularFontFeature,
    )
}
