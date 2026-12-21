package si.goat.mobile.designsystem.theme

import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Locale

/*
 * Chrome tokens mirrored from the native iOS trunk (owner decision 2026-12-19: Android follows the
 * Swift app's look). Every mirrored value cites its Swift source as `<File>.swift:<line>` under
 * apps/mobile-ios/Sources on origin/goat2_native_ios_trunk @ ac3704be4bfd. Android keeps its own
 * 48dp touch floor (iOS uses 44pt) and the platform font; see the devlog token table.
 */

/** Corner radii (iOS `GoatTokens.Radius`). */
object GoatRadius {
    /** GoatTokens.swift:191 */
    val Card: Dp = 16.dp

    /** GoatTokens.swift:193 */
    val ExpandedCard: Dp = 22.dp

    /** GoatTokens.swift:195 */
    val PairingCard: Dp = 24.dp

    /** Dock without composer row, WorkspaceMuseDock.swift:56 (`placeholder == nil ? 30 : 28`). */
    val Dock: Dp = 30.dp

    /** Dock carrying the composer row, WorkspaceMuseDock.swift:56. */
    val DockWithComposer: Dp = 28.dp

    /** GoatTokens.swift:199 */
    val ComposerCompact: Dp = 27.dp

    /** GoatTokens.swift:201 */
    val ComposerMultiline: Dp = 31.dp

    /** RN `Chip.tsx` pill, WorkspaceCardPrimitives.swift:59. */
    val Chip: Dp = 16.dp

    /** Inset grouped list section, WorkspaceCardPrimitives.swift:139. */
    val InsetSection: Dp = 24.dp

    /** Inbox decision card, WorkspaceCardPrimitives.swift:157. */
    val InboxCard: Dp = 20.dp

    /** Segmented track, LibraryTabView.swift:130. */
    val SegmentedTrack: Dp = 12.dp

    /** Active segment, LibraryTabView.swift:121. */
    val Segment: Dp = 8.dp

    /** Search field, WorkspaceTabHeader.swift:201. */
    val SearchField: Dp = 24.dp

    /** Bottom sheet top corners, ComposerPickerState.swift:418. */
    val Sheet: Dp = 20.dp
}

/** Geometry and spacing (iOS `GoatTokens.Layout`). */
object GoatLayout {
    /** Android touch floor (Material / TalkBack 48dp). iOS uses 44pt, GoatTokens.swift:208. */
    val MinTouchTarget: Dp = 48.dp

    /** GoatTokens.swift:210 */
    val HeaderHeight: Dp = 52.dp

    /** GoatTokens.swift:212 */
    val ScreenHorizontalPadding: Dp = 16.dp

    /** GoatTokens.swift:214 */
    val HeaderActionButtonSize: Dp = 38.dp

    /** GoatTokens.swift:216 */
    val HeaderIconSize: Dp = 18.dp

    /** Header row spacing, WorkspaceTabHeader.swift:33. */
    val HeaderSpacing: Dp = 8.dp

    /** GoatTokens.swift:218 */
    val AttentionDotSize: Dp = 8.dp

    /** GoatTokens.swift:222 */
    val CardPadding: Dp = 14.dp

    /** GoatTokens.swift:224 */
    val SectionSpacing: Dp = 12.dp

    /** GoatTokens.swift:226 */
    val BorderWidth: Dp = 1.dp

    /** GoatTokens.swift:228 */
    val HairlineWidth: Dp = 0.5.dp

    /** Dock inner padding, WorkspaceMuseDock.swift:53. */
    val DockPadding: Dp = 7.dp

    /** Dock spacing between the composer row and the tab row, WorkspaceMuseDock.swift:16. */
    val DockRowSpacing: Dp = 6.dp

    /** Dock outer inset from the screen edge, WorkspaceShellView.swift:173. */
    val DockHorizontalInset: Dp = 14.dp

