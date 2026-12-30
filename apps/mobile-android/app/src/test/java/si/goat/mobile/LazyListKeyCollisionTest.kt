// discipline-allow: test-no-duplicate-sibling-file One crash rule over screens of four feature packages, no sibling suite owns it.
// discipline-allow: test-bloat-ratio Fatal crash regressions of four screens, whose production files are in other folders.
package si.goat.mobile

import android.app.Application
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import java.time.ZoneOffset
import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotStepsOpenState
import si.goat.mobile.features.bots.chat.GoatBotTimeline
import si.goat.mobile.features.bots.chat.GoatBotTranscript
import si.goat.mobile.features.bots.chat.GoatBotTranscriptState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.files.FilesBrowserScreen
import si.goat.mobile.features.devtools.worktrees.LiveWorktreeInventoryCalls
import si.goat.mobile.features.devtools.worktrees.WorktreeInventoryScreen
import si.goat.mobile.features.devtools.worktrees.WorktreeInventoryViewModel
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.prs.data.PullRequestLabelCandidate
import si.goat.mobile.features.prs.data.PullRequestLabelCandidateList
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.sheets.PullRequestLabelsBody
import si.goat.mobile.features.prs.sheets.PullRequestLabelsStateHolder
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Two rows with one key end the app, so nothing a host names may repeat a key or meet one of the screen's own. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h1400dp", application = Application::class)
class LazyListKeyCollisionTest {
    private val scope = CoroutineScope(Dispatchers.Unconfined)

    private class Host(private val method: String, private val answer: String) : GoatCoreClient by PreviewGoatCoreClient(), LiveViewHostRpc {
        override val liveViewDispatcher = Dispatchers.Unconfined
        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?) =
            CoreValueResult.Success(if (method == this.method) answer else "{}")
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
        override suspend fun loadPullRequestLabelCandidates(ref: PullRequestRef) = CoreValueResult.Success(
            PullRequestLabelCandidateList(
                listOf("notices" to false, "truncated" to false, "bug" to false, "bug" to true).map { (name, on) -> PullRequestLabelCandidate(name, null, null, on) },
                truncated = true,
            ),
        )
    }

    private fun drawn(content: @Composable () -> Unit, check: (Beta25TestScreen) -> Unit) {
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val screen = Beta25TestScreen { GoatNativeTheme { CompositionLocalProvider(LocalGoatNavigator provides navigator) { content() } } }
        try { check(screen) } finally { screen.close() }
    }

    private fun Beta25TestScreen.count(text: String) = texts().count { it == text }

    @Test
    fun labelsNamedLikeTheScreensOwnRowsAndRepeatedLabels() {
        val holder = PullRequestLabelsStateHolder(Host("", ""), PullRequestTarget("env", "p", "o/r", 1), scope, Dispatchers.Unconfined)
        val state = holder.uiState.value.copy(readOnlyReason = "Read only")
        drawn({ PullRequestLabelsBody(state, {}, {}, {}, {}) }) { screen ->
            assertEquals(listOf(1, 1, 1, 1), listOf("Read only", "notices", "truncated", "bug").map { screen.count(it) })
        }
        assertEquals("the applied one stands for both", listOf(true), state.candidates.filter { it.name == "bug" }.map(state::isSelected))
    }

    @Test
    fun repeatedWorktreesAndSnapshotsOfOneCommit() {
        fun snapshot(sha: String, reason: String) = """{"threadId":"t","worktreePath":"/w/old","snapshotSha":"$sha","reason":"$reason"}"""
        val snapshots = listOf(snapshot("abc", "first"), snapshot("abc", "second"), snapshot("abc", "second"), snapshot("", "third"), snapshot("", "fourth"))
        val rows = """{"path":"/w/one","branch":"one"},{"path":"/w/one","branch":"one"},{"path":"snapshots-header","branch":"two"}"""
        val host = Host("list_worktrees", """{"worktreeInventory":{"worktrees":[$rows],"snapshots":[${snapshots.joinToString()}]}}""")
        val model = WorktreeInventoryViewModel(LiveWorktreeInventoryCalls(host as LiveViewHostRpc), "env", scope = scope)
        drawn({ WorktreeInventoryScreen(model, {}) }) { screen ->
            assertEquals(List(6) { 1 }, listOf("one", "two", "first", "second", "third", "fourth").map { screen.count(it) })
        }
    }

    @Test
    fun repeatedAndNamelessFileMatches() {
        val matches = listOf("src/Main.kt", "src/Main.kt", "", "").joinToString { """{"path":"$it"}""" }
        val host = Host("workspace_search_entries", """{"workspaceSearchEntries":{"entries":[$matches]}}""")
        drawn({ FilesBrowserScreen(null, host, {}, environmentId = "env", cwd = "/w") }) { screen ->
            screen.type("main")
            assertTrue("found in ${screen.texts()}", screen.settleUntil { screen.has("Main.kt") })
            assertEquals(1, screen.count("Main.kt"))
        }
    }

    @Test
    fun aSettledBotReplyWithTheIdOfTheOneBeingWritten() {
        val rows = GoatBotTimeline.build(listOf(GoatBotEntry.Bot("streaming-t", "Settled", 1L)), ZoneOffset.UTC, 2L, Locale.US)
        val transcript = GoatBotTranscriptState(settledRows = rows, hasStreaming = true, streamingId = "streaming-t")
        val writing = MutableStateFlow<GoatBotEntry.Bot?>(GoatBotEntry.Bot("streaming-t", "Writing", 2L))
        drawn({
            GoatBotTranscript(
                transcript, writing, "GOAT Bot", null, {}, null, null, { _, _ -> }, { _, _ -> }, { _, _ -> }, { _, _ -> }, { _, _ -> }, {}, {}, {},
                onRecordVisit = {}, stepsOpenState = GoatBotStepsOpenState(), conversationKey = "c",
            )
        }) { screen -> assertEquals(listOf(1, 1), listOf("Settled", "Writing").map { screen.count(it) }) }
    }
}
