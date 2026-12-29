package si.goat.mobile

import si.goat.mobile.features.richcontent.MessageLinkHandler
import si.goat.mobile.features.threads.newtask.NewTaskStartJournal
import si.goat.mobile.core.rpc.SavedAnswerRetry
import si.goat.mobile.core.rpc.LiveGoatCoreClientOutboxNotices
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.threads.detail.loadThreadProjectScriptsCached
import si.goat.mobile.features.threads.detail.clearProjectScriptsCacheForTest
import si.goat.mobile.features.threads.detail.ThreadSavedProjectScripts
import si.goat.mobile.features.threads.detail.ThreadComposerPasteController
import si.goat.mobile.features.richcontent.RichContentWebLinks
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.LoopbackTarget
import si.goat.mobile.features.devtools.takePendingTerminalLaunch
import si.goat.mobile.features.devtools.PendingTerminalLaunchTarget
import si.goat.mobile.features.adaptive.AdaptiveDropResult
import si.goat.mobile.features.adaptive.AdaptiveDropPayload
import si.goat.mobile.features.adaptive.AdaptiveDragDropHandoffChannel
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.auth.ConnectionRouteKind
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import java.nio.file.Files
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeOutboxEntryRecord
import si.goat.mobile.core.ffi.NativeOutboxKind
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.core.rpc.LiveGoatCoreClientItemParser
import si.goat.mobile.core.rpc.LiveThreadOpenLoader
import si.goat.mobile.core.rpc.OutboxOutcomes
import si.goat.mobile.core.rpc.OutboxReadMemory
import si.goat.mobile.core.rpc.RPC_OUTCOME_UNKNOWN
import si.goat.mobile.core.rpc.TextAppendStep
import si.goat.mobile.core.rpc.TextStreamOffsets
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.richcontent.markdown.ForgeLinks
import si.goat.mobile.features.richcontent.markdown.MarkdownFileTargets
import si.goat.mobile.features.richcontent.markdown.resolveMarkdownFileLinkRoute
import si.goat.mobile.features.richcontent.media.isStaticPageLink
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.composer.ComposerMentionLinks
import si.goat.mobile.features.threads.composer.ComposerReviewComments
import si.goat.mobile.features.threads.codeCellApproval
import si.goat.mobile.features.threads.detail.ComposerContextDisplay
import si.goat.mobile.features.threads.detail.ComposerContextWireCodec
import si.goat.mobile.features.threads.detail.ComposerContextWireRecord
import si.goat.mobile.features.threads.detail.StandingInstructionsParser
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.ThreadItemFactsStore
import si.goat.mobile.features.threads.detail.ThreadLoadProblem
import si.goat.mobile.features.threads.detail.ThreadMentionDraft
import si.goat.mobile.features.threads.detail.ThreadModelSwitchHold
import si.goat.mobile.features.threads.detail.ThreadRestoreFiles
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.detail.ThreadWorkLocally
import si.goat.mobile.features.threads.detail.ThreadWorkLocallyTexts
import si.goat.mobile.features.threads.detail.ThreadWorktreePreparations
import si.goat.mobile.features.threads.detail.promptAsTitle
import si.goat.mobile.features.threads.detail.resolveMergeBackTarget
import si.goat.mobile.features.threads.detail.threadItemElapsedLabel
import si.goat.mobile.features.threads.detail.userMessageActionTarget
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef

