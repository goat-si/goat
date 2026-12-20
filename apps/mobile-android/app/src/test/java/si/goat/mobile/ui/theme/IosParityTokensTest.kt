package si.goat.mobile.ui.theme

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.designsystem.theme.GoatComposerStyle
import si.goat.mobile.designsystem.theme.GoatGlass
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.cardAlt
import si.goat.mobile.designsystem.theme.dockSelectedPill
import si.goat.mobile.designsystem.theme.glassBorder
import si.goat.mobile.designsystem.theme.glassTint
import si.goat.mobile.designsystem.theme.hairline
import si.goat.mobile.designsystem.theme.iconMuted
import si.goat.mobile.designsystem.theme.sheet

/**
 * Android chrome tokens mirror the native iOS trunk (owner decision 2026-12-19). Each expected
 * value cites its Swift source under apps/mobile-ios/Sources on origin/goat2_native_ios_trunk
 * @ ac3704be4bfd as `<File>.swift:<line>`.
 */
class IosParityTokensTest {

    private fun hex(expected: Long, actual: Color, label: String) =
        assertEquals(label, Color(expected), actual)

    @Test
    fun lightPaletteMirrorsIosLight() {
        val light = GoatTokens.LightColors
        hex(0xFFF1F2F4, light.screen, "screen GoatTokens.swift:107")
        hex(0xFFFDFDFE, light.card, "card GoatTokens.swift:108")
        hex(0xFFEAECF0, light.groupedCard, "groupedCard GoatTokens.swift:109")
        hex(0xFFDCDFE5, light.border, "border GoatTokens.swift:110")
        hex(0xFFE0E4EB, light.navSelectedIndicator, "rowSelected GoatTokens.swift:113")
        hex(0xFF15171B, light.foreground, "foreground GoatTokens.swift:114")
        hex(0xFF363E49, light.foregroundMuted, "foregroundMuted GoatTokens.swift:115")
        hex(0xFF15171B, light.primary, "primary GoatTokens.swift:116")
        hex(0xFFFFFFFF, light.onPrimary, "primaryForeground GoatTokens.swift:117")
        hex(0xFF555E6B, light.iconMuted, "iconMuted GoatTokens.swift:119")
        hex(0xFF115EA6, light.focus, "focus GoatTokens.swift:121")
        hex(0xFF9A4708, light.attention, "attention GoatTokens.swift:123")
        hex(0xFF0F6D43, light.statusOnline, "statusOnline GoatTokens.swift:125")
        hex(0xFFC10007, light.danger, "danger GoatTokens.swift:127")
        hex(0xFF7C3AED, light.prMerged, "prMerged GoatTokens.swift:129")
        hex(0xFF5D5D5D, light.prDraft, "prDraft GoatTokens.swift:131")
    }

    @Test
    fun darkPaletteMirrorsIosDark() {
        val dark = GoatTokens.DarkColors
        hex(0xFF0B0B0D, dark.screen, "screen GoatTokens.swift:144")
        hex(0xFF24262C, dark.card, "card GoatTokens.swift:145")
        hex(0xFF2B2E35, dark.groupedCard, "groupedCard GoatTokens.swift:146")
        hex(0xFF2D3038, dark.border, "border GoatTokens.swift:147")
        hex(0xFF2C3038, dark.navSelectedIndicator, "rowSelected GoatTokens.swift:150")
        hex(0xFFF1F2F5, dark.foreground, "foreground GoatTokens.swift:151")
        hex(0xFFBCC2CF, dark.foregroundMuted, "foregroundMuted GoatTokens.swift:152")
        hex(0xFFF1F2F5, dark.primary, "primary GoatTokens.swift:153")
        hex(0xFF15171B, dark.onPrimary, "primaryForeground GoatTokens.swift:154")
        hex(0xFF9BA3B3, dark.iconMuted, "iconMuted GoatTokens.swift:156")
        // Deviation: iOS focus #339CFF (GoatTokens.swift:157) is lifted to #3DA2FF so the diff hunk
        // header keeps WCAG AA on the lighter iOS dark card (see GoatTokens.DarkFocus).
        hex(0xFF3DA2FF, dark.focus, "focus, iOS #339CFF lifted for AA")
        hex(0xFFFBBF24, dark.attention, "attention GoatTokens.swift:158")
        hex(0xFF34D399, dark.statusOnline, "statusOnline GoatTokens.swift:159")
        hex(0xFFF87171, dark.danger, "danger GoatTokens.swift:161")
        hex(0xFFA78BFA, dark.prMerged, "prMerged GoatTokens.swift:163")
        hex(0xFFA3A3A3, dark.prDraft, "prDraft GoatTokens.swift:165")
    }