    /** Dock vertical inset in the bottom safe area, WorkspaceShellView.swift:174. */
    val DockVerticalInset: Dp = 6.dp

    /** Dock tab glyph box, WorkspaceRetainedSlots.swift:71. */
    val DockGlyphSize: Dp = 20.dp

    /** Dock tab item height, WorkspaceRetainedSlots.swift:85. */
    val DockItemMinHeight: Dp = 48.dp

    /** Chip visual height, WorkspaceCardPrimitives.swift:63. */
    val ChipMinHeight: Dp = 32.dp

    /** Segment visual height: iOS 36pt (LibraryTabView.swift:119) grown to 40dp so the track is 48dp. */
    val SegmentMinHeight: Dp = 40.dp

    /** Segmented track inner padding and spacing, LibraryTabView.swift:107 and :128. */
    val SegmentedPadding: Dp = 4.dp

    /** Search field height, WorkspaceTabHeader.swift:199. */
    val SearchFieldHeight: Dp = 48.dp

    /** Composer send/stop circle, ThreadComposerComponents.swift:156. */
    val ComposerActionCircle: Dp = 32.dp

    /** Composer stop square, ThreadComposerComponents.swift:157-158. */
    val ComposerStopSquare: Dp = 11.dp
    val ComposerStopSquareRadius: Dp = 2.5.dp

    /** Composer vertical padding, ThreadComposerComponents.swift:155. */
    val ComposerVerticalPadding: Dp = 2.dp

    /** Composer horizontal screen inset, ThreadComposerComponents.swift:159. */
    val ComposerScreenInset: Dp = 12.dp

    /** Sheet grabber (UIKit system grabber, 36x5). */
    val SheetGrabberWidth: Dp = 36.dp
    val SheetGrabberHeight: Dp = 5.dp
}

/** Floating "glass" chrome (WorkspaceGlassChrome.swift). Android has no cheap backdrop blur. */
object GoatGlass {
    /** WorkspaceGlassChrome.swift:20 */
    const val TintAlphaDark = 0.72f
    const val TintAlphaLight = 0.74f

    /** WorkspaceGlassChrome.swift:107 */
    const val BorderAlpha = 0.85f

    /**
     * Android only: screen-colour underlay under the tint, standing in for the iOS backdrop blur.
     * Without it a dark dock over white content left muted labels at 3.37:1 and icons at 2.38:1.
     */
    const val UnderlayAlpha = 0.5f

    /** WorkspaceGlassChrome.swift:28-29 (top, bottom) */
    const val HighlightTopDark = 0.22f
    const val HighlightTopLight = 0.9f
    const val HighlightBottomDark = 0.04f
    const val HighlightBottomLight = 0.25f

    /** WorkspaceGlassChrome.swift:112 */
    val HighlightWidth: Dp = 0.75.dp

    /** WorkspaceGlassChrome.swift:15 */
    val ShadowRadius: Dp = 16.dp

    /** WorkspaceGlassChrome.swift:16 */
    val ShadowOffsetY: Dp = 8.dp

    /** WorkspaceGlassChrome.swift:12 */
    const val ShadowAlphaDark = 0.36f
    const val ShadowAlphaLight = 0.08f

    /** Dock selected pill shadow, WorkspaceRetainedSlots.swift:93 (radius 4, y 1). */
    val PillShadowRadius: Dp = 4.dp
    val PillShadowOffsetY: Dp = 1.dp
    const val PillShadowAlphaDark = 0.28f
    const val PillShadowAlphaLight = 0.08f

    /** Dock composer row fill: the screen at 42% dark / 55% light, WorkspaceMuseDock.swift:35. */
    const val ComposerRowAlphaDark = 0.42f
    const val ComposerRowAlphaLight = 0.55f