/**
 * Lane B25-A2: what a person sees in the composer and the feed of a thread, and what happens to a message whose computer
 * is away. Each test names the audit item it covers.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta25threads"])
class Beta25ThreadDetailTest : Beta22ThreadSteerSyncHarness() {
    private val threadLink = "[Thread: Fix the login page](thread:thr-9)"
    private val comment = "<review_comment sectionId=\"s\" sectionTitle=\"Diff\" filePath=\"src/app/Login.kt\" startIndex=\"3\" endIndex=\"4\" rangeLabel=\"+12\">\n" +
        "Rename this\n§§§diff\n@@ -0,0 +12,1 @@\n+val a = 1\n§§§\n</review_comment>".replace('§', '`')

    private fun json(text: String) = JSONObject(text)

    @Test
    fun aMentionSurvivesTypingAndGoesOutWhole() {
        val draft = ThreadMentionDraft.of("Look at this $threadLink")
        assertEquals("Look at this", draft.body)
        val typed = draft.withBody("Look at this again")
        assertEquals("Look at this again $threadLink", typed)
        val record = ComposerContextWireCodec.collectReferencedContextRecords(typed).single() as ComposerContextWireRecord.Thread
        assertEquals("thr-9", record.threadId)
        // A space at the end stays while the person goes on typing.
        for (words in listOf("", " ", "a", "a ", "a\n", "a\n\n")) {
            assertEquals(words, ThreadMentionDraft.of(ThreadMentionDraft.compose(words, draft.chips)).body)
        }
        // A reference behind a closing fence would keep the code block open for everything after it.
        for (words in listOf("See\n```\na\n```", "See\n```\na\n```\n")) {
            val whole = ThreadMentionDraft.compose(words, draft.chips)
            assertEquals(words, ThreadMentionDraft.of(whole).body)
            assertTrue(whole, whole.lines().last().trim() == threadLink)
        }
    }

    @Test
    fun aTitleWithBackticksIsStillAMention() {
        val link = "[Thread: Fix `login` and `logout`](thread:thr-9)"
        assertEquals("thr-9", ComposerMentionLinks.threadIdOf(ComposerMentionLinks.find(link).single().target))
        assertEquals("", ThreadMentionDraft.of(link).body)
        assertEquals(1, ComposerContextWireCodec.collectReferencedContextRecords(link).size)
        // Quoted as code, the whole link is only an example.
        val example = "Write `[Thread: A](thread:thr-1)`"
        assertTrue(ComposerMentionLinks.find(example).isEmpty())
        assertTrue(ComposerContextWireCodec.collectReferencedContextRecords(example).isEmpty())
        assertEquals(example, ThreadMentionDraft.of(example).body)
    }

    @Test
    fun aMentionInsertedForATitleWithBackticksOrBracketsComesBackWhole() {
        for (title in listOf("Use `a`", "One `tick", "[WIP] list", "back\\slash", "x".repeat(400))) {
            val link = ComposerContextWireCodec.formatThreadMention(title, "thr-1", remoteHostNodeId = null).trim()
            val draft = ThreadMentionDraft.of("Hi $link")
            assertEquals(title, "Hi", draft.body)
            assertEquals(title, 1, draft.chips.size)
            assertEquals("$title keeps its record", 1, ComposerContextWireCodec.collectReferencedContextRecords("Hi $link").size)
        }
    }

    @Test
    fun aKeyboardKeepsItsComposingLettersBesideAChip() {
        val whole = ThreadMentionDraft.of("한 $threadLink")
        val shown = whole.shownIn(TextFieldValue("한 $threadLink", TextRange(1), TextRange(0, 1)))
        assertEquals(TextFieldValue("한", TextRange(1), TextRange(0, 1)), shown)
        val typed = whole.withBody(TextFieldValue("한글", TextRange(2), TextRange(1, 2)))
        assertEquals("한글 $threadLink", typed.text)
        assertEquals(TextRange(1, 2), typed.composition)
    }

    @Test
    fun aSentReviewCommentIsACardAndACopyReadsAsWords() {
        val message = ThreadFeedItem("m1", ThreadMessageKind.USER, "You", "Please fix\n\n$comment", "now", runId = "r0", createdAtEpochMs = 1)
        mounted(HostClient(snapshot().copy(items = listOf(message)))) {
            assertNotNull("${shown()}", find("Login.kt +12"))
            assertNotNull("${shown()}", find("Rename this"))
            assertTrue("${shown()}", shown().none { "review_comment" in it })
        }
        assertEquals("Please fix\n\nLogin.kt +12: Rename this", ComposerContextDisplay.forReading(message.body))
        val example = "`````xml\n$comment\n`````"
        assertEquals("Quoted as code it is an example", example to 0, ComposerReviewComments.split(example).let { it.body to it.comments.size })
    }

    @Test
    fun standingInstructionsAreNeverCopiedEditedOrUsedAsATitle() {
        val rules = "Always answer in French."
        val body = "<standing_instructions version=\"${StandingInstructionsParser.version(rules)}\">\n$rules\n</standing_instructions>\n\nFix the build"
        val target = userMessageActionTarget("k", ThreadFeedItem("m", ThreadMessageKind.USER, "You", body, "now"), "r1")
        assertEquals("Fix the build", target.rawMarkdown)
        assertEquals("Fix the build", target.editText)
        assertEquals("Fix the build", promptAsTitle(body))
        assertEquals("@Browser go", ComposerContextDisplay.forReading(ComposerContextWireCodec.expandCapabilityMentionsForSend("[@Browser](capability:browser) go")))
    }

    // ---- Links (owner request, A-11, A-18, A-27, D1-NEW-02, D1-NEW-07) ----

    @Test
    fun pullRequestAndIssueAddressesAreRecognised() {
        val pull = requireNotNull(ForgeLinks.parse("https://github.com/lidge-jun/goat/pull/7123/files#diff-1"))
        assertEquals("github.com/lidge-jun/goat" to 7123, pull.repositoryKey to pull.number)
        assertFalse(pull.isIssue)
        assertEquals("gitlab.example.com/a/b/c", ForgeLinks.parse("https://gitlab.example.com/a/b/c/-/merge_requests/4#note_9")?.repositoryKey)
        assertEquals(true, ForgeLinks.parse("https://gitlab.com/a/b/-/issues/4")?.isIssue)
        assertEquals(12, ForgeLinks.parse("https://codeberg.org/a/b/pulls/12")?.number)
        assertEquals(12, ForgeLinks.parse("https://bitbucket.org/a/b/pull-requests/12")?.number)
        for (other in listOf("https://github.com/a/b", "https://github.com/a/b/pulls", "https://github.com/a/b/pull/x", "https://goat.si/pull/1", "ftp://github.com/a/b/pull/1")) {
            assertNull(other, ForgeLinks.parse(other))
        }
    }

    @Test
    fun anAbsolutePathStaysOneOrBecomesRelativeToTheWorkspace() {
        fun path(href: String, root: String?) = resolveMarkdownFileLinkRoute(href, env, rawThread, root)?.path?.joinToString("/")
        assertEquals("src/a.ts", path("/home/u/repo/src/a.ts:12", "/home/u/repo"))
        assertEquals(12, resolveMarkdownFileLinkRoute("/home/u/repo/src/a.ts:12", env, rawThread, "/home/u/repo")?.line)
        assertEquals("~/other/a.ts", path("/home/u/other/a.ts", "/home/u/repo"))
        assertEquals("/etc/hosts", MarkdownFileTargets.forWorkspace("/etc/hosts", "/home/u/repo"))
        assertEquals("/home/u/repo/../x", MarkdownFileTargets.forWorkspace("/home/u/repo/../x", "/home/u/repo"))
    }

    @Test
    fun aShortFileNameFindsItsOneFile() {
        val files = listOf("app/a/Scope.kt", "app/b/Other.kt", "lib/b/Other.kt")
        assertEquals("app/a/Scope.kt", MarkdownFileTargets.pick("Scope.kt", "/repo", files))
        assertNull("Two files share the name", MarkdownFileTargets.pick("Other.kt", "/repo", files))
        assertEquals("lib/b/Other.kt", MarkdownFileTargets.pick("lib/b/Other.kt", "/repo", files))
    }

    @Test
    fun aStaticPageOnlyHandsOverWebAndMailLinks() {
        assertTrue(isStaticPageLink("https://goat.si/a?b=c") && isStaticPageLink("mailto:a@b.c"))
        for (url in listOf("javascript:alert(1)", "file:///etc/hosts", "intent://x", "data:text/html,a", "content://a", "")) assertFalse(url, isStaticPageLink(url))
    }

    @Test
    fun onlyTheRepositoryOfAPullRequestLinkMayHoldASlash() {
        val route = (GoatDeepLink.parseAppLink("https://goat.si/pull-requests/env/proj/owner%2Fname/12") as? GoatDeepLink.Detail)?.route
        assertEquals(GoatRoute.PullRequest("env", "proj", "owner/name", 12), route)
        for (bad in listOf("pull-requests/env%2Fx/proj/owner%2Fname/12", "pull-requests/env/proj/..%2Fname/12", "pull-requests/env/proj/%2Fname/12", "threads/env/thr%2F1")) {
            assertNull(bad, GoatDeepLink.parseAppLink("https://goat.si/$bad"))
        }
    }

    // ---- Header (N-03, BT-08) and cards (D1-NEW-01) ----

    @Test
    fun aForkMergesBackAndAnAgentsLaunchDoesNot() {
        val ref = GoatThreadRef(env, rawThread)
        val state = ThreadUiState(threadId = key, hasSnapshot = true, runBoundaries = listOf(ThreadRunBoundary("r1", 1L, 2L)))
        fun target(card: String): String? {
            val meta = LiveGoatCoreClientCardMetadata.parseCardMetadata(env, key, env, emptyMap(), emptyMap(), json(card), 10L)
            return resolveMergeBackTarget(ref, state, null, meta)
        }
        assertEquals("thr-src", target("""{"threadId":"$rawThread","forkedFrom":{"threadId":"thr-src"}}"""))
        assertNull(target("""{"threadId":"$rawThread","launchedBy":{"kind":"launch","threadId":"thr-src","environmentId":null}}"""))
        assertNull(target("""{"threadId":"$rawThread","kind":"subagent","forkedFrom":{"threadId":"thr-src"}}"""))
    }

    // ---- Worktree setup and Work locally (N-02, RP-05, D1-NEW-06) ----

    @Test
    fun aWorktreeInTheMakingShowsItsCardUntilItIsReady() {
        ThreadWorktreePreparations.clearForTests()
        ThreadWorktreePreparations.recordCard(key, json("""{"workspace":{"preparation":"preparing","branch":"goat/x"}}"""), 5L)
        mounted(HostClient(snapshot())) { assertNotNull("${shown()}", shown().firstOrNull { "worktree" in it.lowercase() }) }
        ThreadWorktreePreparations.recordCard(key, json("""{"workspace":{"preparation":"ready"}}"""), 9L)
        assertNull(ThreadWorktreePreparations.of(key))
        mounted(HostClient(snapshot())) { assertNull("${shown()}", shown().firstOrNull { "worktree" in it.lowercase() }) }
    }

    private class LocalStarts(
        private val base: HostClient, lists: si.goat.mobile.preview.PreviewGoatCoreClient = si.goat.mobile.preview.PreviewGoatCoreClient(),
        private val result: (NewTaskStartRequest) -> CoreValueResult<si.goat.mobile.core.models.NewTaskStarted>,
    ) : GoatCoreClient by base, ThreadsListClient by lists {
        val started = mutableListOf<NewTaskStartRequest>()
        /** The requests as they left the phone. A repeated one has to be the same, word for word. */
        val sent = mutableListOf<String>()
        val thread = MutableStateFlow(base.observeThread("host-mac-lan::thread-m3b").value)
        /** Runs after the files are uploaded, before the request leaves. */
        var whileUploading: () -> Unit = {}
        override fun observeThread(threadId: String) = thread
        override val threadsListMetadata = MutableStateFlow(
            mapOf("host-mac-lan::thread-m3b" to ThreadListItemMetadata("host-mac-lan::thread-m3b", "host-mac-lan", projectId = "p1", projectWorkspaceRoot = "/repo")),
        )
        override val pendingThreadDrafts = MutableStateFlow(emptyList<si.goat.mobile.features.threads.PendingThreadDraft>())
        override fun threadKey(environmentId: String, threadId: String) = base.threadKey(environmentId, threadId)
        override suspend fun startNewTask(request: NewTaskStartRequest): CoreValueResult<si.goat.mobile.core.models.NewTaskStarted> {
            val journal = requireNotNull(kotlin.coroutines.coroutineContext[NewTaskStartJournal])
            whileUploading()
            val params = journal.saved ?: "request ${sent.size}"
            journal.onSend(params)
            sent += params
            started += request
            return result(request)
        }
    }

    private val texts = ThreadWorkLocallyTexts({ "unreadable $it" }, "failed", "already started")

    @Test
    fun workLocallyCancelsTheSetupAndStartsTheWaitingMessageInTheProjectFolder() = runTest(UnconfinedTestDispatcher()) {
        ThreadWorkLocally.clearForTests()
        val client = LocalStarts(HostClient(snapshot())) { CoreValueResult.Success(si.goat.mobile.core.models.NewTaskStarted(env, "thr-new")) }
        val steps = mutableListOf<String>()
        val local = ThreadWorkLocally(key, client, backgroundScope, { steps += "problem $it" }) { steps += "cancel"; CoreActionResult.Accepted }
        local.start(Files.createTempDirectory("b25").toFile(), texts = texts) { steps += "open $it" }
        testScheduler.advanceUntilIdle()
        waitFor { steps.size == 2 }
        assertEquals(listOf("cancel", "open $env::thr-new"), steps)
        val request = client.started.single()
        assertEquals(NewTaskWorkspaceMode.LOCAL to "First", request.workspaceMode to request.text)
        assertEquals("/repo" to "p1", request.workspaceRoot to request.projectId)
        assertNull("The same messages never start twice", local.waiting(snapshot()))
    }

    @Test
    fun workLocallyStartsNothingWhenTheSetupCannotBeCancelled() = runTest(UnconfinedTestDispatcher()) {
        ThreadWorkLocally.clearForTests()
        val client = LocalStarts(HostClient(snapshot())) { error("must not start") }
        var problem: CoreActionResult? = null
        val local = ThreadWorkLocally(key, client, backgroundScope, { problem = it }) { CoreActionResult.Rejected("busy") }
        local.start(Files.createTempDirectory("b25").toFile(), texts = texts) {}
        waitFor { problem != null }
        assertEquals(CoreActionResult.Rejected("busy"), problem)
        assertTrue(client.started.isEmpty())
        assertNotNull("It can be tried again", local.waiting(snapshot()))
    }

    @Test
    fun aStartWithoutAnAnswerIsRepeatedUnderTheSameId() = runTest(UnconfinedTestDispatcher()) {
        ThreadWorkLocally.clearForTests()
        var answers = 0
        val client = LocalStarts(HostClient(snapshot())) {
            if (answers++ == 0) CoreValueResult.Failure("no answer", isUnavailable = true, errorCode = RPC_OUTCOME_UNKNOWN)
            else CoreValueResult.Success(si.goat.mobile.core.models.NewTaskStarted(env, "thr-new"))
        }
        val local = ThreadWorkLocally(key, client, backgroundScope, {}) { CoreActionResult.Accepted }
        val folder = Files.createTempDirectory("b25").toFile()
        repeat(2) { round ->
            local.start(folder, texts = texts) {}
            waitFor { client.started.size == round + 1 && !local.isRunning.value }
        }
        assertEquals(1, client.started.map { it.requestId }.distinct().size)
        assertEquals("The same words, not only the same id", listOf("request 0", "request 0"), client.sent)
    }

    private fun workLocally(client: LocalStarts, scope: kotlinx.coroutines.CoroutineScope, steps: MutableList<String>) =
        ThreadWorkLocally(key, client, scope, { steps += (it as CoreActionResult.Rejected).message }) { steps += "cancel"; CoreActionResult.Accepted }

    @Test
    fun workLocallyStartsNothingWhenTheThreadStartedMeanwhile() = runTest(UnconfinedTestDispatcher()) {
        ThreadWorkLocally.clearForTests()
        ThreadWorktreePreparations.clearForTests()
        val client = LocalStarts(HostClient(snapshot())) { error("must not start") }
        client.whileUploading = { client.thread.value = snapshot().copy(runBoundaries = listOf(ThreadRunBoundary("r1", 1L))) }
        val steps = mutableListOf<String>()
        workLocally(client, backgroundScope, steps).start(Files.createTempDirectory("b25").toFile(), texts = texts) { steps += "open" }
        waitFor { steps.isNotEmpty() }
        assertEquals("The running turn is not stopped either", listOf("already started"), steps)
        assertTrue(client.sent.isEmpty())
    }

    @Test
    fun theOldThreadIsAlwaysHeldBeforeItsMessagesStartElsewhere() = runTest(UnconfinedTestDispatcher()) {
        ThreadWorkLocally.clearForTests()
        // A setup that was tried again and is ready shows nothing on the phone while its turn waits for a free slot.
        ThreadWorktreePreparations.clearForTests()
        var answers = 0
        val client = LocalStarts(HostClient(snapshot())) {
            if (answers++ == 0) CoreValueResult.Failure("no answer", isUnavailable = true, errorCode = RPC_OUTCOME_UNKNOWN)
            else CoreValueResult.Success(si.goat.mobile.core.models.NewTaskStarted(env, "thr-new"))
        }
        val steps = mutableListOf<String>()
        val local = workLocally(client, backgroundScope, steps)
        val folder = Files.createTempDirectory("b25").toFile()
        local.start(folder, texts = texts) { steps += "open" }
        waitFor { !local.isRunning.value }
        local.start(folder, texts = texts) { steps += "open" }
        waitFor { !local.isRunning.value }
        assertEquals("Also before the second try", listOf("cancel", "no answer", "cancel", "open"), steps)
    }

    @Test
    fun aRepeatThatNeverLeftKeepsTheFirstStart() = runTest(UnconfinedTestDispatcher()) {
        ThreadWorkLocally.clearForTests()
        val answers = ArrayDeque(
            listOf(
                CoreValueResult.Failure("lost", isUnavailable = true, errorCode = RPC_OUTCOME_UNKNOWN),
                CoreValueResult.Failure("Host is not connected.", isUnavailable = true),
                CoreValueResult.Failure("away", errorCode = "remote_unreachable"),
                CoreValueResult.Failure("No such project", errorCode = "not_found"),
                CoreValueResult.Success(si.goat.mobile.core.models.NewTaskStarted(env, "thr-new")),
            ),
        )
        val client = LocalStarts(HostClient(snapshot())) { answers.removeFirst() }
        val local = workLocally(client, backgroundScope, mutableListOf())
        val folder = Files.createTempDirectory("b25").toFile()
        repeat(5) {
            local.start(folder, texts = texts) {}
            waitFor { !local.isRunning.value }
        }
        val ids = client.started.map { it.requestId }
        assertEquals("One id until the computer refused it", 1, ids.take(4).distinct().size)
        assertTrue("A refused start ends there", ids[4] != ids[0])
    }

    /** Bounded polling for work on another thread. */
    private fun waitFor(done: () -> Boolean) {
        val until = System.nanoTime() + 10_000_000_000L
        while (!done() && System.nanoTime() < until) java.util.concurrent.locks.LockSupport.parkNanos(5_000_000L)
        assertTrue("It did not finish", done())
    }

    // ---- Outbox safety (D5) ----

    private fun failure(code: String?, unavailable: Boolean) = CoreValueResult.Failure("why", isUnavailable = unavailable, errorCode = code)

    @Test
    fun onlyAnAnswerOfTheComputerEndsASavedEntry() {
        val approval = NativeOutboxKind.OFFLINE_APPROVAL
        val message = NativeOutboxKind.THREAD_MESSAGE
        assertFalse(OutboxOutcomes.of(approval, failure("peer_unreachable", unavailable = false), wasSent = true).isRefusal)
        assertTrue(OutboxOutcomes.of(approval, failure("request_not_found", unavailable = false), wasSent = true).isRefusal)
        val lost = OutboxOutcomes.of(message, failure(RPC_OUTCOME_UNKNOWN, unavailable = true), wasSent = true)
        assertEquals(OutboxOutcomes.NO_ANSWER to false, lost.error to lost.isRefusal)
        assertEquals("It never left the phone", "why", OutboxOutcomes.of(message, failure(RPC_OUTCOME_UNKNOWN, unavailable = true), wasSent = false).error)
    }

    @Test
    fun anAnswerForAComputerThatIsAwayStaysInTheQueue() = runTest {
        val bridge = FakeNativeClientBridge()
        bridge.outbox.add(NativeOutboxEntryRecord("a1", "crq-a1", HUB, "thr-1", """{"rpcMethod":"resolve_request","params":{"threadId":"thr-1","requestId":"req-0"}}""", OutboxStatus.QUEUED, NativeOutboxKind.OFFLINE_APPROVAL))
        liveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        runCurrent()
        val sent = bridge.sentRpcs.last { it.method == "resolve_request" }
        bridge.emitChange(NativeClientChange(revision = 99, kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = HUB, requestId = sent.requestId, method = sent.method, ok = false, errorCodeText = "peer_unreachable", errorMessage = "Not reachable"))
        runCurrent()
        assertEquals(listOf("crq-a1" to OutboxStatus.QUEUED), bridge.outbox.map { it.clientRequestId to it.status })
    }

    @Test
    fun aNewConnectionTakesOverTheRetryOfASavedAnswer() {
        val tried = java.util.concurrent.CopyOnWriteArrayList<String>()
        val retry = SavedAnswerRetry(waitMs = 150L)
        retry.arm(env, isWaiting = true) { tried += "old connection" }
        retry.arm(env, isWaiting = true) {
            tried += "new connection"
            if (tried.size < 2) retry.arm(env, isWaiting = true) { tried += "and again" }
        }
        waitFor { tried.size == 2 }
        assertEquals(listOf("new connection", "and again"), tried)
        retry.arm(env, isWaiting = true) { tried += "settled" }
        retry.arm(env, isWaiting = false) {}
        // This one starts later and waits as long, so the settled one would have come before it.
        retry.arm("another computer", isWaiting = true) { tried += "another" }
        waitFor { "another" in tried }
        assertFalse(tried.toString(), "settled" in tried)
    }

    @Test
    fun anAnswerThatRanOutOfTriesIsQueuedAgain() {
        val bridge = FakeNativeClientBridge()
        val entry = NativeOutboxEntryRecord("a1", "crq-a1", env, "thr-1", "{}", OutboxStatus.FAILED, NativeOutboxKind.OFFLINE_APPROVAL, "after max delivery attempts exhausted")
        bridge.outbox += entry
        bridge.outbox += entry.copy(entryId = "m1", clientRequestId = "crq-m1", kind = NativeOutboxKind.THREAD_MESSAGE)
        val notices = LiveGoatCoreClientOutboxNotices()
        assertFalse("Nobody refused it", notices.retireFailedApprovals(bridge, env, emptyMap(), emptyMap(), 1L))
        assertTrue(notices.keepExhaustedAnswers(bridge, env, 1L))
        assertEquals(listOf(OutboxStatus.QUEUED, OutboxStatus.FAILED), bridge.outbox.map { it.status })
        assertTrue("The computer said no", notices.retireFailedApprovals(bridge.apply { outbox[0] = entry }, env, emptyMap(), mapOf("a1" to "Gone"), 1L))
        assertEquals(listOf("m1"), bridge.outbox.map { it.entryId })
    }

    @Test
    fun aFailedReadKeepsTheLastListAndSettlesNothing() {
        val memory = OutboxReadMemory()
        val entry = NativeOutboxEntryRecord("e1", "c1", env, "t", "{}", OutboxStatus.QUEUED)
        assertEquals(listOf(entry), memory.read(env) { listOf(entry) })
        try {
            assertEquals(listOf(entry), memory.read(env) { error("disk") })
            assertTrue(OutboxReadMemory.lastReadFailed)
            memory.forget { it.clientRequestId == "c1" }
            assertTrue(memory.read(null) { error("disk") }.isEmpty())
        } finally {
            memory.read(env) { emptyList() }
        }
        assertFalse(OutboxReadMemory.lastReadFailed)
    }

    // ---- Streaming and page items (RP-11, AS-08, FR-20, D4-NEW-13, D1-NEW-08, D1-NEW-15, D1-NEW-18) ----

    @Test
    fun aLostPieceOfTextIsAskedForOnceAndARepeatedOneIsNotShownTwice() {
        val offsets = TextStreamOffsets()
        assertEquals(TextAppendStep.Add("Hello "), offsets.step("i", "Hello ", 0, replace = false))
        assertEquals(TextAppendStep.Add("wor"), offsets.step("i", "o wor", 4, replace = false))
        assertEquals(TextAppendStep.Gap(isNew = true), offsets.step("i", "!", 20, replace = false))
        assertEquals(TextAppendStep.Gap(isNew = false), offsets.step("i", "?", 21, replace = false))
        assertEquals(TextAppendStep.Replace("Hello world!?"), offsets.step("i", "Hello world!?", 0, replace = true))
        assertEquals(TextAppendStep.Add(" Yes"), offsets.step("i", " Yes", 13, replace = false))
        assertEquals("An older computer sends no offset", TextAppendStep.Add("ab"), offsets.step("old", "ab", null, replace = false))
        assertEquals(TextAppendStep.Add("cd"), offsets.step("old", "cd", null, replace = false))
    }

    @Test
    fun aGapInAnAnswerAsksTheComputerForTheWholeText() = runTest {
        val bridge = FakeNativeClientBridge()
        val client = liveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        val socket = bridge.openedManagedSockets.last { it.first == HUB }.second.socketId
        fun append(text: String, offset: Int, replace: Boolean = false) = bridge.emitInboundFrame(
            HUB, socket, """{"type":"text_append","subId":"sub-1","threadId":"thr-1","itemId":"i1","streamKind":"assistant_text","offset":$offset,"text":"$text"${if (replace) ",\"replace\":true" else ""}}""",
        )
        append("Hello", 0)
        append("lost", 20)
        append("later", 24)
        runCurrent()
        val asked = bridge.sentRawTextFrames.map { json(it.second) }.filter { it.optString("type") == "resync_item" }
        assertEquals(listOf("sub-1" to "i1"), asked.map { it.optString("subId") to it.optString("itemId") })
        val shown = client.observeStreamingDelta(HostScopedThreadId.format(HUB, "thr-1"))
        assertEquals("Nothing is shown past the hole", "Hello", shown.value)
        append("Hello again", 0, replace = true)
        append("!", 11)
        runCurrent()
        assertEquals("Hello again!", shown.value)
    }

    private fun parse(item: String) = LiveGoatCoreClientItemParser.parseCompletedTurnItem(json(item), 3L, 0, "now", "r1", 9_000L, emptyMap(), mapOf("r1" to 1_000L))

    @Test
    fun aCommandKnowsWhatItReadAndHowLongItTook() {
        parse("""{"id":"c1","type":"command_execution","command":"rg x","status":"completed","startedAt":"2026-12-23T10:00:00Z","completedAt":"2026-12-23T10:00:12.400Z","commandActions":[{"type":"read","path":"a.kt"},{"type":"search","query":"x"},{"type":"listFiles"}]}""")
        val facts = requireNotNull(ThreadItemFactsStore.of("c1"))
        assertEquals(listOf("READ", "SEARCH", "LIST"), facts.commandActions.map { it.type.name })
        assertEquals("12s", threadItemElapsedLabel(facts.elapsedMs))
        parse("""{"id":"c2","type":"command_execution","command":"ls","status":"completed"}""")
        assertNull("The start of the turn says nothing about one step", ThreadItemFactsStore.of("c2"))
        assertEquals(listOf(null, "0.4s", "3m 5s", "1h 1m"), listOf(20L, 420L, 185_000L, 3_660_000L).map(::threadItemElapsedLabel))
    }

    @Test
    fun whatAScheduleSentIsShownAndOtherSystemInputIsNot() {
        fun input(requestId: String) = LiveGoatCoreClientItemParser.parseFlatFeedItem(
            json("""{"type":"input.accepted","seq":4,"inputId":"in-1","from":{"kind":"system"},"clientRequestId":"$requestId","text":"Check the build"}"""), 0, "now", "r1", 5L,
        )
        assertEquals("Check the build" to ThreadMessageKind.USER, input("fire_abc")?.let { it.body to it.kind })
        assertEquals("Check the build", input("whdel-1")?.body)
        assertNull(input("wake-1"))
    }

    @Test
    fun anApprovalFromAScriptNamesItsBlockedCall() {
        val cell = requireNotNull(json("""{"codeCellApproval":{"blockedPath":"github.create_issue","blockedLine":7,"blockedArgsSummary":"title: Bug","completedSteps":[{"stepIndex":0,"path":"github.list","status":"ok"}]}}""").codeCellApproval())
        assertEquals("github.create_issue" to "title: Bug", cell.blockedPath to cell.argsSummary)
        assertEquals(listOf("github.list"), cell.completedSteps.map { it.path })
        assertNull(json("""{"requestId":"req-2"}""").codeCellApproval())
    }

    @Test
    fun aRestoreListsItsFilesWithLostEditsFirst() {
        val files = ThreadRestoreFiles.of(json("""{"created":[{"path":"n.kt"}],"modified":[{"path":"a.kt"},{"path":"z.kt"}],"deleted":[{"path":"d.kt"}],"dirtyConflicts":["z.kt"]}"""))
        assertEquals(listOf("z.kt", "a.kt", "d.kt", "n.kt"), files.map { it.path })
        assertEquals(listOf("z.kt"), files.filter { it.isEditedOutside }.map { it.path })
    }

    @Test
    fun aDeletedThreadIsRecognisedByTheWordsOfTheStore() {
        fun problem(message: String) = LiveThreadOpenLoader.problemOf(CoreValueResult.Failure(message, errorCode = "store_error"), connected = true)
        assertEquals(ThreadLoadProblem.DELETED, problem("thread thr-1 does not exist"))
        assertEquals(ThreadLoadProblem.HOST_ERROR, problem("disk full"))
    }

    // ---- Model switch during a run (D1-NEW-09) ----

    @Test
    fun anotherProviderWaitsForTheTurnToEnd() = runTest(UnconfinedTestDispatcher()) {
        val running = MutableStateFlow(true)
        val applied = mutableListOf<String>()
        val hold = ThreadModelSwitchHold(backgroundScope, running) { applied += it.modelLabel }
        val codex = ComposerSelection(modelId = "a", modelLabel = "A", providerInstanceId = "codex")
        val claude = ComposerSelection(modelId = "b", modelLabel = "B", providerInstanceId = "claude")
        assertFalse("The same provider switches at once", hold.holds(codex.copy(modelId = "c"), codex, isRunning = true))
        assertTrue(hold.holds(claude, codex, isRunning = true))
        assertTrue(applied.isEmpty())
        running.value = false
        assertEquals(listOf("B"), applied)
        running.value = true
        hold.holds(claude, codex, isRunning = true)
        hold.holds(codex.copy(effort = "high"), codex, isRunning = true)
        assertEquals("Another effort keeps the pick waiting", claude, hold.pending.value)
        hold.cancel()
        running.value = false
        assertEquals("A cancelled pick is never applied", listOf("B"), applied)
        assertFalse(hold.holds(claude, codex, isRunning = false))
    }

    // ---- Saved scripts (D4-NEW-01), the Agents sheet (FR-05), exit codes (FR-16), big pictures (NQ-05), drops (D1-NEW-12) ----

    @Test
    fun scriptsSavedInGoatReplaceThoseOfTheFileAndBringTheirCommand() = runTest(UnconfinedTestDispatcher()) {
        ThreadSavedProjectScripts.clearForTests()
        clearProjectScriptsCacheForTest()
        val client = HostClient(snapshot(), answer = { """{"workspaceFile":{"exists":true,"contents":"{\"scripts\":[{\"id\":\"f\",\"name\":\"File\",\"command\":\"make\"}]}"}}""" })
        assertEquals(listOf("File"), loadThreadProjectScriptsCached(client, key, env, "/repo", nowMs = 1L).map { it.label })
        HostLiveFeatureFrameBus.dispatch(env, json("""{"type":"projects","projects":[{"id":"p1","title":"P","workspaceRoot":"/repo","scripts":[{"id":"s1","name":"Test","command":"npm test"}]}]}"""))
        val scripts = loadThreadProjectScriptsCached(client, key, env, "/repo/", nowMs = 2L)
        assertEquals(listOf("Test" to true), scripts.map { it.label to it.isSavedInGoat })
        ThreadSavedProjectScripts.stageIfSaved(GoatThreadRef(env, rawThread), scripts, "s1")
        assertEquals(" npm test\r", takePendingTerminalLaunch(PendingTerminalLaunchTarget(env, rawThread, "s1"))?.initialInput)
        HostLiveFeatureFrameBus.dispatch(env, json("""{"type":"projects","projects":[{"id":"p1","title":"P","workspaceRoot":"/repo","repositoryActionsEnabled":false}]}"""))
        assertTrue("The file's scripts were turned off", loadThreadProjectScriptsCached(client, key, env, "/repo", nowMs = 3L).isEmpty())
        ThreadSavedProjectScripts.clearForTests()
        clearProjectScriptsCacheForTest()
    }

    @Test
    fun aLinkNoAppTakesDoesNotEndTheApp() {
        val browser = object : androidx.compose.ui.platform.UriHandler {
            override fun openUri(uri: String) = throw IllegalArgumentException("No app for $uri")
        }
        val links = MessageLinkHandler(browser, null, { null }, kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.Job()))
        links.openUri("mailto:a@b.c")
        links.openUri("https://goat.si")
    }

    @Test
    fun localhostInAMessageIsTheComputerAndNeverThisPhone() {
        fun target(kind: ConnectionRouteKind, endpoint: String): LoopbackTarget? {
            val base = HostClient(snapshot())
            val client = object : GoatCoreClient by base, GoatRichContentHost {
                override val workspace = MutableStateFlow(base.workspace.value.copy(hosts = base.workspace.value.hosts.map { if (it.id == env) it.copy(name = "Studio", routeKind = kind, endpointSummary = endpoint) else it }))
            }
            return RichContentWebLinks.loopback(RichContentScope(client, env, rawThread, "Studio"), "http://localhost:3000/a?b#c")
        }
        assertEquals(LoopbackTarget.Reachable("http://192.168.0.7:3000/a?b#c"), target(ConnectionRouteKind.DIRECT_LAN, "192.168.0.7:4433"))
        assertEquals(LoopbackTarget.Reachable("http://100.64.0.2:3000/a?b#c"), target(ConnectionRouteKind.TAILSCALE, "100.64.0.2:4433"))
        assertEquals(LoopbackTarget.OnlyThere("localhost:3000", "Studio"), target(ConnectionRouteKind.TAILSCALE, "192.168.0.7:4433"))
        assertEquals(LoopbackTarget.OnlyThere("localhost:3000", "Studio"), target(ConnectionRouteKind.PEN_RELAY, "wss://relay.example.com"))
    }

    @Test
    fun whatIsDroppedOnTheThreadReachesItsComposer() = runTest(UnconfinedTestDispatcher()) {
        val drafts = ThreadDraftStore(persistence = null)
        val client = HostClient(snapshot())
        val model = ThreadViewModel(key, client, backgroundScope, draftStore = drafts)
        model.updateDraftText("See")
        val app = org.robolectric.RuntimeEnvironment.getApplication()
        val file = java.io.File(app.cacheDir, "notes.txt").apply { writeText("hello") }
        val channel = AdaptiveDragDropHandoffChannel()
        var released = false
        channel.submitDrop(
            AdaptiveDropResult(
                listOf(
                    AdaptiveDropPayload.TextSnippet("this text", "text/plain"),
                    AdaptiveDropPayload.Attachment(android.net.Uri.fromFile(file).toString(), "notes.txt", "text/plain", 5L, isImage = false, isVideo = false),
                ),
                emptyList(),
            ),
        ) { released = true }
        ThreadComposerPasteController(app, client, model, backgroundScope).attachDropped(requireNotNull(channel.consumeDropWithRelease()), maxFileBytes = 1_000L)
        assertEquals("See\nthis text", drafts.get(key).draftText)
        assertEquals(listOf("notes.txt"), drafts.get(key).attachments.map { it.name })
        assertTrue("The permission is given back", released)
        val copy = requireNotNull(drafts.get(key).attachments.single().uriString)
        assertTrue("The draft points at the app's own copy: $copy", copy != android.net.Uri.fromFile(file).toString() && java.io.File(requireNotNull(android.net.Uri.parse(copy).path)).readText() == "hello")
        assertNull(channel.pendingDrop)
    }
}
