package si.goat.mobile.features.threads.list

import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.CompositionLocalProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.Beta25TestScreen
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.LocalThreadBesideList

/** The thread list beside an open thread on a tablet. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "en-w411dp-h891dp-xhdpi")
class ThreadsListBesideThreadTest {
    private fun shown(content: @androidx.compose.runtime.Composable () -> Unit, verify: Beta25TestScreen.() -> Unit) {
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val screen = Beta25TestScreen { GoatNativeTheme { CompositionLocalProvider(LocalGoatNavigator provides navigator, content = content) } }
        try { screen.verify() } finally { screen.close(); ShadowLooper.idleMainLooper() }
    }

    private fun row(id: String) = ThreadListV2Entry.ThreadRow(
        thread = ThreadSummary(id = id, title = "Thread $id", projectName = "goat", environmentName = "Mac", updatedRelativeLabel = "5m", environmentId = "mac"),
        variant = if (id == "t2") ThreadListV2RowVariant.SLIM else ThreadListV2RowVariant.CARD, status = ThreadListStatus.READY, statusWord = null,
        workingDurationLabel = null, isUnread = false, isWoke = false, isPinned = false, isSnoozed = false, snoozeWakeLabel = null, timeLabel = "5m", depth = 0,
        providerId = "codex", providerHistory = emptyList(), folderAndOriginLabel = "goat", hasProject = true, lastError = null, searchExcerpt = null,
        showWorktreeGlyph = false, prControl = null, machineLabel = "Mac", hasQueuedMessages = false, showTrailingDivider = false,
    )

    @Test
    fun theOpenThreadIsMarkedInTheListBesideIt() {
        fun marked(open: GoatThreadRef?): List<String> {
            var rows = emptyList<String>()
            shown({
                CompositionLocalProvider(LocalThreadBesideList provides open) {
                    Column { listOf("t1", "t2", "t3").forEach { ThreadListV2Row(row(it), onOpenThread = {}, onOpenPullRequest = {}, onDismissWoke = null) } }
                }
            }) { rows = chosenRows().filter { it.startsWith("Thread ") } }
            return rows
        }
        assertEquals(listOf("Thread t1"), marked(GoatThreadRef("mac", "t1")))
        assertEquals("a slim row too", listOf("Thread t2"), marked(GoatThreadRef("mac", "t2")))
        assertEquals("another computer's thread of that id", emptyList<String>(), marked(GoatThreadRef("mini", "t1")))
        assertEquals("a phone shows no thread beside the list", emptyList<String>(), marked(null))
    }
}
