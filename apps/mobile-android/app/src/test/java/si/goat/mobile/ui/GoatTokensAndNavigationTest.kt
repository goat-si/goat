package si.goat.mobile.ui

import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.ui.graphics.Color
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.navigation.WorkspaceTab

class GoatTokensAndNavigationTest {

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
