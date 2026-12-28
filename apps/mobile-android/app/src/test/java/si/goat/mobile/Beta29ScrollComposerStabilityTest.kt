package si.goat.mobile

import si.goat.mobile.features.threads.detail.ThreadOpenStore
import android.view.MotionEvent
import android.view.InputDevice
import android.os.SystemClock
import si.goat.mobile.features.threads.detail.forComposer
import si.goat.mobile.features.threads.detail.ComposerConnectionPhase
import si.goat.mobile.features.threads.detail.ThreadComposerSends
import si.goat.mobile.features.threads.detail.ThreadFeedAnchor
import si.goat.mobile.features.threads.InlineDecisionState
import si.goat.mobile.features.threads.InlineApprovalPayload
import si.goat.mobile.features.threads.AttachmentKind
import androidx.compose.runtime.key
import android.os.Looper
import android.view.Choreographer
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import androidx.activity.compose.setContent
import androidx.compose.foundation.MutatePriority
import androidx.compose.foundation.gestures.ScrollScope
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import androidx.test.platform.app.InstrumentationRegistry
import java.time.Duration
import kotlin.random.Random
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.AcceptedRequestIds
import si.goat.mobile.features.threads.detail.SentRequests
import si.goat.mobile.features.threads.detail.ThreadComposerBar
import si.goat.mobile.features.threads.detail.ThreadContentPresentation
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedEndFollow
import si.goat.mobile.features.threads.detail.ThreadFeedList
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.threads.detail.onThreadComposerBarComposeForTests
import si.goat.mobile.features.threads.detail.onThreadComposerSectionComposeForTests
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.preview.PreviewRichContentHost

