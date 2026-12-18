package expo.modules.goatnativecontrols

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class GoatWorkspaceNavigationLayoutTest {
  @Test
  fun horizontalFold292dpBandScrollsWithoutClippingSettings() {
    // 292dp fold band minus 56dp header and 8dp bottom inset -> 228dp destination viewport.
    val layout = computeRailVerticalLayout(
      availableHeightDp = 228f,
      compactRail = true,
      hasNewThread = true,
      primaryTabCount = 4,
      hasSettings = true,
    )
    // 46dp FAB + 8dp compact top gap + 5 * 48dp touch rows = 294dp > 228dp -> scrolls cleanly.
    assertEquals(8f, layout.topGapDp)
    assertEquals(294f, layout.contentHeightDp)
    assertEquals(0f, layout.bottomSpacerDp)
    assertTrue(layout.scrolls)
  }

  @Test
  fun tallTabletPinsSettingsToBottomWithPositiveSpacer() {
    val layout = computeRailVerticalLayout(
      availableHeightDp = 700f,
      compactRail = false,
      hasNewThread = true,
      primaryTabCount = 4,
      hasSettings = true,
    )
    // 58dp FAB + 20dp top gap + 5 * 52dp rows = 338dp -> 362dp spacer pins Settings to bottom.
    assertEquals(20f, layout.topGapDp)
    assertEquals(338f, layout.contentHeightDp)
    assertEquals(362f, layout.bottomSpacerDp)
    assertFalse(layout.scrolls)
  }

  @Test
  fun labelFontFloorNeverDropsBelow12spAcrossTextScales() {
    assertEquals(12f, resolveNavigationLabelMaxSp(12f, 0.7f))
    assertEquals(12f, resolveNavigationLabelMaxSp(12f, 1.0f))
    assertEquals(16.8f, resolveNavigationLabelMaxSp(12f, 1.4f), 0.01f)
    assertEquals(12f, resolveNavigationLabelMaxSp(14f, 0.7f))
    assertEquals(14f, resolveNavigationLabelMaxSp(14f, 1.0f))
    assertEquals(19.6f, resolveNavigationLabelMaxSp(14f, 1.4f), 0.01f)
  }

  @Test
  fun badgeColorsPreferSemanticTokensAndNeverFallbackToBlue() {
    val customContainer = 0xFF9A4708.toInt()
    val customContent = 0xFFFFFFFF.toInt()
    assertEquals(
      customContainer to customContent,
      resolveNavigationBadgeColors(dark = false, attentionColor = customContainer, attentionContentColor = customContent),
    )

    val (lightContainer, lightContent) = resolveNavigationBadgeColors(dark = false, attentionColor = 0, attentionContentColor = 0)
    assertEquals(RECESSED_ATTENTION_LIGHT_CONTAINER, lightContainer)
    assertEquals(RECESSED_ATTENTION_LIGHT_CONTENT, lightContent)

    val (darkContainer, darkContent) = resolveNavigationBadgeColors(dark = true, attentionColor = 0, attentionContentColor = 0)
    assertEquals(RECESSED_ATTENTION_DARK_CONTAINER, darkContainer)
    assertEquals(RECESSED_ATTENTION_DARK_CONTENT, darkContent)
  }
}