    fun tintAlpha(isDark: Boolean): Float = if (isDark) TintAlphaDark else TintAlphaLight
    fun shadowAlpha(isDark: Boolean): Float = if (isDark) ShadowAlphaDark else ShadowAlphaLight
    fun highlightTop(isDark: Boolean): Float = if (isDark) HighlightTopDark else HighlightTopLight
    fun highlightBottom(isDark: Boolean): Float = if (isDark) HighlightBottomDark else HighlightBottomLight
}

/**
 * Composer capsule surface (ComposerCapsuleStyle, ThreadComposerComponents.swift:181-200). The
 * capsule keeps the compact radius in both layouts (:186, applied at :466).
 */
object GoatComposerStyle {
    /** :189 */
    const val BorderAlphaDark = 0.68f
    const val BorderAlphaLight = 0.85f

    /** :190 */
    const val ShadowAlphaDark = 0.30f
    const val ShadowAlphaLight = 0.08f

    /** :191 */
    val ShadowRadiusDark: Dp = 16.dp
    val ShadowRadiusLight: Dp = 12.dp

    /** :192 */
    val ShadowOffsetY: Dp = 4.dp

    /** Pressed action button opacity, ThreadComposerComponents.swift:209. */
    const val PressedAlpha = 0.72f

    /** Surface: grouped card in dark, card in light (:183). */
    fun surface(colors: GoatColorTokens): Color = if (colors.isDark) colors.groupedCard else colors.card
}

/** Locale-resolved chrome type scale with Hangul-safe line heights (>= 1.35x) and Korean >= 600 emphasis. */
@Immutable
data class GoatTypeScale(
    val headerTitle: TextStyle,
    val sectionTitle: TextStyle,
    val rowTitle: TextStyle,
    val body: TextStyle,
    val caption: TextStyle,
    val badge: TextStyle,
    val pill: TextStyle,
    val mono: TextStyle,
    val chip: TextStyle,
    val dockLabel: TextStyle,
    val dockComposer: TextStyle,
    val segment: TextStyle,
    val input: TextStyle,
    val avatar: TextStyle,
)

/**
 * Type scale (iOS `GoatTokens.Typography`, GoatTokens.swift:232-239) on the platform font.
 * Every line height meets >= 1.35x fontSize so Hangul glyphs never clip vertically; call
 * [forLocale] / [scaleForLocale] (or `GoatTheme.type`) for Korean `>= 600` emphasis lift (`INV-07`).
 */
object GoatType {
    private fun style(size: Int, weight: FontWeight, lineHeight: Int, family: FontFamily = FontFamily.SansSerif) =
        TextStyle(fontFamily = family, fontWeight = weight, fontSize = size.sp, lineHeight = lineHeight.sp)

    /** GoatTokens.swift:232 */
    val HeaderTitle: TextStyle = style(18, FontWeight.SemiBold, 26)

    /** GoatTokens.swift:233 */
    val SectionTitle: TextStyle = style(15, FontWeight.SemiBold, 22)

    /** GoatTokens.swift:234 */
    val RowTitle: TextStyle = style(16, FontWeight.Medium, 22)

    /** GoatTokens.swift:235 */
    val Body: TextStyle = style(15, FontWeight.Normal, 22)

    /** GoatTokens.swift:236 */
    val Caption: TextStyle = style(13, FontWeight.Normal, 18)

    /** GoatTokens.swift:237 */
    val Badge: TextStyle = style(12, FontWeight.SemiBold, 18).copy(fontFeatureSettings = "tnum")

    /** GoatTokens.swift:238 */
    val Pill: TextStyle = style(13, FontWeight.Medium, 18)

    /** GoatTokens.swift:239 */
    val Mono: TextStyle = style(13, FontWeight.Normal, 18, FontFamily.Monospace)

    /** Chip label, WorkspaceCardPrimitives.swift:88. */
    val Chip: TextStyle = style(14, FontWeight.Medium, 20)

    /** Dock tab label (medium when selected), WorkspaceRetainedSlots.swift:80. */
    val DockLabel: TextStyle = style(12, FontWeight.Normal, 18)

