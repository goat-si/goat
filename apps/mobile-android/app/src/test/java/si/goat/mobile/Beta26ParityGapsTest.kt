package si.goat.mobile

import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.CompositionLocalProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.FileEntryKind
import si.goat.mobile.features.devtools.FileLineItem
import si.goat.mobile.features.devtools.FileTreeEntryItem
import si.goat.mobile.features.devtools.files.FileGitMark
import si.goat.mobile.features.devtools.files.FileGitStatus
import si.goat.mobile.features.devtools.files.FileLineComment
import si.goat.mobile.features.devtools.files.FileLineCommentTarget
import si.goat.mobile.features.devtools.files.FileLineRange
import si.goat.mobile.features.devtools.files.FileSourceLines
import si.goat.mobile.features.devtools.files.LocalFileLineComments
import si.goat.mobile.features.devtools.mcpapp.openExternalHttpLink
import si.goat.mobile.features.prs.LivePullRequestCoreCalls
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListState
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.detail.ThreadBranchRequests
import si.goat.mobile.features.threads.detail.ThreadBranchRestore
import si.goat.mobile.features.threads.detail.ThreadComputerUseHistory
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.threads.detail.allowsColdSend
import si.goat.mobile.features.threads.newtask.NewTaskVoiceDraftBinding
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Android Beta .26, Part 3: what iOS already did. P3-I1 to P3-I17 are the names of the audit. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta26gaps"])
class Beta26ParityGapsTest : Beta23BranchingHarness() {
    private val app get() = RuntimeEnvironment.getApplication()

    @Before
    fun openRequests() {
        ThreadBranchRequests.forgetForTests(andSaved = true)
        ThreadBranchRequests.attach(app)
    }

    @After
    fun closeRequests() = ThreadBranchRequests.forgetForTests(andSaved = true)

    // ---- P3-I1: an edit whose answer got lost runs once ----

    private fun BranchClient.resend(text: String) {
        val controls = controller(this)
        hostStatus(env, branching)
        controls.beginEdit("m3", text)
        controls.sendEdit()
        settle()
    }

    @Test
    fun i1_theSameEditGoesOutUnderTheSameIdAlsoAfterARestart() {
        val client = BranchClient(load(branchedLines()))
        client.result = { CoreActionResult.Unavailable("The computer did not answer.") }
        client.resend("Use Kotlin 2")
        client.resend("Use Kotlin 2")
        ThreadBranchRequests.forgetForTests(andSaved = false)
        ThreadBranchRequests.attach(app)
        client.resend("Use Kotlin 2")
        assertEquals(3, client.rewindIds.size)
        assertEquals("One id for one edit", 1, client.rewindIds.distinct().size)
        assertTrue(client.rewindIds.first().orEmpty().isNotBlank())

        client.resend("Use Rust")
        assertNotEquals("Other words are another edit", client.rewindIds.first(), client.rewindIds.last())
    }

    @Test
    fun i1_anAnswerEndsTheEdit() {
        val client = BranchClient(load(branchedLines()))
        client.result = { CoreActionResult.Rejected("A turn runs") }
        client.resend("Use Kotlin 2")
        client.result = { CoreActionResult.Accepted }
        client.resend("Use Kotlin 2")
        client.resend("Use Kotlin 2")
        assertEquals("Each answered edit is over", 3, client.rewindIds.distinct().size)
    }

    @Test
    fun i1_threadTurnTextAndFilePlanNameAnEdit() {
        val plan = ThreadBranchRestore(1, "hash-a")
        fun key(thread: String = "t", run: String = "r", text: String = "x", restore: ThreadBranchRestore? = null, input: String? = null) = ThreadBranchRequests.key(thread, run, text, restore, input)
        val keys = listOf(key(), key(thread = "t2"), key(run = "r2"), key(text = "y"), key(restore = plan), key(restore = plan.copy(planHash = "hash-b")), key(input = "in-1"), key(input = "in-2"))
        assertEquals(keys.size, keys.distinct().size)
        assertEquals(keys.first(), key())
    }

    // ---- P3-I4: a message before the first page ----

    @Test
    fun i4_onlyACardWithoutAnOpenRequestTakesAMessageEarly() {
        val card = PreviewGoatCoreClient().workspace.value.threads.first().copy(isArchived = false, needsAttention = false, threadStatus = ThreadListStatus.READY)
        assertTrue(allowsColdSend(card))
        assertFalse("Nothing is known", allowsColdSend(null))
        assertFalse(allowsColdSend(card.copy(needsAttention = true)))
        assertFalse(allowsColdSend(card.copy(isArchived = true)))
        for (status in listOf(ThreadListStatus.INPUT, ThreadListStatus.APPROVAL, ThreadListStatus.REQUEST)) {
            assertFalse("$status", allowsColdSend(card.copy(threadStatus = status)))
        }
        val typed = ThreadUiState(threadId = "t", draftText = "Hello")
        assertFalse(typed.canSend)
        assertTrue(typed.copy(canSendCold = true).canSend)
        assertFalse(typed.copy(canSendCold = true, draftText = "").canSend)
    }