    @Test
    fun derivedSurfaceRolesMirrorIos() {
        val light = GoatTokens.LightColors
        val dark = GoatTokens.DarkColors
        // threadSelected, WorkspaceCardPrimitives.swift:12-16
        hex(0xFFFFFFFF, light.dockSelectedPill, "light dock pill")
        hex(0xFF2C3038, dark.dockSelectedPill, "dark dock pill")
        // cardAlt, WorkspaceCardPrimitives.swift:19-23
        hex(0xFFFDFDFE, light.cardAlt, "light cardAlt")
        hex(0xFF2B2E35, dark.cardAlt, "dark cardAlt")
        // sheet, GoatTokens.swift:111 / :148
        hex(0xFFF1F2F4, light.sheet, "light sheet")
        hex(0xFF0B0B0D, dark.sheet, "dark sheet")
        // hairline = border at 70%, GoatTokens.swift:183
        assertEquals(0.7f, light.hairline.alpha, 0.004f)
        assertEquals(light.border.copy(alpha = 1f), light.hairline.copy(alpha = 1f))
        // glass tint = card at 0.72 dark / 0.74 light, WorkspaceGlassChrome.swift:20
        assertEquals(0.74f, light.glassTint.alpha, 0.004f)
        assertEquals(0.72f, dark.glassTint.alpha, 0.004f)
        assertEquals(dark.card.copy(alpha = 1f), dark.glassTint.copy(alpha = 1f))
        // glass border = border at 0.85, WorkspaceGlassChrome.swift:107
        assertEquals(0.85f, light.glassBorder.alpha, 0.004f)
    }

    @Test
    fun glassChromeMirrorsWorkspaceGlassChrome() {
        assertEquals(16.dp, GoatGlass.ShadowRadius) // WorkspaceGlassChrome.swift:15
        assertEquals(8.dp, GoatGlass.ShadowOffsetY) // WorkspaceGlassChrome.swift:16
        assertEquals(0.36f, GoatGlass.shadowAlpha(isDark = true)) // WorkspaceGlassChrome.swift:12
        assertEquals(0.08f, GoatGlass.shadowAlpha(isDark = false))
        assertEquals(0.72f, GoatGlass.tintAlpha(isDark = true)) // WorkspaceGlassChrome.swift:20
        assertEquals(0.74f, GoatGlass.tintAlpha(isDark = false))
        assertEquals(0.22f, GoatGlass.highlightTop(isDark = true)) // WorkspaceGlassChrome.swift:28
        assertEquals(0.9f, GoatGlass.highlightTop(isDark = false))
        assertEquals(0.04f, GoatGlass.highlightBottom(isDark = true)) // WorkspaceGlassChrome.swift:29
        assertEquals(0.25f, GoatGlass.highlightBottom(isDark = false))
        assertEquals(0.75.dp, GoatGlass.HighlightWidth) // WorkspaceGlassChrome.swift:112
        assertEquals(4.dp, GoatGlass.PillShadowRadius) // WorkspaceRetainedSlots.swift:93
        assertEquals(1.dp, GoatGlass.PillShadowOffsetY)
        assertEquals(0.28f, GoatGlass.PillShadowAlphaDark)
        assertEquals(0.42f, GoatGlass.ComposerRowAlphaDark) // WorkspaceMuseDock.swift:35
        assertEquals(0.55f, GoatGlass.ComposerRowAlphaLight)
    }