/**
 * The open thread while an agent works (AND-B29-L4): a reader stays where he is, the end is followed without a jump, and typing
 * leaves the messages alone. Every check looks at each frame, because a jump that is put right one frame later is still seen.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta29scroll"])
class Beta29ScrollComposerStabilityTest : Beta23BranchingHarness() {

    @After
    fun forgetObservers() {
        onThreadComposerSectionComposeForTests = null
        onThreadComposerBarComposeForTests = null
    }

    // ---- Rows ----

    private fun message(id: String, kind: ThreadMessageKind, text: String, key: String = "message:$id") = ThreadFeedRow.Message(
        key, ThreadFeedMessage(ThreadFeedItem(id, kind, "", text, "now", runId = "r1", createdAtEpochMs = 1), runId = "r1", createdAt = 1),
        showsAssistantMeta = false,
    )
    private fun user(id: String) = message(id, ThreadMessageKind.USER, "Message $id")
    private fun answer(id: String, text: String = "Answer $id") = message(id, ThreadMessageKind.ASSISTANT, text)
    private fun history(count: Int) = (1..count).map { if (it % 2 == 0) answer("h$it") else user("h$it") }
    private fun paragraphs(count: Int) = (1..count).joinToString("\n\n") { "Paragraph $it of a long reply that fills a line." }

    private fun actions() = ThreadFeedActions(
        onToggleRunFold = {}, onToggleWorkGroup = {}, onToggleWorkRow = { _, _ -> }, onCopy = {}, onRetryLoad = null,
        onRetryPending = {}, onCancelPending = {}, onEditPending = {}, onFork = null, onOpenThread = null,
    )

    private fun feed(state: LazyListState, rows: () -> List<ThreadFeedRow>, verify: Stage.() -> Unit) = feed({ state }, ThreadFeedAnchor(), rows, verify)

    private fun feed(state: () -> LazyListState, anchor: ThreadFeedAnchor, rows: () -> List<ThreadFeedRow>, verify: Stage.() -> Unit) = stage(
        {
            val text = remember { mutableStateOf("") }
            CompositionLocalProvider(LocalRichContentScope provides RichContentScope(PreviewRichContentHost(), env, rawThread, "Mac")) {
                Box(Modifier.height(500.dp)) {
                    key(state()) {
                        ThreadFeedList(rows(), ThreadContentPresentation.Ready(), state(), text, actions(), hasFloatingChips = false, anchor = anchor)
                    }
                }
            }
        },
        verify,
    )

    private fun LazyListState.place() = firstVisibleItemIndex to firstVisibleItemScrollOffset
    private fun LazyListState.row(index: Int) = layoutInfo.visibleItemsInfo.first { it.index == index }
    /** Where the lower edge of a row is, counted from the lower end of the list. */
    private fun LazyListState.lowerEdgeOf(key: String) = layoutInfo.visibleItemsInfo.firstOrNull { it.key == key }?.offset
    private fun LazyListState.upperEdgeOf(index: Int) = row(index).let { it.offset + it.size }

    // ---- 1. A reader who scrolled up ----

    @Test
    fun rowsThatFoldUnderAReaderDoNotMoveWhatHeReads() {
        val state = LazyListState()
        val old = history(40)
        // Enough steps that the scroll below ends among them. A step of a running turn is one line with no footer.
        var rows by mutableStateOf(old + (1..30).map { answer("w$it", "Step $it") })
        feed(state, { rows }) {
            state.dispatchRawDelta(1_100f)
            frames(6)
            val cut = state.row(state.firstVisibleItemIndex).key as String
            assertTrue("The lower edge cuts a step: $cut", cut.startsWith("message:w"))
            val before = requireNotNull(state.lowerEdgeOf("message:h40")) { "h40 is on screen" }
            rows = old + answer("fold", "Worked for 2 min") + answer("done", paragraphs(20))
            assertEquals("Nothing on screen moves in any frame", List(8) { before }, sample(8) { state.lowerEdgeOf("message:h40") })
            // With less than a screen of newer rows left, the end of the list is the only place there is.
            rows = old + answer("fold", "Worked for 2 min")
            assertEquals(List(4) { 0 to 0 }, sample(4) { state.place() })
        }
    }

    @Test
    fun aRepeatedKeyDoesNotPullAReaderToTheEnd() {
        val state = LazyListState()
        fun card(text: String) = message("card", ThreadMessageKind.ASSISTANT, text, key = "mcp-app:card")
        val old = history(20) + card("The card") + (1..12).map { user("n$it") }
        var rows by mutableStateOf(old)
        feed(state, { rows }) {
            state.scrollTo(12)
            assertEquals("The card is the row at the lower edge", "mcp-app:card", state.row(12).key)
            rows = old + card("The card, again")
            assertEquals("The reader stays at the first card", List(8) { 13 }, sample(8) { state.firstVisibleItemIndex })
        }
    }

    @Test
    fun aBurstOfRowsKeepsTheReader() {
        val state = LazyListState()
        var rows by mutableStateOf(history(60))
        feed(state, { rows }) {
            state.scrollTo(30)
            val key = state.row(30).key as String
            val before = state.lowerEdgeOf(key)
            repeat(4) { burst ->
                rows = rows + (1..200).map { answer("b$burst-$it", "Tool $it") }
                assertEquals("Burst $burst", List(4) { before }, sample(4) { state.lowerEdgeOf(key) })
            }
        }
    }

    @Test
    fun aListThatIsEmptyForAMomentKeepsTheReader() {
        val state = LazyListState()
        val all = history(60)
        var rows by mutableStateOf(all)
        feed(state, { rows }) {
            state.scrollTo(25)
            val key = state.row(25).key as String
            val before = state.lowerEdgeOf(key)
            rows = emptyList()
            frames(6)
            rows = all + answer("new")
            assertEquals("Back at the same row from the first frame", List(6) { before }, sample(6) { state.lowerEdgeOf(key) })
        }
    }

    @Test
    fun anOpenedThreadKeepsThePlaceInsideATallAnswer() {
        val state = LazyListState(0, 700)
        feed(state, { listOf(user("m1"), answer("a1", paragraphs(60))) }) {
            frames(8)
            assertEquals(0 to 700, state.place())
        }
    }

    @Test
    fun aReplyThatGrowsWhileAFingerIsDownDoesNotMoveTheWords() {
        val state = LazyListState()
        var rows by mutableStateOf(listOf(user("m1"), answer("a1", paragraphs(60))))
        feed(state, { rows }) {
            state.drag {
                scrollBy(500f)
                frames(3)
                val before = state.upperEdgeOf(0)
                val seen = (61..75).flatMap { count ->
                    rows = listOf(user("m1"), answer("a1", paragraphs(count)))
                    sample(2) { state.upperEdgeOf(0) }
                }
                assertEquals("The words stay under the finger", List(30) { before }, seen)
                release()
                assertEquals("and stay when it is lifted", List(8) { before }, sample(8) { state.upperEdgeOf(0) })
                assertTrue("The reply did grow", state.row(0).size > before + 500)
            }
        }
    }

    @Test
    fun aReplyAboveAWaitingMessageGrowsWithoutMovingTheReader() {
        val state = LazyListState()
        fun rows(count: Int) = listOf(user("m1"), answer("a1", paragraphs(count)), user("waiting"))
        var rows by mutableStateOf(rows(60))
        feed(state, { rows }) {
            state.dispatchRawDelta(700f)
            frames(6)
            assertEquals("The lower edge cuts the reply", 1, state.firstVisibleItemIndex)
            val before = state.upperEdgeOf(1)
            rows = rows(70)
            assertEquals(List(8) { before }, sample(8) { state.upperEdgeOf(1) })
        }
    }

    /** A repeated key in one frame crashes the list, so no order of repeats, files and earlier keys may make one. */
    @Test
    fun noFrameHasAKeyTwice() {
        val random = Random(29)
        val anchor = ThreadFeedAnchor()
        repeat(2_000) { frame ->
            val rows = List(random.nextInt(0, 14)) {
                val id = "m" + random.nextInt(6)
                val key = listOf("message:$id", "message:$id#1", "user-att:up-" + random.nextInt(2), "work-toggle:" + random.nextInt(3)).random(random)
                val files = if (random.nextBoolean()) emptyList() else listOf(ComposerAttachment("up-" + random.nextInt(2), "a.png", AttachmentKind.IMAGE, "1 KB"))
                message(id, ThreadMessageKind.USER, id, key).let { row -> row.copy(message = row.message.copy(item = row.message.item.copy(attachments = files))) }
            }
            val keys = anchor.keyed(rows).map { it.first }
            assertEquals("Frame $frame: $keys", keys.size, keys.toSet().size)
        }
    }

    // ---- 2. The end of the list ----

    @Test
    fun aReplyThatEndsWhileAFingerIsDownDoesNotMoveTheWords() {
        val state = LazyListState()
        var rows by mutableStateOf(listOf(user("m1"), answer("a1", paragraphs(60))))
        feed(state, { rows }) {
            state.drag {
                scrollBy(500f)
                frames(3)
                val before = state.upperEdgeOf(0)
                rows = listOf(user("m1"), answer("a1", paragraphs(70)))
                assertEquals(List(3) { before }, sample(3) { state.upperEdgeOf(0) })
                // Another row takes its place as the newest.
                rows = rows + user("next")
                assertEquals(List(3) { before }, sample(3) { state.upperEdgeOf(1) })
                release()
                assertEquals(List(8) { before }, sample(8) { state.upperEdgeOf(1) })
            }
        }
    }

    @Test
    fun aFingerThatEndsAtTheNewestWordsStaysThere() {
        val state = LazyListState()
        var rows by mutableStateOf(listOf(user("m1"), answer("a1", paragraphs(60))))
        feed(state, { rows }) {
            state.drag {
                scrollBy(300f)
                frames(3)
                rows = listOf(user("m1"), answer("a1", paragraphs(70)))
                frames(3)
                scrollBy(-5_000f)
                frames(2)
                assertEquals(0 to 0, state.place())
                release()
                assertEquals(List(8) { 0 to 0 }, sample(8) { state.place() })
            }
        }
    }

    @Test
    fun wordsAndRowsThatComeTogetherInEveryFrameMoveNothing() {
        val state = LazyListState()
        fun rows(step: Int) = listOf(user("m1"), answer("a1", paragraphs(60 + step))) + (1..step).map { answer("t$it", "Tool $it") }
        var step by mutableStateOf(0)
        feed(state, { rows(step) }) {
            state.dispatchRawDelta(900f)
            frames(6)
            fun upperEdge() = state.layoutInfo.visibleItemsInfo.first { it.key == "message:a1" }.let { it.offset + it.size }
            val before = upperEdge()
            val seen = (1..30).flatMap { step = it; sample(1) { upperEdge() } } + sample(6) { upperEdge() }
            assertEquals(List(36) { before }, seen)
        }
    }

    @Test
    fun aPageThatWasLeftComesBackToTheSameWords() {
        val anchor = ThreadFeedAnchor()
        var state by mutableStateOf(LazyListState())
        val old = history(30)
        val later = (1..10).map { user("l$it") }
        var rows by mutableStateOf(old + answer("a1", paragraphs(40)) + later)
        feed({ state }, anchor, { rows }) {
            state.scrollTo(10)
            state.dispatchRawDelta(400f)
            frames(4)
            fun upperEdge() = state.layoutInfo.visibleItemsInfo.first { it.key == "message:a1" }.let { it.offset + it.size }
            val before = upperEdge()
            anchor.leave(state)
            // The answer grew and more came while another page was open.
            rows = old + answer("a1", paragraphs(55)) + later + (1..25).map { answer("n$it") }
            state = LazyListState(state.firstVisibleItemIndex, state.firstVisibleItemScrollOffset)
            assertEquals(List(6) { before }, sample(6) { upperEdge() })
        }
    }

    /** Rows are 2 dp apart, and the lower edge can rest between two of them. */
    @Test
    fun aFoldBelowAReaderBetweenTwoRowsDoesNotMoveHim() {
        val state = LazyListState()
        val old = history(40)
        var rows by mutableStateOf(old + (1..12).map { answer("w$it", "Step $it") })
        feed(state, { rows }) {
            state.scrollTo(11)
            state.dispatchRawDelta(state.row(11).size + 2f)
            frames(4)
            assertEquals("The gap above the last step is at the edge", 11, state.firstVisibleItemIndex)
            val before = requireNotNull(state.lowerEdgeOf("message:h40"))
            assertTrue("$before", before in 0..4)
            rows = old + answer("fold", "Worked for 2 min") + answer("done", "Done.")
            assertEquals(List(6) { before }, sample(6) { state.lowerEdgeOf("message:h40") })
        }
    }

    @Test
    fun aDragThatStartsRightAfterWordsCameMovesOnlyWithTheFinger() {
        val state = LazyListState()
        var rows by mutableStateOf(listOf(user("m1"), answer("a1", paragraphs(60))))
        feed(state, { rows }) {
            state.dispatchRawDelta(500f)
            frames(6)
            val before = state.upperEdgeOf(0)
            rows = listOf(user("m1"), answer("a1", paragraphs(66)))
            frames(1)
            state.dragNow {
                scrollBy(-20f)
                assertEquals(List(4) { before + 20 }, sample(4) { state.upperEdgeOf(0) })
                release()
                assertEquals(List(6) { before + 20 }, sample(6) { state.upperEdgeOf(0) })
            }
        }
    }

    @Test
    fun aReplyThatWasOutOfSightDuringTheDragCountsOnce() {
        val state = LazyListState()
        val old = history(80)
        var rows by mutableStateOf(old + answer("a1", paragraphs(30)))
        feed(state, { rows }) {
            state.drag {
                scrollBy(300f)
                frames(3)
                rows = old + answer("a1", paragraphs(40))
                frames(3)
                scrollBy(9_000f)
                frames(4)
                assertTrue("The reply is out of sight", state.firstVisibleItemIndex > 5)
                scrollBy(-20_000f)
                frames(4)
                scrollBy(200f)
                frames(3)
                val before = state.upperEdgeOf(0)
                release()
                assertEquals(List(6) { before }, sample(6) { state.upperEdgeOf(0) })
            }
        }
    }

    @Test
    fun newerRowsThatAreGoneForAMomentDoNotCostThePlace() {
        val state = LazyListState()
        val all = history(60)
        var rows by mutableStateOf(all)
        feed(state, { rows }) {
            state.scrollTo(25)
            state.dispatchRawDelta(7f)
            frames(3)
            val key = state.row(26).key as String
            val before = state.lowerEdgeOf(key)
            listOf(35, 20).forEach { left ->
                rows = all.take(left)
                frames(4)
                rows = all + answer("new$left")
                assertEquals("With $left rows left", List(4) { before }, sample(4) { state.lowerEdgeOf(key) })
            }
            // Someone who goes to the end himself stays there.
            rows = all.take(35)
            frames(4)
            state.drag { scrollBy(50f); frames(2); scrollBy(-500f); frames(2) }
            rows = all
            assertEquals(List(4) { 0 to 0 }, sample(4) { state.place() })
        }
    }

    @Test
    fun aFingerThatGoesToTheEndWhileRowsFoldStaysAtTheEnd() {
        val state = LazyListState()
        val old = history(40)
        val steps = (1..12).map { answer("w$it", "Step $it") }
        var rows by mutableStateOf(old + steps)
        feed(state, { rows }) {
            state.scrollTo(9)
            state.drag {
                scrollBy(-5f)
                frames(2)
                rows = old + answer("fold", "Worked for 2 min")
                frames(2)
                scrollBy(-2_000f)
                frames(2)
                assertEquals(0 to 0, state.place())
                release()
                frames(4)
            }
            rows = rows + answer("a1", paragraphs(30))
            assertEquals("New words are followed", List(6) { 0 to 0 }, sample(6) { state.place() })
        }
    }

    @Test
    fun aRealFingerCanReadWhileAnAnswerIsWritten() {
        val state = LazyListState()
        var count by mutableStateOf(60)
        feed(state, { listOf(user("m1"), answer("a1", paragraphs(count))) }) {
            touch(MotionEvent.ACTION_DOWN, 400f)
            repeat(10) { touch(MotionEvent.ACTION_MOVE, 440f + it * 40f); count += 1; frames(1) }
            val before = state.upperEdgeOf(0)
            assertTrue("Scrolled up", state.firstVisibleItemScrollOffset > 100)
            assertEquals(List(10) { before }, List(10) { count += 1; sample(1) { state.upperEdgeOf(0) } }.flatten())
            repeat(4) { frames(2) } // The finger rests, so lifting it starts no fling.
            touch(MotionEvent.ACTION_UP, 800f)
            assertEquals(List(10) { before }, List(10) { count += 1; sample(1) { state.upperEdgeOf(0) } }.flatten())
        }
    }

    @Test
    fun aRowKeepsItsKeyWhenAnotherOneCouldTakeIt() {
        fun photo(id: String) = user(id).let { row ->
            row.copy(message = row.message.copy(item = row.message.item.copy(attachments = listOf(ComposerAttachment("up-1", "a.png", AttachmentKind.IMAGE, "1 KB")))))
        }
        fun ThreadFeedAnchor.keysOf(vararg rows: ThreadFeedRow) = keyed(rows.toList()).associate { (key, row) -> row.key to key }
        val anchor = ThreadFeedAnchor()
        val first = anchor.keysOf(photo("m5")).getValue("message:m5")
        val withNewer = anchor.keysOf(photo("m6"), photo("m5"))
        assertEquals("A newer message with the same file", first, withNewer["message:m5"])
        val withOlder = anchor.keysOf(photo("m6"), photo("m5"), photo("m1"))
        assertEquals("An older one from an earlier page", first, withOlder["message:m5"])
        assertEquals(withNewer["message:m6"], withOlder["message:m6"])
        assertEquals("Each key once", 3, withOlder.values.toSet().size)
    }

    // ---- 2. The end of the list ----

    @Test
    fun aJumpToTheEndEndsThereUnlessAFingerStopsIt() {
        val state = LazyListState()
        val anchor = ThreadFeedAnchor()
        var rows by mutableStateOf(history(80))
        feed({ state }, anchor, { rows }) {
            state.scrollTo(60)
            launch { anchor.goToEnd(state) }
            frames(2)
            launch { anchor.goToEnd(state) } // A second tap.
            repeat(12) { rows = rows.filterNot { row -> row.key == state.row(state.firstVisibleItemIndex).key } + answer("j$it"); frames(4) }
            frames(60)
            assertEquals("Rows that come on the way do not matter", 0 to 0, state.place())
            state.scrollTo(60)
            launch { anchor.goToEnd(state) }
            frames(3)
            state.drag {
                frames(4)
                scrollBy(40f)
                frames(4)
                assertTrue("Stopped on the way at " + state.place(), state.firstVisibleItemIndex > 0)
            }
            val stopped = state.place()
            frames(40)
            assertEquals("and left there", stopped, state.place())
        }
    }

    @Test
    fun theEndIsFollowedInTheSameFrame() {
        val state = LazyListState()
        var rows by mutableStateOf(history(30))
        feed(state, { rows }) {
            repeat(20) { step ->
                rows = rows + answer("t$step", "Tool $step")
                assertEquals("Row $step", List(3) { 0 to 0 }, sample(3) { state.place() })
            }
        }
    }

    @Test
    fun theButtonToTheEndMeasuresTheDistance() {
        val state = LazyListState()
        // A reply that is still written has no menu under it, so its row is one line.
        val last = answer("last", "Ok").let { it.copy(message = it.message.copy(item = it.message.item.copy(isStreaming = true))) }
        feed(state, { history(30) + last }) {
            val threshold = 96 // 48 dp
            fun shows() = ThreadFeedEndFollow.shouldShowJumpToBottom(state, threshold)
            assertFalse("At the end", shows())
            val small = state.row(0).size
            assertTrue("The newest row is a small one: $small", small < threshold - 8)
            state.dispatchRawDelta(small + 6f)
            frames(4)
            assertEquals("Row 0 is just below the edge", 1, state.firstVisibleItemIndex)
            assertFalse("A few pixels past a small row", shows())
            state.dispatchRawDelta(400f)
            frames(4)
            assertTrue("Far away", shows())
            state.dispatchRawDelta(-5_000f)
            frames(4)
            assertEquals(0 to 0, state.place())
            assertFalse("Back at the end", shows())
        }
    }

    // ---- The whole screen ----

    private class RunningClient(thread: ThreadDetailSnapshot, private val base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base {
        val thread = MutableStateFlow<ThreadDetailSnapshot?>(thread)
        val streaming = MutableStateFlow("")
        override fun threadKey(environmentId: String, threadId: String) = HostScopedThreadId.format(environmentId, threadId)
        override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = thread
        override fun observeStreamingDelta(threadId: String): StateFlow<String> = streaming
        override suspend fun sendMessageWithOptions(threadId: String, text: String, selection: ComposerSelection, attachments: List<ComposerAttachment>): CoreActionResult {
            val waiting = OutboxMessageItem("outbox-1", threadId, text, status = OutboxStatus.SENDING, clientRequestId = "crq-own")
            thread.value = thread.value!!.let { it.copy(outbox = it.outbox + waiting) }
            return CoreActionResult.Accepted
        }
    }

    private fun items(count: Int) = (1..count).map {
        ThreadFeedItem(
            "i$it", if (it % 2 == 0) ThreadMessageKind.ASSISTANT else ThreadMessageKind.USER, "", "Line $it", "now",
            runId = "r" + (it + 1) / 2, createdAtEpochMs = it * 1_000L,
        )
    }.asReversed()

    private fun tool(n: Int) = ThreadFeedItem(
        "tool-$n", ThreadMessageKind.TOOL, "Tool", "gradle $n", "now", runId = "r-live", createdAtEpochMs = 900_000L + n,
        toolCall = ToolCallPayload("run_command", "./gradlew $n", "./gradlew $n", "ok", ToolCallStatus.RUNNING, "1.2s"),
    )

    private fun running(count: Int = 40) = snapshot(streaming = true).copy(items = items(count))

    private fun screen(client: RunningClient, verify: Stage.() -> Unit) = stage({
        ThreadDetailScreen(threadId = rawThread, coreClient = client, onNavigateBack = null, draftStore = drafts, threadRef = GoatThreadRef(env, rawThread))
    }, verify)

    @Test
    fun aReconnectWithMyOwnMessageDoesNotMoveMe() {
        val client = RunningClient(running())
        screen(client) {
            scrollFeed(1_500f)
            val line = visibleLine()
            val before = topOf(line)
            // The computer's copy of a message this phone sent earlier comes with a refresh.
            SentRequests.note("crq-refresh")
            AcceptedRequestIds.record(JSONObject().put("type", "input.accepted").put("inputId", "own-1").put("clientRequestId", "crq-refresh"))
            val own = ThreadFeedItem("own-1", ThreadMessageKind.USER, "", "Sent before", "now", runId = "r-live", createdAtEpochMs = 800_000L)
            client.thread.value = client.thread.value!!.let { it.copy(items = listOf(own) + it.items) }
            assertEquals("$line stays", List(8) { before }, sample(8) { topOf(line) })
        }
    }

    @Test
    fun aMessageSentHereGoesToTheEnd() {
        val client = RunningClient(running())
        screen(client) {
            scrollFeed(1_500f)
            assertFalse("Scrolled away from the end", has("Line 40"))
            keyboard().commitText("새 메시지", 1)
            frames(6)
            press("Send message", "Queue message", "Steer", "Queue")
            frames(12)
            assertTrue("The sent message shows", has("새 메시지"))
            assertTrue("with what came before it", has("Line 40"))
        }
    }

    @Test
    fun aSendCountsOnceAndOnlyForAMoment() {
        var now = 0L
        val sends = ThreadComposerSends { now }
        assertFalse("Nothing was sent", sends.take())
        sends.sending()
        assertTrue(sends.take())
        assertFalse("Once", sends.take())
        sends.sending()
        sends.forget()
        assertFalse("Refused, or the person scrolled", sends.take())
        sends.sending()
        now = 10_001L
        assertFalse("Too late to belong to it", sends.take())
    }

    @Test
    fun theComposerStillKnowsWhatItNeedsFromTheMessages() {
        val declined = ThreadFeedItem(
            "ask", ThreadMessageKind.SYSTEM, "", "", "now",
            approval = InlineApprovalPayload("ap", "Run", "ls", "low", InlineDecisionState.PENDING),
        )
        val state = ThreadUiState(threadId = key, hasSnapshot = true, items = listOf(declined), snapshotCapturedAtMs = 5L, connectionPhase = ComposerConnectionPhase.CONNECTED)
        val composer = state.forComposer()
        assertTrue(composer.hasMessages)
        assertTrue("An open approval changes the placeholder", composer.ui.hasPendingApproval)
        assertEquals(composer, state.copy(snapshotCapturedAtMs = 6L, unreadBelowCount = 3).forComposer())
        assertEquals("The age of saved messages stays", 5L, state.copy(connectionPhase = ComposerConnectionPhase.OFFLINE).forComposer().ui.snapshotCapturedAtMs)
        assertFalse(ThreadUiState(threadId = key).forComposer().hasMessages)
    }

    // ---- 3. The composer during tool calls ----

    @Test
    fun fiftyToolCallsLeaveTheComposerAndTheHangulAlone() {
        val client = RunningClient(running(10))
        screen(client) {
            val keys = keyboard()
            listOf("ㅎ", "하", "한").forEach { keys.setComposingText(it, 1); frames(3) }
            frames(10)
            var section = 0
            var bar = 0
            onThreadComposerSectionComposeForTests = { section += 1 }
            onThreadComposerBarComposeForTests = { bar += 1 }
            repeat(50) { step ->
                val last = System.currentTimeMillis()
                while (System.currentTimeMillis() == last) Thread.onSpinWait() // The view model reads the real clock.
                client.streaming.value += "word "
                ThreadOpenStore.confirmed(key, 1_000L + step)
                client.thread.value = client.thread.value!!.let { it.copy(items = listOf(tool(step)) + it.items, unreadBelowCount = step) }
                frames(1)
            }
            frames(6)
            assertEquals("Compositions of the composer section and of the composer", 0 to 0, section to bar)
            keys.setComposingText("한글", 1)
            frames(4)
            assertEquals("The syllable was still being composed", "한글", typed())
            keys.commitText("한글", 1)
            frames(4)
            assertEquals("한글", typed())
            assertTrue("Typing does compose the composer, so the count works", bar > 0)
        }
    }

    // ---- 4. Typing and new lines ----

    /** Hangul that is still composed, drags, tool calls, a feed that empties and a draft that is replaced, in any order. */
    @Test
    fun typingScrollingAndNewRowsInAnyOrderDoNotEndTheApp() {
        val failures = mutableListOf<String>()
        var typedSteps = 0
        val places = HashSet<Int?>()
        for (seed in 1..24) {
            val random = Random(seed)
            val log = ArrayDeque<String>()
            val client = RunningClient(running(30))
            try {
                screen(client) {
                    var keys = keyboard()
                    var syllable = 0
                    var n = 0
                    repeat(90) { step ->
                        val op = random.nextInt(14)
                        log.addLast("$step:$op"); if (log.size > 12) log.removeFirst()
                        if (typed().isNotEmpty()) typedSteps++
                        places += topOf("Line 20")
                        when (op) {
                            0, 1, 2 -> { keys.setComposingText(listOf("ㅎ", "하", "한", "한ㄱ", "한그", "한글")[syllable++ % 6], 1) }
                            3 -> keys.commitText(listOf("글 ", "[@Browser](capability:browser) ", "\n", "@파일 ", "/com", "[a](src/main/App.kt) ")[random.nextInt(6)], 1)
                            4 -> keys.deleteSurroundingText(random.nextInt(6), random.nextInt(3))
                            5 -> { val end = random.nextInt(40); keys.setSelection(random.nextInt(40), end) }
                            6 -> keys.setComposingRegion(random.nextInt(20), random.nextInt(20))
                            7, 8 -> {
                                touch(MotionEvent.ACTION_DOWN, 900f)
                                for (move in 1..random.nextInt(2, 9)) {
                                    touch(MotionEvent.ACTION_MOVE, 900f - move * 70f)
                                    if (random.nextBoolean()) keys.setComposingText("한", 1)
                                    if (random.nextBoolean()) frames(1)
                                }
                                touch(MotionEvent.ACTION_UP, 300f)
                            }
                            9 -> { client.streaming.value += "word "; client.thread.value = client.thread.value!!.let { it.copy(items = listOf(tool(1000 + n++)) + it.items) } }
                            10 -> client.thread.value = client.thread.value!!.let { it.copy(items = if (random.nextInt(4) == 0) emptyList() else it.items.drop(random.nextInt(5))) }
                            11 -> drafts.mutate(key) { it.copy(draftText = listOf("", "새 초안", "[@Browser](capability:browser) 보기")[random.nextInt(3)], draftRevision = it.draftRevision + 1) }
                            12 -> keys = keyboard()
                            13 -> keys.finishComposingText()
                        }
                        if (random.nextInt(3) > 0) frames(random.nextInt(1, 4))
                    }
                    frames(20)
                }
            } catch (error: Throwable) {
                failures += "seed $seed after $log: " + error.stackTraceToString().lines().take(14).joinToString("\n")
            }
        }
        assertTrue(failures.size.toString() + " of 24\n" + failures.take(4).joinToString("\n\n"), failures.isEmpty())
        assertTrue("The run typed ($typedSteps steps) and scrolled (${places.size} places)", typedSteps > 1_000 && places.size > 5)
    }

    @Test
    fun typingOnOneLineMovesNothing() {
        val client = RunningClient(running())
        screen(client) {
            val keys = keyboard()
            frames(6)
            val before = topOf("Line 40") to feedEnd()
            val seen = listOf("가", "가나", "가나다 a", "가나다 abg", "가나다 abg 漢").flatMap { text ->
                keys.setComposingText(text, 1)
                sample(5) { topOf("Line 40") to feedEnd() }
            }
            assertEquals(List(25) { before }, seen)
        }
    }

    @Test
    fun aNewLineMovesTheMessagesOnce() {
        val client = RunningClient(running())
        screen(client) {
            val keys = keyboard()
            keys.commitText("첫 줄", 1)
            frames(6)
            fun ends(text: String): List<Int> {
                val before = feedEnd()
                keys.commitText(text, 1)
                return (listOf(before) + sample(20) { feedEnd() }).distinct()
            }
            val second = ends("\n")
            assertEquals("One row to two rows, in one step: $second", 2, second.size)
            assertTrue("The composer grew", second[1] < second[0])
            assertEquals("Words on the new line move nothing", 1, ends("둘째 줄").size)
            val third = ends("\n")
            assertEquals("A third line, in one step: $third", 2, third.size)
            val fourth = ends("\n")
            assertEquals("Each line is as high as the one before", third[0] - third[1], fourth[0] - fourth[1])
            keys.deleteSurroundingText(100, 0)
            val back = sample(20) { feedEnd() }.distinct()
            assertEquals("Back to one row, in one step: $back", listOf(second[0]), back)
        }
    }

    /** The draft comes back from the view model two frames after the key, as it can on a phone that is busy with an answer. */
    @Test
    fun aNewLineIsOneStepAlsoWhenTheDraftComesBackLate() {
        var draft by mutableStateOf("첫 줄")
        var sent = draft
        stage({
            Column(Modifier.fillMaxSize()) {
                Box(Modifier.weight(1f).fillMaxWidth().testTag("room"))
                ThreadComposerBar(
                    state = ThreadUiState(threadId = key, hasSnapshot = true, isStreaming = true, draftText = draft),
                    onDraftChange = { sent = it }, onSend = {}, onStop = {}, onOpenModelPicker = {}, onRemoveAttachment = {},
                )
            }
        }) {
            val keys = keyboard()
            val before = room()
            keys.commitText("\n", 1)
            val late = sample(2) { room() }
            draft = sent
            val heights = (listOf(before) + late + sample(10) { room() }).distinct()
            assertEquals("One step: $heights", 2, heights.size)
            assertEquals("첫 줄\n", typed())
        }
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun aLineThatWrapsMovesTheMessagesOnce() {
        val client = RunningClient(running())
        screen(client) {
            val keys = keyboard()
            keys.commitText("One line", 1)
            frames(6)
            fun ends(edit: () -> Unit): List<Int> {
                val before = feedEnd()
                edit()
                return (listOf(before) + sample(20) { feedEnd() }).distinct()
            }
            val letters = " that goes on until it no longer fits beside the buttons of the composer".iterator()
            var tall = listOf<Int>()
            while (tall.size < 2) tall = ends { keys.commitText(letters.next().toString(), 1) }
            assertEquals("One row to two rows, in one step: $tall", 2, tall.size)
            repeat(3) { assertEquals("The taller composer has room for more words", 1, ends { keys.commitText(letters.next().toString(), 1) }.size) }
            val back = ends { keys.deleteSurroundingText(8, 0) }
            assertEquals("Back to one row, in one step: $back", tall.reversed(), back)

            var hangul = ""
            var grown = listOf<Int>()
            while (grown.size < 2 && hangul.length < 40) {
                hangul += "한"
                grown = ends { keys.setComposingText(hangul, 1) }
            }
            assertEquals("Also while a syllable is being composed", tall, grown)
            assertTrue("The composer kept it", typed().endsWith(hangul))
        }
    }

    @Test
    fun aNewLineKeepsTheDistanceToTheComposerForAReader() {
        val client = RunningClient(running())
        screen(client) {
            scrollFeed(1_500f)
            val keys = keyboard()
            keys.commitText("첫 줄", 1)
            frames(6)
            val line = visibleLine()
            val before = feedEnd() - topOf(line)!!
            keys.commitText("\n", 1)
            assertEquals(List(12) { before }, sample(12) { feedEnd() - topOf(line)!! })
        }
    }

    // ---- Harness ----

    private fun stage(content: @Composable () -> Unit, verify: Stage.() -> Unit) {
        // As a phone in the hand. With a keyboard Compose gives the first control on screen the focus, and the list scrolls to show it.
        InstrumentationRegistry.getInstrumentation().setInTouchMode(true)
        val activity = Robolectric.buildActivity(MainActivity::class.java).setup()
        var root: RootForTest? = null
        var scope: CoroutineScope? = null
        try {
            activity.get().setContent {
                root = LocalView.current as RootForTest
                scope = rememberCoroutineScope()
                GoatNativeTheme {
                    CompositionLocalProvider(LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry()), content = content)
                }
            }
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
            Stage(requireNotNull(root), requireNotNull(scope)).apply { frames(20) }.verify()
        } finally {
            activity.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
        }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private class Stage(private val root: RootForTest, private val scope: CoroutineScope) {
        fun frames(count: Int) { sample(count) {} }

        /**
         * Reads what each frame draws. Composition runs first, then layout, then this. Work that effects do after the frame shows only
         * in the next one, as on a phone.
         */
        fun <T> sample(count: Int, read: () -> T): List<T> = buildList {
            repeat(count) {
                Snapshot.sendApplyNotifications()
                shadowOf(Looper.getMainLooper()).idle()
                Choreographer.getInstance().postFrameCallback {
                    root.measureAndLayoutForTest()
                    add(read())
                    Snapshot.sendApplyNotifications()
                }
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
                check(size == it + 1) { "Frame $it was not drawn" }
            }
        }

        fun LazyListState.scrollTo(index: Int) { scope.launch { scrollToItem(index) }; frames(6) }
        fun launch(block: suspend CoroutineScope.() -> Unit) { scope.launch(block = block) }

        /** A finger that stays on the screen until [Drag.release]. */
        fun LazyListState.drag(block: Drag.() -> Unit) { frames(1); dragNow { frames(2); block() } }

        /** The finger comes down between two frames. */
        fun LazyListState.dragNow(block: Drag.() -> Unit) {
            val lifted = CompletableDeferred<Unit>()
            var fingers: ScrollScope? = null
            scope.launch { scroll(MutatePriority.UserInput) { fingers = this; lifted.await() } }
            shadowOf(Looper.getMainLooper()).idle()
            Drag(requireNotNull(fingers), lifted).block()
            lifted.complete(Unit)
            frames(2)
        }

        class Drag(private val fingers: ScrollScope, private val lifted: CompletableDeferred<Unit>) {
            fun scrollBy(pixels: Float) { fingers.scrollBy(pixels) }
            fun release() { lifted.complete(Unit) }
        }

        private var downAt = 0L
        fun touch(action: Int, y: Float) {
            val now = SystemClock.uptimeMillis()
            if (action == MotionEvent.ACTION_DOWN) downAt = now
            val event = MotionEvent.obtain(downAt, now, action, 300f, y, 0).apply { source = InputDevice.SOURCE_TOUCHSCREEN }
            (root as View).dispatchTouchEvent(event)
            event.recycle()
        }

        private fun nodes(): List<SemanticsNode> {
            fun walk(n: SemanticsNode): List<SemanticsNode> = listOf(n) + n.children.flatMap(::walk)
            return walk(root.semanticsOwner.unmergedRootSemanticsNode)
        }
        private fun SemanticsNode.words() = config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
        private fun list() = nodes().first {
            it.config.getOrNull(SemanticsActions.ScrollBy) != null && it.config.getOrNull(SemanticsActions.ScrollToIndex) != null
        }
        private fun field() = nodes().last { it.config.getOrNull(SemanticsActions.SetText) != null }

        fun has(text: String) = nodes().any { text in it.words() }
        fun topOf(text: String): Int? = nodes().firstOrNull { text in it.words() }?.positionInRoot?.y?.toInt()
        fun feedEnd(): Int = list().let { it.positionInRoot.y.toInt() + it.size.height }
        fun visibleLine(): String {
            val feed = list()
            val middle = feed.positionInRoot.y + feed.size.height / 2
            return nodes().filter { n -> n.words().any { it.startsWith("Line ") } }
                .minBy { kotlin.math.abs(it.positionInRoot.y - middle) }.words().first()
        }

        /** Older rows are upwards. */
        fun scrollFeed(pixels: Float) {
            list().config[SemanticsActions.ScrollBy].action!!.invoke(0f, pixels)
            frames(60)
        }

        fun press(vararg labels: String) {
            val all = nodes()
            val node = all.lastOrNull { n -> n.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it in labels } }
            var target: SemanticsNode? = node ?: error("None of " + labels.toList() + " in " + all.flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() })
            while (target != null && target.config.getOrNull(SemanticsActions.OnClick) == null) target = target.parent
            requireNotNull(target).config[SemanticsActions.OnClick].action!!.invoke()
        }

        fun keyboard(): InputConnection {
            field().config[SemanticsActions.RequestFocus].action!!.invoke()
            frames(4)
            return requireNotNull((root as View).onCreateInputConnection(EditorInfo())) { "The composer has no input session" }
        }

        fun typed() = field().config[SemanticsProperties.EditableText].text
        fun room() = nodes().first { it.config.getOrNull(SemanticsProperties.TestTag) == "room" }.size.height
    }
}