    // ---- P3-I5: a link of an app inside a message ----

    @Test
    fun i5_anAppOpensNoLinkThatPairsHere() {
        val activities = shadowOf(app)
        while (activities.nextStartedActivity != null) Unit
        for (url in listOf("https://goat.si/pair?host=x#token=y", "https://app.trygoat.ai/pair?host=x#token=y")) {
            assertFalse(url, openExternalHttpLink(app, url))
        }
        assertNull(activities.nextStartedActivity)
        assertTrue(openExternalHttpLink(app, "https://example.com/docs"))
        assertEquals("https://example.com/docs", activities.nextStartedActivity?.dataString)
    }

    // ---- P3-I14: Git marks ----

    // ---- P3-I13: Load more after one project failed ----

    @Test
    fun i13_aProjectThatFailedIsAskedForTheSamePageAgain() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        val calls = LivePullRequestCoreCalls(liveClient(bridge, UnconfinedTestDispatcher(testScheduler)).runtime)
        var refuses = false
        bridge.rpcResponder = { rpc ->
            val cwd = JSONObject(rpc.paramsJson).optString("cwd")
            if (refuses && cwd == "/work/b") false to """{"code":"rate_limited","message":"Later"}"""
            else true to """{"pullRequestList":{"host":"github.com","entries":[],"truncated":true,"nextCursor":{"after":"$cwd-2"}}}"""
        }
        suspend fun page(cursors: Map<String, String>?) = (calls.listPullRequests(
            HUB, PullRequestListInput(PullRequestListState.OPEN, projectIds = listOf("/work/a", "/work/b"), cursors = cursors),
        ) as CoreValueResult.Success).value
        val first = page(null).nextCursors
        assertEquals(setOf("/work/a", "/work/b"), first.keys)
        refuses = true
        val second = page(first)
        assertEquals(1, second.errors.size)
        assertEquals("The page of the project that failed is not lost", first["/work/b"], second.nextCursors["/work/b"])
    }

    private fun entry(path: String, kind: FileEntryKind = FileEntryKind.FILE, ignored: Boolean = false) =
        FileTreeEntryItem(path = path, name = path.substringAfterLast('/'), kind = kind, depth = 0, ignored = ignored)

    @Test
    fun i14_filesAndTheirFoldersCarryAMark() {
        val status = requireNotNull(FileGitStatus.parse(
            """{"type":"workspace_git_status","entries":[{"path":"src/app/Main.kt","status":"modified"},{"path":"new/","status":"untracked"},
               {"path":"old.txt","status":"deleted"},{"path":"x","status":"a_later_one"}]}""",
        ))
        assertEquals(FileGitMark.MODIFIED, status.mark(entry("src/app/Main.kt")))
        assertEquals(FileGitMark.CONTAINS_CHANGES, status.mark(entry("src", FileEntryKind.DIRECTORY)))
        assertEquals(FileGitMark.CONTAINS_CHANGES, status.mark(entry("src/app", FileEntryKind.DIRECTORY)))
        assertEquals(FileGitMark.UNTRACKED, status.mark(entry("new/deep/File.kt")))
        assertNull("Git ignores it", status.mark(entry("new/build.log", ignored = true)))
        assertEquals(FileGitMark.DELETED, status.mark(entry("old.txt")))
        assertNull(status.mark(entry("x")))
        assertNull(status.mark(entry("srcs", FileEntryKind.DIRECTORY)))
        assertNull(FileGitStatus.parse("""{"error":"no repository"}"""))
    }

    // ---- P3-I15: a comment on lines of a file ----

    private val fence = "`".repeat(3)
    private val fileLines = listOf("fun main() {", "    println(\"$fence\")", "}").mapIndexed { index, text -> FileLineItem(index + 1, text) }

    @Test
    fun i15_twoLineNumbersMakeARange() {
        val one = requireNotNull(FileLineRange.tap(null, 5))
        assertEquals(5 to 5, one.first to one.last)
        val range = requireNotNull(FileLineRange.tap(one, 3))
        assertEquals(3 to 5, range.first to range.last)
        assertNull("The only picked line again", FileLineRange.tap(one, 5))
    }

    @Test
    fun i15_theCommentCarriesPathLinesAndCode() {
        val text = FileLineComment.format("src/\"a\".kt", fileLines, " Rename this ")
        assertTrue(text, "filePath=\"src/&quot;a&quot;.kt\" startIndex=\"0\" endIndex=\"2\" rangeLabel=\"L1 to L3\"" in text)
        assertTrue("The fence is longer than the one in the code", "\nRename this\n$fence`kt\nfun main() {" in text)
        assertTrue(text.endsWith("</review_comment>"))
    }

    @Test
    fun i15_aTapOnALineNumberLeadsToTheDraft() {
        val target = FileLineCommentTarget(drafts, key)
        shown({
            CompositionLocalProvider(LocalFileLineComments provides target) {
                Column { FileSourceLines("Main.kt", fileLines, highlightedLine = null, wordWrap = true) }
            }
        }) {
            press("2")
            assertTrue(has("L2"))
            press(app.getString(R.string.b26_file_comment))
            type("Why?")
            press(app.getString(R.string.review_inline_comment))
            val draft = drafts.get(key).draftText
            assertTrue(draft, "rangeLabel=\"L2\"" in draft && "Why?" in draft)
            assertFalse("The range is gone", has("L2"))
        }
    }

    // ---- P3-I16: dictation in New Task ----

    @Test
    fun i16_spokenWordsGoInAtTheCaret() {
        val binding = NewTaskVoiceDraftBinding("new-task")
        var written: Pair<String, Int>? = null
        binding.sync("Fix the bug", caret = 4) { text, caret -> written = text to caret }
        val captured = binding.capture()
        assertEquals("Fix the bug" to 4, captured.text to captured.selectionStart)
        binding.commit("Fix quickly the bug", 12)
        assertEquals("Fix quickly the bug" to 12, written)
        assertEquals("The next words go on there", 12, binding.capture().selectionStart)
        binding.sync("Fix", caret = 99) { _, _ -> }
        assertEquals("Never behind the end", 3, binding.capture().selectionStart)
    }

    // ---- P3-I17: the whole Computer Use history ----

    private fun use(seq: Int) =
        """{"seq":$seq,"type":"item.completed","at":"2026-12-20T09:00:00Z","item":{"id":"s-$seq","type":"dynamic_tool","tool":"goat_screen_run","toolName":"goat_screen_run","status":"completed"}}"""
    private fun words(seq: Int) =
        """{"seq":$seq,"type":"item.completed","at":"2026-12-20T09:00:00Z","item":{"id":"w-$seq","type":"assistant_message","status":"completed","text":"Hi"}}"""
    private fun page(more: Boolean, vararg lines: String) = CoreValueResult.Success("""{"threadId":"$rawThread","hasMore":$more,"lines":[${lines.joinToString()}]}""")

    @Test
    fun i17_earlierUsesAreReadPageByPage() = runTest(UnconfinedTestDispatcher()) {
        val client = BranchClient(load(emptyList()))
        client.answer = { _, params ->
            when (params.getLong("before")) {
                301L -> page(true, words(201), words(300))
                201L -> page(false, use(120), words(121))
                else -> page(true, words(301), use(350))
            }
        }
        val history = ThreadComputerUseHistory(client, key, CoroutineScope(UnconfinedTestDispatcher(testScheduler)), shown = emptyList())
        history.loadEarlier()
        runCurrent()
        assertEquals(listOf("s-350"), history.state.value.entries.map { it.id })
        assertTrue(history.state.value.hasMore)
        history.loadEarlier()
        runCurrent()
        assertEquals("Over a page without any", listOf("s-350", "s-120"), history.state.value.entries.map { it.id })
        assertFalse(history.state.value.hasMore)
        assertEquals(3, client.params("read_page").size)
        history.loadEarlier()
        runCurrent()
        assertEquals("The log has ended", 3, client.params("read_page").size)
    }

    @Test
    fun i17_aFailedPageOffersRetryAndKeepsWhatIsThere() = runTest(UnconfinedTestDispatcher()) {
        val client = BranchClient(load(emptyList()))
        var works = true
        client.answer = { _, _ -> if (works) page(true, words(301), use(350)) else CoreValueResult.Failure("Offline") }
        val history = ThreadComputerUseHistory(client, key, CoroutineScope(UnconfinedTestDispatcher(testScheduler)), shown = emptyList())
        history.loadEarlier()
        works = false
        history.loadEarlier()
        runCurrent()
        assertTrue(history.state.value.hasFailed)
        assertEquals(listOf("s-350"), history.state.value.entries.map { it.id })
        works = true
        history.loadEarlier()
        assertFalse(history.state.value.hasFailed)
        assertEquals("No row twice", 1, history.state.value.entries.size)
    }
}
