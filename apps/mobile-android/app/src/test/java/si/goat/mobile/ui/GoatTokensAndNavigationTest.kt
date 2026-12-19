package si.goat.mobile.ui

import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.PairingState
import si.goat.mobile.core.PenChannel
import si.goat.mobile.core.ThreadFeedItem
import si.goat.mobile.core.ThreadMessageKind
import si.goat.mobile.core.UnboundGoatCoreClient
import si.goat.mobile.ui.theme.GoatTokens
import si.goat.mobile.ui.workspace.WorkspaceTab
import si.goat.mobile.ui.workspace.WorkspaceWindowLayout

class GoatTokensAndNavigationTest {

    @Test
    fun enforcesNeutralInkPrimaryControlsAndNonBlackDarkCanvas() {
        assertEquals(Color(0xFF15171B), GoatTokens.LightColors.primary)
        assertEquals(Color(0xFFF1F2F5), GoatTokens.DarkColors.primary)

        // Zero pure #000000 dark surfaces
        assertNotEquals(Color.Black, GoatTokens.DarkColors.screen)
        // Recessed Precision surfaces (Wave 7B, RecessedPrecisionTokensTest holds the full set)
        assertEquals(Color(0xFF0B0B0D), GoatTokens.DarkColors.screen)
        assertEquals(Color(0xFF24262C), GoatTokens.DarkColors.card)
        assertEquals(Color(0xFF2B2E35), GoatTokens.DarkColors.groupedCard)
        assertEquals(Color(0xFF2D3038), GoatTokens.DarkColors.border)

        // Recessed Precision light surfaces & semantic hues
        assertEquals(Color(0xFFF1F2F4), GoatTokens.LightColors.screen)
        assertEquals(Color(0xFFFDFDFE), GoatTokens.LightColors.card)
        assertEquals(Color(0xFFC10007), GoatTokens.LightColors.danger)
        assertEquals(Color(0xFFC10007), GoatTokens.LightColors.prClosed)
        assertEquals(Color(0xFF7C3AED), GoatTokens.LightColors.prMerged)
        assertNotEquals(Color.Transparent, GoatTokens.LightColors.prDraft)
        assertNotEquals(Color.Transparent, GoatTokens.DarkColors.prDraft)

        // Semantic hues strictly match specification
        assertEquals(Color(0xFF115EA6), GoatTokens.LightColors.focus)
        assertEquals(Color(0xFF3DA2FF), GoatTokens.DarkColors.focus)
        assertEquals(Color(0xFF9A4708), GoatTokens.LightColors.attention)
        assertEquals(Color(0xFFFBBF24), GoatTokens.DarkColors.attention)
        assertEquals(Color(0xFF0F6D43), GoatTokens.LightColors.statusOnline)
        assertEquals(Color(0xFF34D399), GoatTokens.DarkColors.statusOnline)

        // M4-A Diff & Terminal tokens match iOS SSOT GoatTokens.swift 1:1
        assertEquals(Color(0xFF047857), GoatTokens.LightColors.diffAddForeground)
        assertEquals(Color(0xFFECFDF5), GoatTokens.LightColors.diffAddSurface)
        assertEquals(Color(0xFFB91C1C), GoatTokens.LightColors.diffRemoveForeground)
        assertEquals(Color(0xFFFEF2F2), GoatTokens.LightColors.diffRemoveSurface)
        assertEquals(Color(0xFF0169CC), GoatTokens.LightColors.diffHunkForeground)
        assertEquals(Color(0xFFEFF6FF), GoatTokens.LightColors.diffHunkSurface)
        assertEquals(Color(0xFF34D399), GoatTokens.DarkColors.diffAddForeground)
        assertEquals(Color(0xFF132A22), GoatTokens.DarkColors.diffAddSurface)
        assertEquals(Color(0xFFF87171), GoatTokens.DarkColors.diffRemoveForeground)
        assertEquals(Color(0xFF30181A), GoatTokens.DarkColors.diffRemoveSurface)
        assertEquals(Color(0xFF60A5FA), GoatTokens.DarkColors.diffHunkForeground)
        assertEquals(Color(0xFF192433), GoatTokens.DarkColors.diffHunkSurface)
        assertEquals(Color(0xFF16171A), GoatTokens.LightColors.terminalCanvas)
        assertEquals(Color(0xFF101013), GoatTokens.DarkColors.terminalCanvas)
        assertNotEquals(Color.Black, GoatTokens.DarkColors.terminalCanvas)
    }