    @Test
    fun radiiMirrorIos() {
        assertEquals(16.dp, GoatRadius.Card) // GoatTokens.swift:191
        assertEquals(22.dp, GoatRadius.ExpandedCard) // GoatTokens.swift:193
        assertEquals(24.dp, GoatRadius.PairingCard) // GoatTokens.swift:195
        assertEquals(30.dp, GoatRadius.Dock) // WorkspaceMuseDock.swift:56
        assertEquals(28.dp, GoatRadius.DockWithComposer) // WorkspaceMuseDock.swift:56
        assertEquals(27.dp, GoatRadius.ComposerCompact) // GoatTokens.swift:199
        assertEquals(31.dp, GoatRadius.ComposerMultiline) // GoatTokens.swift:201
        assertEquals(16.dp, GoatRadius.Chip) // WorkspaceCardPrimitives.swift:59
        assertEquals(24.dp, GoatRadius.InsetSection) // WorkspaceCardPrimitives.swift:139
        assertEquals(20.dp, GoatRadius.InboxCard) // WorkspaceCardPrimitives.swift:157
        assertEquals(12.dp, GoatRadius.SegmentedTrack) // LibraryTabView.swift:130
        assertEquals(8.dp, GoatRadius.Segment) // LibraryTabView.swift:121
        assertEquals(24.dp, GoatRadius.SearchField) // WorkspaceTabHeader.swift:201
        assertEquals(20.dp, GoatRadius.Sheet) // ComposerPickerState.swift:418
        assertEquals(GoatRadius.Sheet, GoatTokens.SheetRadius)
        assertEquals(GoatRadius.Card, GoatTokens.CardRadius)
    }

    @Test
    fun layoutMirrorsIosWithTheAndroidTouchFloor() {
        assertEquals(48.dp, GoatLayout.MinTouchTarget) // Android floor; iOS 44pt GoatTokens.swift:208
        assertEquals(GoatLayout.MinTouchTarget, GoatTokens.MinTouchTarget)
        assertEquals(52.dp, GoatLayout.HeaderHeight) // GoatTokens.swift:210
        assertEquals(16.dp, GoatLayout.ScreenHorizontalPadding) // GoatTokens.swift:212
        assertEquals(38.dp, GoatLayout.HeaderActionButtonSize) // GoatTokens.swift:214
        assertEquals(18.dp, GoatLayout.HeaderIconSize) // GoatTokens.swift:216
        assertEquals(8.dp, GoatLayout.AttentionDotSize) // GoatTokens.swift:218
        assertEquals(14.dp, GoatLayout.CardPadding) // GoatTokens.swift:222
        assertEquals(12.dp, GoatLayout.SectionSpacing) // GoatTokens.swift:224
        assertEquals(1.dp, GoatLayout.BorderWidth) // GoatTokens.swift:226
        assertEquals(0.5.dp, GoatLayout.HairlineWidth) // GoatTokens.swift:228
        assertEquals(7.dp, GoatLayout.DockPadding) // WorkspaceMuseDock.swift:53
        assertEquals(6.dp, GoatLayout.DockRowSpacing) // WorkspaceMuseDock.swift:16
        assertEquals(14.dp, GoatLayout.DockHorizontalInset) // WorkspaceShellView.swift:173
        assertEquals(20.dp, GoatLayout.DockGlyphSize) // WorkspaceRetainedSlots.swift:71
        assertEquals(48.dp, GoatLayout.DockItemMinHeight) // WorkspaceRetainedSlots.swift:85
        assertEquals(32.dp, GoatLayout.ChipMinHeight) // WorkspaceCardPrimitives.swift:63
        assertEquals(4.dp, GoatLayout.SegmentedPadding) // LibraryTabView.swift:107, :128
        assertEquals(48.dp, GoatLayout.SearchFieldHeight) // WorkspaceTabHeader.swift:199
        assertEquals(32.dp, GoatLayout.ComposerActionCircle) // ThreadComposerComponents.swift:156
        assertEquals(11.dp, GoatLayout.ComposerStopSquare) // ThreadComposerComponents.swift:157
        assertEquals(2.5.dp, GoatLayout.ComposerStopSquareRadius) // ThreadComposerComponents.swift:158
        assertEquals(12.dp, GoatLayout.ComposerScreenInset) // ThreadComposerComponents.swift:159
        // The segmented track stays at the Android touch floor: 40dp segment + 2 x 4dp padding.
        assertEquals(GoatLayout.MinTouchTarget, GoatLayout.SegmentMinHeight + GoatLayout.SegmentedPadding * 2)
    }

