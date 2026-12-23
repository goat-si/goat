package si.goat.mobile.designsystem.theme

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
import java.util.Locale

/**
 * GOAT 2 Native Android design tokens.
 *
 * Design invariants:
 * - Neutral chrome, semantic color only: primary CTAs, selected pills, tabs, and switches stay
 *   theme-relative ink (`#15171B` light / `#F1F2F5` dark), as on the native iOS trunk.
 * - Hue is reserved strictly for focus/links (`#115EA6`/`#3DA2FF`), status (`attention`,
 *   `statusOnline`, `warning`, `danger`), and PR state badges.
 * - Recessed Precision surfaces (DESIGN.md §2.1, §10.2): the screen is the recessed well and cards
 *   rest on it. Dark: `#0B0B0D` obsidian well, `#24262C` card, `#2B2E35` grouped surface,
 *   `#2D3038` hairline. Light: `#F1F2F4` porcelain well, `#FDFDFE` card, `#EAECF0` grouped
 *   surface, `#DCDFE5` hairline. Never pure `#000000`. Values mirror iOS GoatTokens.swift.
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
    // Default palette mirrors the native iOS trunk `GoatColorPalette` (apps/mobile-ios/Sources/
    // DesignSystem/GoatTokens.swift:106-175 @ ac3704be4bfd; owner decision 2026-12-19). The mirrored
    // values are asserted with their Swift line in IosParityTokensTest.
    val LightPrimaryInk = Color(0xFF15171B) // GoatTokens.swift:116
    val DarkPrimaryInk = Color(0xFFF1F2F5) // GoatTokens.swift:153

    // Recessed Precision dark: obsidian well -> card -> grouped surface -> hairline.
    val DarkScreen = Color(0xFF0B0B0D) // GoatTokens.swift:144
    val DarkCard = Color(0xFF24262C) // GoatTokens.swift:145
    val DarkGroupedCard = Color(0xFF2B2E35) // GoatTokens.swift:146
    val DarkBorder = Color(0xFF2D3038) // GoatTokens.swift:147
    val DarkRowSelected = Color(0xFF2C3038) // GoatTokens.swift:150

    // Recessed Precision light: porcelain well with raised near-white cards resting in it.
    val LightScreen = Color(0xFFF1F2F4) // GoatTokens.swift:107
    val LightCard = Color(0xFFFDFDFE) // GoatTokens.swift:108
    val LightGroupedCard = Color(0xFFEAECF0) // GoatTokens.swift:109
    val LightBorder = Color(0xFFDCDFE5) // GoatTokens.swift:110
    val LightRowSelected = Color(0xFFE0E4EB) // GoatTokens.swift:113

    // DESIGN.md §2.2 --signal-needs (light) keeps >= 4.5:1 on the #E8EAEE subtle surface.
    val LightFocus = Color(0xFF115EA6)
    // iOS dark focus is #339CFF (GoatTokens.swift:157). Android lifts it one step so the diff hunk
    // header keeps WCAG AA (4.65:1) on its 12% focus wash over the lighter iOS dark card #24262C,
    // where #339CFF measures 4.42:1 (Wave7DThreadFeedQualityTest).
    val DarkFocus = Color(0xFF3DA2FF)

    // DESIGN.md §2.2 --signal-warning / --signal-success (light) for AA on the porcelain well.
    val LightAttention = Color(0xFF9A4708)
    val DarkAttention = Color(0xFFFBBF24)

    val LightStatusOnline = Color(0xFF0F6D43)
    val DarkStatusOnline = Color(0xFF34D399)

    val LightDanger = Color(0xFFC10007)
    val LightPrMerged = Color(0xFF7C3AED)
    val LightPrDraft = Color(0xFF5D5D5D) // GoatTokens.swift:131
    val DarkPrDraft = Color(0xFFA3A3A3) // GoatTokens.swift:165

    // Tertiary ink doubles as iOS `iconMuted` (GoatTokens.swift:119 / :156).
    val LightTertiaryInk = Color(0xFF555E6B)
    val DarkTertiaryInk = Color(0xFF9BA3B3)

    /** Web's blue and orange for added and removed lines (index.css data-diff-color-scheme), each 4.5:1 or more on its own surface. */
    val LightDiffBlue = Color(0xFF1D4ED8)
    val LightDiffBlueSurface = Color(0xFFEFF6FF)
    val LightDiffOrange = Color(0xFFB93B08)
    val LightDiffOrangeSurface = Color(0xFFFFF4EA)
    val DarkDiffBlue = Color(0xFF7DB4FF)
    val DarkDiffBlueSurface = Color(0xFF16243A)
    val DarkDiffOrange = Color(0xFFFB923C)
    val DarkDiffOrangeSurface = Color(0xFF33200F)

    val LightColors = GoatColorTokens(
        isDark = false,
        screen = LightScreen,
        card = LightCard,
        groupedCard = LightGroupedCard,
        border = LightBorder,
        divider = LightBorder.copy(alpha = 0.7f), // iOS hairlineColor, GoatTokens.swift:181-184
        navSurface = Color(0xFFF6F6F8),
        navSelectedIndicator = LightRowSelected,
        foreground = LightPrimaryInk,
        foregroundMuted = Color(0xFF363E49), // GoatTokens.swift:115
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
        attentionSurface = Color(0xFFFEF3E2),
        statusOnline = LightStatusOnline,
        statusOnlineSurface = Color(0xFFECFDF5),
        warning = LightAttention,
        warningSurface = Color(0xFFFEF3E2),
        warningBorder = Color(0x529A4708),
        danger = LightDanger,
        dangerSurface = Color(0xFFFDECEC),
        dangerBorder = Color(0x52C10007),
        prOpen = LightStatusOnline,
        prOpenSurface = Color(0xFFECFDF5),
        prClosed = LightDanger,
        prClosedSurface = Color(0xFFFDECEC),
        prMerged = LightPrMerged,
        prMergedSurface = Color(0xFFF4F0FF),
        prDraft = LightPrDraft,
        prDraftSurface = Color(0xFFEFF1F4),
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
        // iOS hairlineColor, GoatTokens.swift:181-184. The opaque #23262D it replaced measured
        // 1.00:1 on the iOS dark card #24262C, so row dividers vanished on cards (DividerContrastTest).
        divider = DarkBorder.copy(alpha = 0.7f),
        navSurface = Color(0xFF101013),
        navSelectedIndicator = DarkRowSelected,
        foreground = DarkPrimaryInk,
        foregroundMuted = Color(0xFFBCC2CF), // GoatTokens.swift:152
        foregroundTertiary = DarkTertiaryInk,
        primary = DarkPrimaryInk,
        onPrimary = LightPrimaryInk, // GoatTokens.swift:154
        secondarySurface = DarkGroupedCard,
        onSecondarySurface = DarkPrimaryInk,
        switchActiveTrack = DarkPrimaryInk,
        switchActiveThumb = LightPrimaryInk,
        switchInactiveTrack = DarkGroupedCard,
        switchInactiveThumb = Color(0xFFBCC2CF),
        focus = DarkFocus,
        link = DarkFocus,
        attention = DarkAttention,
        attentionSurface = Color(0xFF332914),
        statusOnline = DarkStatusOnline,
        statusOnlineSurface = Color(0xFF132A22),
        warning = DarkAttention,
        warningSurface = Color(0xFF332914),
        warningBorder = Color(0x52FBBF24),
        danger = Color(0xFFF87171),
        dangerSurface = Color(0xFF381D20),
        dangerBorder = Color(0x52F87171),
        prOpen = DarkStatusOnline,
        // Opaque dark semantic surfaces guarantee WCAG 2.2 AA (>= 4.5:1) over screen, card, and groupedCard.
        prOpenSurface = Color(0xFF132A22),
        prClosed = Color(0xFFF87171),
        prClosedSurface = Color(0xFF3A1E22),
        prMerged = Color(0xFFA78BFA),
        prMergedSurface = Color(0xFF27213A),
        prDraft = DarkPrDraft,
        prDraftSurface = Color(0xFF23262D),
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
    val MinTouchTarget: Dp = GoatLayout.MinTouchTarget
    val HeaderRowHeight: Dp = 52.dp
    val HeaderEdgePadding: Dp = 16.dp
    val HeaderActionGap: Dp = 4.dp
    val CardRadius: Dp = 16.dp
    val ExpandedCardRadius: Dp = 22.dp
    val PairingCardRadius: Dp = 24.dp
    val SheetRadius: Dp = GoatRadius.Sheet
    val BorderWidth: Dp = 1.dp

    // Adaptive Layout Breakpoints
    val MediumBreakpoint: Dp = 600.dp
    val ExpandedBreakpoint: Dp = 840.dp

    // Typography: Roboto (FontFamily.SansSerif) + tabular numerals (`tnum`) for numeric data.
    // All line heights keep >= 1.35x fontSize so Hangul glyphs never clip vertically (INV-07).
    val TabularFontFeature = "tnum"
    const val MIN_HANGUL_LINE_HEIGHT_RATIO: Float = 1.35f

    fun isKoreanLocale(locale: Locale = Locale.getDefault()): Boolean =
        locale.language.equals("ko", ignoreCase = true)

    /**
     * Promotes Medium (500) emphasis to SemiBold (600) in Korean locales while keeping the
     * canonical `{400, 500, 600}` weight triad (`DESIGN.md` §8.1 / `INV-07`).
     */
    fun emphasisWeight(
        base: FontWeight = FontWeight.Medium,
        locale: Locale = Locale.getDefault(),
    ): FontWeight = if (
        isKoreanLocale(locale) &&
        base.weight in FontWeight.Medium.weight until FontWeight.SemiBold.weight
    ) {
        FontWeight.SemiBold
    } else {
        base
    }

    /**
     * Applies Korean optical typography (`>= 600` emphasis lift and `0.sp` tracking instead of
     * negative Latin tightening) without altering Latin metrics.
     */
    fun applyKoreanTypography(
        style: TextStyle,
        locale: Locale = Locale.getDefault(),
    ): TextStyle {
        if (!isKoreanLocale(locale)) return style
        val liftedWeight = style.fontWeight?.let { emphasisWeight(it, locale) }
        val opticalTracking = if (style.letterSpacing.isSp && style.letterSpacing.value < 0f) {
            0.sp
        } else {
            style.letterSpacing
        }
        return style.copy(fontWeight = liftedWeight, letterSpacing = opticalTracking)
    }

    val TypographySet = Typography(
        headlineSmall = TextStyle(
            fontFamily = FontFamily.SansSerif,
            fontWeight = FontWeight.SemiBold,
            fontSize = 20.sp,
            lineHeight = 28.sp,
            letterSpacing = (-0.2).sp,
        ),
        titleLarge = TextStyle(
            fontFamily = FontFamily.SansSerif,
            fontWeight = FontWeight.SemiBold,
            fontSize = 18.sp,
            lineHeight = 26.sp,
        ),
        titleMedium = TextStyle(
            fontFamily = FontFamily.SansSerif,
            fontWeight = FontWeight.SemiBold,
            fontSize = 15.sp,
            lineHeight = 22.sp,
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
            lineHeight = 18.sp,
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
            lineHeight = 18.sp,
            fontFeatureSettings = TabularFontFeature,
        ),
        labelSmall = TextStyle(
            fontFamily = FontFamily.SansSerif,
            fontWeight = FontWeight.Medium,
            fontSize = 12.sp,
            lineHeight = 18.sp,
            fontFeatureSettings = TabularFontFeature,
        ),
    )

    fun typographyForLocale(
        locale: Locale = Locale.getDefault(),
        appearance: GoatTextAppearance = GoatTextAppearance(),
    ): Typography {
        if (!isKoreanLocale(locale) && appearance.textScale == 1f) return TypographySet
        fun resolve(style: TextStyle) = appearance.text(applyKoreanTypography(style, locale))
        return Typography(
            headlineSmall = resolve(TypographySet.headlineSmall),
            titleLarge = resolve(TypographySet.titleLarge),
            titleMedium = resolve(TypographySet.titleMedium),
            bodyLarge = resolve(TypographySet.bodyLarge),
            bodyMedium = resolve(TypographySet.bodyMedium),
            bodySmall = resolve(TypographySet.bodySmall),
            labelLarge = resolve(TypographySet.labelLarge),
            labelMedium = resolve(TypographySet.labelMedium),
            labelSmall = resolve(TypographySet.labelSmall),
        )
    }

    /** Tabular numerals at the reader's text size. */
    val TabularNumericStyle: TextStyle get() = GoatTextAppearanceStore.current.tabularNumericStyle

    /** Code at the reader's code size. */
    val MonoStyle: TextStyle get() = GoatTextAppearanceStore.current.monoStyle

    internal val DefaultTabularNumericStyle = TextStyle(
        fontFamily = FontFamily.SansSerif,
        fontWeight = FontWeight.Medium,
        fontSize = 12.sp,
        lineHeight = 18.sp,
        fontFeatureSettings = TabularFontFeature,
    )

    internal val DefaultMonoStyle = TextStyle(
        fontFamily = FontFamily.Monospace,
        fontWeight = FontWeight.Normal,
        fontSize = 13.sp,
        lineHeight = 18.sp,
        fontFeatureSettings = TabularFontFeature,
    )
}