    @Test
    fun dynamicColorMappingPreservesNeutralInkControlsAndNonBlackDarkScreen() {
        val vividDynamicDark = darkColorScheme(
            primary = Color(0xFFFF00AA),
            onPrimary = Color(0xFF000000),
            background = Color.Black,
            surfaceContainerLow = Color.Black,
            surfaceContainerHigh = Color(0xFF292B30),
        )
        val mappedDark = GoatTokens.applyDynamicColor(vividDynamicDark, darkTheme = true)
        assertEquals(GoatTokens.DarkPrimaryInk, mappedDark.primary)
        assertEquals(GoatTokens.DarkScreen, mappedDark.screen)
        assertEquals(GoatTokens.DarkCard, mappedDark.card)
        assertEquals(GoatTokens.DarkColors.switchActiveTrack, mappedDark.switchActiveTrack)

        val vividDynamicLight = lightColorScheme(
            primary = Color(0xFF0055FF),
            background = Color(0xFFFAF9FC),
            surfaceContainerLow = Color(0xFFFFFFFF),
            surfaceContainerHigh = Color(0xFFEFEEF4),
        )
        val mappedLight = GoatTokens.applyDynamicColor(vividDynamicLight, darkTheme = false)
        assertEquals(GoatTokens.LightPrimaryInk, mappedLight.primary)
        assertEquals(GoatTokens.LightColors.switchActiveTrack, mappedLight.switchActiveTrack)
    }

    @Test
    fun enforcesGeometryTouchTargetsAndTabularNumerals() {
        assertEquals(48.dp, GoatTokens.MinTouchTarget)
        assertEquals(52.dp, GoatTokens.HeaderRowHeight)
        assertEquals(16.dp, GoatTokens.CardRadius)
        assertEquals(20.dp, GoatTokens.SheetRadius) // iOS ComposerPickerState.swift:418
        assertEquals("tnum", GoatTokens.TabularNumericStyle.fontFeatureSettings)
        assertEquals("tnum", GoatTokens.TypographySet.labelMedium.fontFeatureSettings)
    }

    @Test
    fun preservesFourFixedTabsAndInboxAttentionBadgeRule() {
        assertEquals(
            listOf(
                WorkspaceTab.BOTS,
                WorkspaceTab.THREADS,
                WorkspaceTab.INBOX,
                WorkspaceTab.LIBRARY,
            ),
            WorkspaceTab.FIXED_ORDER,
        )

        assertFalse(WorkspaceTab.INBOX.showsAttentionBadge(0))
        assertTrue(WorkspaceTab.INBOX.showsAttentionBadge(1))
        assertTrue(WorkspaceTab.INBOX.showsAttentionBadge(5))
        assertFalse(WorkspaceTab.BOTS.showsAttentionBadge(3))
        assertFalse(WorkspaceTab.THREADS.showsAttentionBadge(3))
        assertFalse(WorkspaceTab.LIBRARY.showsAttentionBadge(3))
    }

    @Test
    fun adaptiveWindowBreakpointsFollowMaterial3Thresholds() {
        assertEquals(WorkspaceWindowLayout.COMPACT, WorkspaceWindowLayout.fromWidth(360.dp))
        assertEquals(WorkspaceWindowLayout.COMPACT, WorkspaceWindowLayout.fromWidth(599.dp))
        assertEquals(WorkspaceWindowLayout.MEDIUM, WorkspaceWindowLayout.fromWidth(600.dp))
        assertEquals(WorkspaceWindowLayout.MEDIUM, WorkspaceWindowLayout.fromWidth(839.dp))
        assertEquals(WorkspaceWindowLayout.EXPANDED, WorkspaceWindowLayout.fromWidth(840.dp))
        assertEquals(WorkspaceWindowLayout.EXPANDED, WorkspaceWindowLayout.fromWidth(1200.dp))

        assertFalse(WorkspaceWindowLayout.COMPACT.usesNavigationRail)
        assertTrue(WorkspaceWindowLayout.MEDIUM.usesNavigationRail)
        assertFalse(WorkspaceWindowLayout.MEDIUM.usesWideRail)
        assertTrue(WorkspaceWindowLayout.EXPANDED.usesWideRail)
        assertTrue(WorkspaceWindowLayout.EXPANDED.showsSplitDetailPane)
    }

    @Test
    fun penChannelAndUnboundCoreClientAreExplicitAndHonest() = runTest {
        assertEquals(PenChannel.RELEASE, PenChannel.fromBuildConfig("release"))
        assertEquals(PenChannel.DEV, PenChannel.fromBuildConfig("dev"))

        val client = UnboundGoatCoreClient(penChannel = PenChannel.RELEASE)
        assertTrue(client.workspace.value.connectionState is CoreConnectionState.Unbound)
        assertTrue(client.pairingState.value is PairingState.Unbound)
        assertTrue(client.refreshWorkspace() is CoreActionResult.Unavailable)
        assertTrue(client.submitPairingLink("   ") is CoreActionResult.Rejected)
        assertTrue(client.submitPairingLink("goat2-native://pair?code=123") is CoreActionResult.Unavailable)
        assertTrue(client.sendMessage("t1", "") is CoreActionResult.Rejected)
        assertTrue(client.sendMessage("t1", "hello") is CoreActionResult.Unavailable)

        val userItem = ThreadFeedItem("42", ThreadMessageKind.USER, "You", "Hi", "now")
        val toolItem = ThreadFeedItem("42", ThreadMessageKind.TOOL, "Tool", "ok", "now")
        assertNotEquals(userItem.compositeKey, toolItem.compositeKey)
        assertEquals("user:42", userItem.compositeKey)
        assertEquals("tool:42", toolItem.compositeKey)
    }
}