    @Test
    fun composerCapsuleMirrorsComposerCapsuleStyle() {
        // ThreadComposerComponents.swift:183-192
        val light = GoatTokens.LightColors
        val dark = GoatTokens.DarkColors
        assertEquals(light.card, GoatComposerStyle.surface(light))
        assertEquals(dark.groupedCard, GoatComposerStyle.surface(dark))
        assertEquals(0.68f, GoatComposerStyle.BorderAlphaDark)
        assertEquals(0.85f, GoatComposerStyle.BorderAlphaLight)
        assertEquals(0.30f, GoatComposerStyle.ShadowAlphaDark)
        assertEquals(0.08f, GoatComposerStyle.ShadowAlphaLight)
        assertEquals(16.dp, GoatComposerStyle.ShadowRadiusDark)
        assertEquals(12.dp, GoatComposerStyle.ShadowRadiusLight)
        assertEquals(4.dp, GoatComposerStyle.ShadowOffsetY)
    }

    @Test
    fun typeScaleMirrorsIosTypography() {
        // GoatTokens.swift:232-239
        assertEquals(18.sp, GoatType.HeaderTitle.fontSize)
        assertEquals(FontWeight.SemiBold, GoatType.HeaderTitle.fontWeight)
        assertEquals(15.sp, GoatType.SectionTitle.fontSize)
        assertEquals(FontWeight.SemiBold, GoatType.SectionTitle.fontWeight)
        assertEquals(16.sp, GoatType.RowTitle.fontSize)
        assertEquals(FontWeight.Medium, GoatType.RowTitle.fontWeight)
        assertEquals(15.sp, GoatType.Body.fontSize)
        assertEquals(13.sp, GoatType.Caption.fontSize)
        assertEquals(12.sp, GoatType.Badge.fontSize)
        assertEquals(FontWeight.SemiBold, GoatType.Badge.fontWeight)
        assertEquals(13.sp, GoatType.Pill.fontSize)
        assertEquals(FontWeight.Medium, GoatType.Pill.fontWeight)
        assertEquals(13.sp, GoatType.Mono.fontSize)
        assertEquals(14.sp, GoatType.Chip.fontSize) // WorkspaceCardPrimitives.swift:88
        assertEquals(12.sp, GoatType.DockLabel.fontSize) // WorkspaceRetainedSlots.swift:80
        assertEquals(15.sp, GoatType.DockComposer.fontSize) // WorkspaceMuseDock.swift:28
        assertEquals(14.sp, GoatType.Segment.fontSize) // LibraryTabView.swift:117
        assertEquals(16.sp, GoatType.Input.fontSize) // WorkspaceTabHeader.swift:166
        assertEquals(16.sp, GoatType.Avatar.fontSize) // WorkspaceTabHeader.swift:37
        // Material slots the existing screens read follow the same scale.
        assertEquals(GoatType.HeaderTitle.fontSize, GoatTokens.TypographySet.titleLarge.fontSize)
        assertEquals(GoatType.SectionTitle.fontSize, GoatTokens.TypographySet.titleMedium.fontSize)
        assertEquals(GoatType.Body.fontSize, GoatTokens.TypographySet.bodyLarge.fontSize)
    }
}