    /** Dock composer placeholder, WorkspaceMuseDock.swift:28. */
    val DockComposer: TextStyle = style(15, FontWeight.Normal, 22)

    /** Segment label (semibold when active), LibraryTabView.swift:117. */
    val Segment: TextStyle = style(14, FontWeight.Medium, 20)

    /** Search and composer input, WorkspaceTabHeader.swift:166 and ThreadComposerComponents.swift:510. */
    val Input: TextStyle = style(16, FontWeight.Normal, 22)

    /** Header account initials, WorkspaceTabHeader.swift:37. */
    val Avatar: TextStyle = style(16, FontWeight.SemiBold, 22)

    fun forLocale(style: TextStyle, locale: Locale = Locale.getDefault()): TextStyle =
        GoatTokens.applyKoreanTypography(style, locale)

    val DefaultScale: GoatTypeScale = GoatTypeScale(
        headerTitle = HeaderTitle,
        sectionTitle = SectionTitle,
        rowTitle = RowTitle,
        body = Body,
        caption = Caption,
        badge = Badge,
        pill = Pill,
        mono = Mono,
        chip = Chip,
        dockLabel = DockLabel,
        dockComposer = DockComposer,
        segment = Segment,
        input = Input,
        avatar = Avatar,
    )

    fun scaleForLocale(locale: Locale = Locale.getDefault()): GoatTypeScale {
        if (!GoatTokens.isKoreanLocale(locale)) return DefaultScale
        return GoatTypeScale(
            headerTitle = forLocale(HeaderTitle, locale),
            sectionTitle = forLocale(SectionTitle, locale),
            rowTitle = forLocale(RowTitle, locale),
            body = forLocale(Body, locale),
            caption = forLocale(Caption, locale),
            badge = forLocale(Badge, locale),
            pill = forLocale(Pill, locale),
            mono = forLocale(Mono, locale),
            chip = forLocale(Chip, locale),
            dockLabel = forLocale(DockLabel, locale),
            dockComposer = forLocale(DockComposer, locale),
            segment = forLocale(Segment, locale),
            input = forLocale(Input, locale),
            avatar = forLocale(Avatar, locale),
        )
    }
}

/*
 * Derived surface roles (iOS `RNWorkspaceSurfaces`, WorkspaceCardPrimitives.swift:5-29, and the
 * palette extras in GoatTokens.swift:69-82). They derive from the active palette so the six curated
 * palettes and Material You dynamic colour stay consistent.
 */

/** Icon ink (`palette.icon`, GoatTokens.swift:118 / :155). */
val GoatColorTokens.icon: Color get() = foreground

/** Muted icon and placeholder ink (`palette.iconMuted`, GoatTokens.swift:119 / :156). */
val GoatColorTokens.iconMuted: Color get() = foregroundTertiary

/** Hairline divider: the border at 70% (GoatTokens.swift:183). */
val GoatColorTokens.hairline: Color get() = border.copy(alpha = 0.7f)

/** Bottom sheet surface (`palette.sheet`, GoatTokens.swift:111 / :148): the screen colour. */
val GoatColorTokens.sheet: Color get() = screen

/** Dock selected pill (`threadSelected`, WorkspaceCardPrimitives.swift:12-16): white / row-selected. */
val GoatColorTokens.dockSelectedPill: Color get() = if (isDark) navSelectedIndicator else Color.White

/** Inbox decision card (`cardAlt`, WorkspaceCardPrimitives.swift:19-23). */
val GoatColorTokens.cardAlt: Color get() = if (isDark) groupedCard else card

/** Floating chrome tint over content (WorkspaceGlassChrome.swift:19-21). */
val GoatColorTokens.glassTint: Color get() = card.copy(alpha = GoatGlass.tintAlpha(isDark))

/** Floating chrome border (WorkspaceGlassChrome.swift:107). */
val GoatColorTokens.glassBorder: Color get() = border.copy(alpha = GoatGlass.BorderAlpha)
