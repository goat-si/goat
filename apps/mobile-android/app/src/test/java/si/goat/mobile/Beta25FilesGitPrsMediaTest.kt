package si.goat.mobile

import si.goat.mobile.features.prs.data.PullRequestLiveSubscriptionStore
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.media.MediaCapabilitiesResponse
import si.goat.mobile.core.media.MediaEditImageArgs
import si.goat.mobile.core.media.MediaGenerateImageArgs
import si.goat.mobile.core.media.MediaGenerateVideoArgs
import si.goat.mobile.core.media.MediaGenerationResult
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaInputUploadResult
import si.goat.mobile.core.media.MediaLibraryItem
import si.goat.mobile.core.media.MediaLibraryUpdateArgs
import si.goat.mobile.core.media.PreviewMediaHostCalls
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.diff.registerDevToolsDestinations
import si.goat.mobile.features.devtools.files.FilesBrowserViewModel
import si.goat.mobile.features.devtools.files.WorkspaceFileRichKind
import si.goat.mobile.features.devtools.files.WorkspaceRichMediaState
import si.goat.mobile.features.git.GitActionStateStore
import si.goat.mobile.features.git.GitLiveSubscriptionStore
import si.goat.mobile.features.git.openPullRequestRoute
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.mcpapp.McpAppTestComposeHost
import si.goat.mobile.features.media.studio.FleetRoutedMediaHostCalls
import si.goat.mobile.features.prs.registerPullRequestDestinations
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.registerGitNotesMediaDestinations
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * Beta .25 lane A3: files, Git, issues, pull requests and Media Studio. The screens are the real routes on the client chain
 * the app uses, and each action is checked as the frame that leaves the phone. Only names that Beta .24 also has are used, so
 * the same file shows each finding failing there. Beta25FilesGitPrsPartsTest holds the parts that are new.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w480dp-h2400dp")
class Beta25FilesGitPrsMediaTest {
    private val bridge = FakeNativeClientBridge()
    private val clientScope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
    private lateinit var live: LiveGoatCoreClient
    private lateinit var client: GoatCoreClient
    private val answers = HashMap<String, (JSONObject) -> String>()
    private val refusals = HashMap<String, Pair<String, String>>()
    private val ref = GoatThreadRef(ENV, THREAD)
    private lateinit var navigator: GoatNavigator

    @Before
    fun setUp() {
        GitLiveSubscriptionStore.resetForTesting()
        GitActionStateStore.clearAllForTest()
        bridge.rpcResponder = { rpc ->
            val refusal = refusals[rpc.method]
            if (refusal == null) {
                true to (answers[rpc.method]?.invoke(JSONObject(rpc.paramsJson)) ?: "{}")
            } else {
                bridge.emitChange(
                    NativeClientChange(
                        kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = ENV, requestId = rpc.requestId, method = rpc.method,
                        ok = false, errorCodeText = refusal.first, errorMessage = refusal.second, revision = 1L,
                    ),
                )
                false to "{}"
            }
        }
        live = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, ioDispatcher = Dispatchers.Unconfined)
        bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = SOCKET, attachmentEpoch = 1L, connected = true,
            ),
        )
        frame("""{"type":"phone_hello","environmentId":"$ENV","label":"Mac Studio"}""")
        projects("github.com/goat-si/goat")
        live.runtime.workspaceFlow.update { it.copy(threads = listOf(thread())) }
        val cutover = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        client = HotShellOverlayGoatCoreClient(
            gated = CutoverGatedGoatCoreClient(
                penChannel = PenChannel.DEV, cutoverState = cutover, underlyingProvider = { live },
                scope = clientScope, ioDispatcher = Dispatchers.Unconfined,
            ),
            cutoverState = cutover, hotShellWorkspace = MutableStateFlow(null), scope = clientScope, dispatcher = Dispatchers.Unconfined,
        )
    }

    @After
    fun tearDown() {
        clientScope.cancel()
        GitLiveSubscriptionStore.resetForTesting()
        GitActionStateStore.clearAllForTest()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(400))
    }

    // D4-NEW-02: the head goes only with a merge the provider can tie to one ------------------------------------------------

    private fun merges() = sent("pull_request_run_action").map { it.getJSONObject("input") }

    @Test
    fun d4new02_aMergeCarriesTheHeadWhereTheProviderTakesOne() {
        answerPullRequest(headMethods = listOf("squash"))
        onPullRequest { confirmMerge("Squash and merge") }
        assertEquals(HEAD, merges().single().getString("headSha"))
    }

    @Test
    fun d4new02_aMergeMethodThatTakesNoHeadGoesWithoutOne() {
        answerPullRequest(headMethods = listOf("rebase"))
        onPullRequest { confirmMerge("Squash and merge") }
        assertFalse("${merges()}", merges().single().has("headSha"))
    }

    /** Somebody pushes while the page is open. The computer answers from its cache until it is asked to refresh. */
    private fun pushCommit() {
        val before = requireNotNull(answers["pull_request_get"])
        var isRefreshed = false
        answers["pull_request_get"] = { params ->
            if (params.optBoolean("refresh")) isRefreshed = true
            if (isRefreshed) before(params).replace(HEAD, "ffff99") else before(params)
        }
    }

    @Test
    fun p3i2_mergeStopsAtANewCommitWhereTheHostCannotCheckTheHead() {
        answerPullRequest(headMethods = listOf("rebase"))
        onPullRequest {
            pushCommit()
            confirmMerge("Squash and merge")
            assertEquals("Nobody has seen the new commit", emptyList<JSONObject>(), merges())
            assertNotNull("${texts()}", find("New commits arrived"))
        }
    }

    @Test
    fun p3i2_theNextTryMergesWhatIsOnScreenNow() {
        answerPullRequest(headMethods = listOf("rebase"))
        onPullRequest {
            pushCommit()
            confirmMerge("Squash and merge")
            click("OK")
            confirmMerge("Squash and merge")
            assertEquals(1, merges().size)
        }
    }

    /** The computer tells the open page about a push, and answers with the new commit from then on. */
    private fun pushLive() {
        val before = requireNotNull(answers["pull_request_get"])
        answers["pull_request_get"] = { params -> before(params).replace(HEAD, "ffff99") }
        val change = JSONObject(
            """{"type":"pull_request_changed","subId":"live","detail":{"summary":{"host":"github.com","repository":"goat-si/goat","number":700,"title":"배선",
                "state":"open","baseBranch":"goat2","headBranch":"feat"},"headSha":"ffff99"}}""",
        )
        assertTrue(PullRequestLiveSubscriptionStore.acceptFrame(ENV, change))
    }

    @Test
    fun p3i2_aPushWhileTheQuestionIsOpenIsNotMerged() {
        try {
            answerPullRequest(headMethods = listOf("squash"))
            onPullRequest {
                confirmMerge("Squash and merge") { pushLive(); settle() }
                assertEquals("The commit the person saw, which the computer refuses now", HEAD, merges().single().getString("headSha"))
            }
        } finally {
            PullRequestLiveSubscriptionStore.resetForTesting()
        }
    }

    @Test
    fun p3i2_aPushWhileTheQuestionIsOpenStopsAMergeWithoutAHead() {
        try {
            answerPullRequest(headMethods = listOf("rebase"))
            onPullRequest {
                confirmMerge("Squash and merge") { pushLive(); settle() }
                assertEquals(emptyList<JSONObject>(), merges())
                assertNotNull("${texts()}", find("New commits arrived"))
            }
        } finally {
            PullRequestLiveSubscriptionStore.resetForTesting()
        }
    }

    @Test
    fun p3i2_aPushWhileTheQuestionIsOpenDoesNotGoIntoAMergeQueue() {
        try {
            answerPullRequest(headMethods = listOf("squash"), queue = """{"enabled":true,"entry":null}""")
            onPullRequest {
                confirmMerge("Squash and merge") { pushLive(); settle() }
                assertEquals(emptyList<JSONObject>(), merges())
                assertNotNull("${texts()}", find("New commits arrived"))
            }
        } finally {
            PullRequestLiveSubscriptionStore.resetForTesting()
        }
    }

    @Test
    fun p3i2_aMergeThatCannotBeCheckedIsNotSent() {
        answerPullRequest(headMethods = listOf("rebase"))
        onPullRequest {
            answers["pull_request_get"] = { "not json" }
            confirmMerge("Squash and merge")
            assertEquals(emptyList<JSONObject>(), merges())
        }
    }

    @Test
    fun p3i2_anOldAnswerDoesNotCountAsACheck() {
        answerPullRequest(headMethods = listOf("rebase"))
        onPullRequest {
            val answer = requireNotNull(bridge.rpcResponder)
            bridge.rpcResponder = { rpc ->
                if (rpc.method == "pull_request_get" && JSONObject(rpc.paramsJson).optBoolean("refresh")) {
                    refusals[rpc.method] = "forge_unavailable" to "GitHub did not answer"
                } else {
                    refusals.remove("pull_request_get")
                }
                answer(rpc)
            }
            confirmMerge("Squash and merge")
            assertEquals("The computer could not look, so nobody knows about new commits", emptyList<JSONObject>(), merges())
        }
    }

    @Test
    fun d4new02_aMergeIntoAMergeQueueGoesWithoutTheHead() {
        answerPullRequest(headMethods = listOf("squash"), queue = """{"enabled":true,"entry":null}""")
        onPullRequest { confirmMerge("Squash and merge") }
        assertFalse("${merges()}", merges().single().has("headSha"))
    }

    // D4-NEW-03: nothing done for a relayed computer changes the relaying one ----------------------------------------------

    @Test
    fun d4new03_aRelayedComputerGetsReadsAndNewImagesOnly() = runBlocking {
        val changes = mutableListOf<String>()
        val preview = PreviewMediaHostCalls()
        val hub = object : MediaHostCalls by preview {
            override suspend fun setMediaProviderEnabled(environmentId: String, provider: String, enabled: Boolean): CoreValueResult<MediaCapabilitiesResponse> {
                changes += "toggle"; return preview.setMediaProviderEnabled(environmentId, provider, enabled)
            }
            override suspend fun saveMediaProviderKey(environmentId: String, provider: String, apiKey: String): CoreValueResult<MediaCapabilitiesResponse> {
                changes += "key"; return preview.saveMediaProviderKey(environmentId, provider, apiKey)
            }
            override suspend fun deleteMediaProviderKey(environmentId: String, provider: String): CoreValueResult<MediaCapabilitiesResponse> {
                changes += "forget key"; return preview.deleteMediaProviderKey(environmentId, provider)
            }
            override suspend fun updateMediaItem(environmentId: String, itemId: String, args: MediaLibraryUpdateArgs): CoreValueResult<MediaLibraryItem> {
                changes += "update"; return preview.updateMediaItem(environmentId, itemId, args)
            }
            override suspend fun deleteMediaItem(environmentId: String, itemId: String): CoreValueResult<Unit> {
                changes += "delete"; return preview.deleteMediaItem(environmentId, itemId)
            }
            override suspend fun uploadMediaInput(environmentId: String, bytes: ByteArray, mimeType: String): CoreValueResult<MediaInputUploadResult> {
                changes += "upload"; return preview.uploadMediaInput(environmentId, bytes, mimeType)
            }
            override suspend fun editMediaImage(environmentId: String, args: MediaEditImageArgs): CoreValueResult<MediaGenerationResult> {
                changes += "edit"; return preview.editMediaImage(environmentId, args)
            }
            override suspend fun generateMediaVideo(environmentId: String, args: MediaGenerateVideoArgs): CoreValueResult<MediaGenerationResult> {
                changes += "video"; return preview.generateMediaVideo(environmentId, args)
            }
            override suspend fun generateMediaImage(environmentId: String, args: MediaGenerateImageArgs): CoreValueResult<MediaGenerationResult> {
                changes += "image for $environmentId"; return preview.generateMediaImage(environmentId, args)
            }
        }
        val calls = FleetRoutedMediaHostCalls(hub, "peer", "wire")
        suspend fun changeEverything(env: String): List<CoreValueResult<*>> = listOf(
            calls.setMediaProviderEnabled(env, "openai", false),
            calls.saveMediaProviderKey(env, "openai", "key"),
            calls.deleteMediaProviderKey(env, "openai"),
            calls.updateMediaItem(env, "item", MediaLibraryUpdateArgs(saved = true)),
            calls.deleteMediaItem(env, "item"),
            calls.uploadMediaInput(env, ByteArray(4), "image/png"),
            calls.editMediaImage(env, MEDIA_EDIT),
            calls.generateMediaVideo(env, MEDIA_VIDEO),
        )
        val refused = changeEverything("peer") + changeEverything("wire")
        assertTrue("$refused", refused.all { it is CoreValueResult.Failure })
        assertEquals("nothing reached the relaying computer", emptyList<String>(), changes)
        calls.generateMediaImage("peer", MEDIA_IMAGE)
        assertEquals("a new image is made on the peer", listOf("image for wire"), changes)
        changeEverything("directly-paired")
        assertEquals("a paired computer takes every change", 9, changes.size)
    }

    // DV-02: a text file is edited and saved -------------------------------------------------------------------------------

    private fun answerFile(text: String = "one\ntwo\n", version: String = "v1") {
        answers["workspace_read_file"] = { params ->
            JSONObject().put(
                "workspaceFile",
                JSONObject().put("relativePath", params.getString("relativePath")).put("contents", text).put("version", version)
                    .put("exists", true).put("truncated", false).put("byteLength", text.length)
                    .put("textFormat", JSONObject().put("encoding", "utf-8").put("bom", true).put("lineEnding", "crlf")),
            ).toString()
        }
    }

    private fun file(vararg path: String) = GoatRoute.ThreadFile(GoatFilesScope(ENV, THREAD, cwd = CWD), path.toList(), null)

    private fun writes() = sent("workspace_write_file")

    @Test
    fun dv02_aSaveSendsTheVersionThatWasReadAndKeepsTheFormat() {
        answerFile()
        mount(file("notes", "a.txt")) {
            click("File actions")
            click("Edit")
            type("Contents of notes/a.txt", "one\n2\n")
            click("Save")
            val write = writes().single()
            assertEquals("notes/a.txt", write.getString("relativePath"))
            assertEquals("one\n2\n", write.getString("contents"))
            assertEquals("v1", write.getString("expectedVersion"))
            assertEquals(THREAD, write.getString("threadId"))
            val format = write.getJSONObject("textFormat")
            assertEquals("crlf", format.getString("lineEnding"))
            assertEquals(true, format.getBoolean("bom"))
            assertNull("the editor closes", find("Save"))
        }
    }

    @Test
    fun dv02_aFileChangedOnTheComputerIsNeverOverwrittenWithoutAsking() {
        answerFile()
        refusals["workspace_write_file"] = "conflict" to "File changed on disk"
        mount(file("a.txt")) {
            click("File actions")
            click("Edit")
            type("Contents of a.txt", "mine\n")
            answerFile("theirs\n", "v2")
            click("Save")
            assertNotNull("${texts()}", find("This file changed on the computer"))
            assertEquals("asks before a second write", 1, writes().size)
            refusals.clear()
            click("Overwrite")
            assertEquals("v2", writes().last().getString("expectedVersion"))
            assertEquals("mine\n", writes().last().getString("contents"))
        }
    }

    @Test
    fun dv02_leavingAnUnsavedEditAsksFirst() {
        answerFile()
        mount(file("a.txt")) {
            click("File actions")
            click("Edit")
            type("Contents of a.txt", "mine\n")
            click("Close editor")
            click("Keep editing")
            assertNotNull("the text is still there", find("mine\n"))
            click("Close editor")
            click("Discard")
            assertNull(find("Save"))
            assertEquals(0, writes().size)
        }
    }

    @Test
    fun dv02_unsavedTextIsThereAgainWhenTheScreenWentAwayWithoutAQuestion() {
        answerFile()
        mount(file("kept.txt")) {
            click("File actions")
            click("Edit")
            type("Contents of kept.txt", "mine\n")
        }
        answerFile("theirs\n", "v2")
        mount(file("kept.txt")) {
            assertNotNull("${texts()}", find("mine\n"))
            click("Save")
            assertEquals("the version the text was written on", "v1", writes().last().getString("expectedVersion"))
        }
        mount(file("kept.txt")) { assertNull("saved text does not come back", find("Save")) }
    }

    @Test
    fun dv02_aDeletedFileThatIsBackIsNotReplacedWithoutAsking() {
        answerFile()
        refusals["workspace_write_file"] = "not_found" to "The file was deleted on disk."
        mount(file("a.txt")) {
            click("File actions")
            click("Edit")
            type("Contents of a.txt", "mine\n")
            click("Save")
            assertNotNull("${texts()}", find("This file was deleted on the computer"))
            refusals["workspace_read_file"] = "failed_precondition" to "The file is binary and cannot be shown as text."
            click("Create again")
            assertNotNull("${texts()}", find("This file changed on the computer"))
            click("Keep editing")
            click("Save")
            refusals.clear()
            answerFile("back again\n", "v9")
            click("Create again")
            assertNotNull("${texts()}", find("This file changed on the computer"))
            assertTrue("nothing was written over it", writes().all { it.has("expectedVersion") })
            click("Use the computer’s version")
            click("Close editor")
        }
    }

    // DV-12 and DV-13: find in the file, go to a line ----------------------------------------------------------------------

    @Test
    fun dv12_findAndGoToLineReachLinesPastTheFirstPage() {
        answerFile((1..900).joinToString("\n") { if (it == 700) "needle here" else "line $it" })
        mount(file("big.txt")) {
            assertNull(find("needle here"))
            click("File actions")
            click("Find in file")
            type("Find in file", "NEEDLE")
            assertNotNull("${texts().takeLast(20)}", find("needle here"))
            assertNotNull("one match", find("1/1"))
            click("Close find")
            click("File actions")
            click("Go to line")
            type("Line number", "5")
            click("Go")
            assertNotNull(find("line 5"))
        }
    }

    // D4-NEW-16 and A-07: files that are no text, and full paths ------------------------------------------------------------

    private class FilesHost(private val read: (String) -> CoreValueResult<String>) : GoatCoreClient by PreviewGoatCoreClient(), LiveViewHostRpc {
        val calls = mutableListOf<Pair<String, String>>()

        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> {
            val path = params.optString("relativePath")
            calls += method to path
            return when (method) {
                "workspace_read_file" -> read(path)
                "workspace_asset_url" -> CoreValueResult.Success("""{"assetUrl":{"relativeUrl":"/api/assets/t/file"}}""")
                else -> CoreValueResult.Success("{}")
            }
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

        override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String): CoreValueResult<Pair<ByteArray, String>> =
            CoreValueResult.Success(byteArrayOf(0, 1, 2) to "application/octet-stream")
    }

    @Test
    fun d4new16_aFileThatIsNoTextIsOfferedToOtherApps() = runTest(UnconfinedTestDispatcher()) {
        for (failure in listOf(
            CoreValueResult.Failure("refused", errorCode = "binary_file"),
            CoreValueResult.Failure("File is binary", errorCode = "failed_precondition"),
        )) {
            for (path in listOf("plan.docx", "data.unknown")) {
                val host = FilesHost { failure }
                val files = FilesBrowserViewModel(threadId = "t", coreClient = host, scope = backgroundScope)
                files.openFilePreview(path)
                val media = files.uiState.value.richMediaState
                assertTrue("$path: $media", media is WorkspaceRichMediaState.Ready && media.kind == WorkspaceFileRichKind.EXTERNAL_BINARY)
            }
        }
    }

    @Test
    fun a07_aFullPathKeepsItsLeadingSlash() {
        answerFile()
        mount(file("", "etc", "hosts")) { assertNotNull("${texts()}", find("two")) }
        assertEquals("/etc/hosts", sent("workspace_read_file").last().getString("relativePath"))
    }

    @Test
    fun a07_aFullPathInsideTheWorkspaceIsOpenedAsAWorkspaceFile() {
        answerFile()
        mount(file("", "work", "goat", "docs", "a.txt")) { assertNotNull("${texts()}", find("two")) }
        assertEquals("docs/a.txt", sent("workspace_read_file").last().getString("relativePath"))
    }

    // D4-NEW-12, DV-05, D4-NEW-34, A-06: issues --------------------------------------------------------------------------

    private fun answerIssue(body: String = "Steps with **bold** and [the fix](https://github.com/goat-si/goat/pull/700)") {
        answers["issue_get"] = {
            JSONObject().put(
                "issue",
                JSONObject().put("host", "github.com").put("repository", "goat-si/goat").put("number", 12).put("title", "Crash").put("state", "open")
                    .put("body", body).put("url", "https://github.com/goat-si/goat/issues/12"),
            ).toString()
        }
        answers["issue_comments"] = {
            """{"issueComments":{"items":[{"id":1,"author":{"login":"mina"},"body":"See [the other one](https://github.com/goat-si/goat/issues/9) and ~~this~~","createdAt":"2026-12-01T00:00:00Z"}],"hasOlder":false,"page":1}}"""
        }
        answers["issue_write"] = { params ->
            when (params.getJSONObject("input").getString("kind")) {
                "capabilities" -> """{"issueWrite":{"kind":"capabilities","accountId":"acc","create":true,"comment":true,"update":true,"metadata":true}}"""
                "candidates" -> """{"issueWrite":{"kind":"candidates","labels":["bug","android"],"assignees":["jun","mina"],"truncated":false}}"""
                else -> """{"issueWrite":{"kind":"created","number":13,"url":"https://github.com/goat-si/goat/issues/13"}}"""
            }
        }
    }

    private fun issue(number: Int = 12) = GoatRoute.IssueDetail(ENV, "proj-goat", "github.com", "goat-si/goat", number)

    @Test
    fun d4new12_issueTextIsDrawnAsMarkdownAndItsLinksOpenInTheApp() {
        answerIssue()
        mount(issue()) {
            assertTrue("${texts()}", texts().any { it.trim() == "Steps with bold and the fix" })
            assertTrue("${texts()}", texts().none { "**" in it || "~~" in it || "](" in it })
            follow("the fix")
            assertEquals(GoatRoute.PullRequest(ENV, "proj-goat", "goat-si/goat", 700), navigator.topRoute)
        }
        mount(issue()) {
            follow("the other one")
            assertEquals(issue(9), navigator.topRoute)
        }
        assertNull("no browser", startedUrl())
    }

    @Test
    fun d4new34_anIssueOpensInTheBrowser() {
        answerIssue()
        mount(issue()) { click("Open in browser") }
        assertEquals("https://github.com/goat-si/goat/issues/12", startedUrl())
    }

    @Test
    fun dv05_aNewIssueStartsWithTheChosenLabelsAndPeople() {
        answerIssue()
        mount(GoatRoute.IssueCreate(ENV, "proj-goat", "github.com", "goat-si/goat")) {
            type("Title", "First")
            click("bug")
            click("mina")
            click("Create issue")
        }
        val input = sent("issue_write").map { it.getJSONObject("input") }.last { it.getString("kind") == "create" }
        assertEquals("""["bug"]""", input.getJSONArray("labels").toString())
        assertEquals("""["mina"]""", input.getJSONArray("assignees").toString())
    }

    // DV-08, RP-09, RP-10, D4-NEW-19: Git ----------------------------------------------------------------------------------

    private fun answerGit(remote: Boolean = true, ref: String = "feat/one", ahead: Int = 1, extra: JSONObject = JSONObject()) {
        answers["git_status"] = {
            val status = JSONObject().put("isRepo", true).put("hasPrimaryRemote", remote).put("isDefaultRef", false).put("refName", ref)
                .put("hasUpstream", remote).put("aheadCount", ahead).put("behindCount", 0).put("hasWorkingTreeChanges", false)
                .put("workingTree", JSONObject().put("rootPath", CWD).put("files", JSONArray()).put("insertions", 0).put("deletions", 0))
                .put("pr", JSONObject.NULL)
            extra.keys().forEach { status.put(it, extra.get(it)) }
            JSONObject().put("gitStatus", status).toString()
        }
        answers["list_refs"] = { params ->
            val query = params.optString("query")
            val names = if (params.optString("refKind") == "remote") REMOTE_BRANCHES else listOf("main", "feat/one", "feat/old")
            val refs = names.filter { query in it }.filter { query.isNotEmpty() || it != "origin/hidden-page" }.map { name ->
                JSONObject().put("name", name).put("current", name == ref).put("isDefault", name == "main")
                    .put("isRemote", name.startsWith("origin/")).put("remoteName", if (name.startsWith("origin/")) "origin" else JSONObject.NULL)
            }
            JSONObject().put(
                "listRefs",
                JSONObject().put("isRepo", true).put("hasPrimaryRemote", true).put("nextCursor", JSONObject.NULL).put("totalCount", refs.size)
                    .put("refs", JSONArray(refs)),
            ).toString()
        }
    }

    @Test
    fun dv08_branchesOnlyOnTheRemoteAreListedAndCheckedOut() {
        answerGit()
        answers["git_checkout_branch"] = { """{"gitCheckoutBranch":{"branch":"release","commitSha":"abc"}}""" }
        mount(GoatRoute.GitBranches(ref)) {
            assertNotNull("${texts()}", find("origin/release"))
            assertNull("main is listed once, as the local branch", find("origin/main"))
            click("origin/release")
        }
        assertEquals("origin/release", sent("git_checkout_branch").single().getString("branch"))
        assertEquals(120_000L, bridge.sentRpcs.last { it.method == "git_checkout_branch" }.timeoutMs)
    }

    @Test
    fun dv08_aSearchAsksTheComputerForBranchesThatAreNotLoaded() {
        answerGit()
        mount(GoatRoute.GitBranches(ref)) {
            assertNull(find("origin/hidden-page"))
            assertNotNull(find("feat/old"))
            type("Search branches", "hidden")
            settle()
            assertNotNull("${texts()}", find("origin/hidden-page"))
            assertNull(find("feat/old"))
        }
        assertEquals("hidden", sent("list_refs").last().getString("query"))
    }

    @Test
    fun rp09_aFolderWithoutARemoteIsPublishedToGitHub() {
        answerGit(remote = false)
        answers["forge_providers"] = {
            """{"forgeProviders":[{"kind":"gitlab"},{"kind":"github","publishAuth":{"status":"authenticated","account":"jun"}}]}"""
        }
        answers["publish_repository"] = {
            """{"publishRepository":{"repository":{"provider":"github","nameWithOwner":"jun/goat","url":"https://github.com/jun/goat","sshUrl":"git@github.com:jun/goat.git"},
                "remoteName":"origin","remoteUrl":"x","branch":"main","status":"pushed"}}"""
        }
        mount(GoatRoute.GitOverview(ref)) {
            click("Publish to GitHub")
            assertNotNull("${texts()}", find("GitHub account jun"))
            click("Publish")
            assertNotNull("${texts()}", find("Repository published"))
        }
        val request = sent("publish_repository").single()
        assertEquals("jun/goat", request.getString("repository"))
        assertEquals("jun", request.getString("expectedAccount"))
        assertEquals("private", request.getString("visibility"))
        assertEquals("origin", request.getString("remoteName"))
        assertEquals("ssh", request.getString("protocol"))
        assertEquals(120_000L, bridge.sentRpcs.last { it.method == "publish_repository" }.timeoutMs)
    }

    @Test
    fun rp09_aPublishThatStoppedIsResumedAsItWas() {
        val pending = JSONObject("""{"provider":"github","repository":"org/kept","expectedAccount":"org-bot","visibility":"public","remoteName":"up","protocol":"https"}""")
        answerGit(remote = false, extra = JSONObject().put("publishPending", pending))
        answers["forge_providers"] = { """{"forgeProviders":[{"kind":"github","publishAuth":{"status":"authenticated","account":"jun"}}]}""" }
        mount(GoatRoute.GitOverview(ref)) {
            click("Publish to GitHub")
            click("Resume publishing")
        }
        val request = sent("publish_repository").single()
        pending.keys().forEach { assertEquals(it, pending.get(it), request.get(it)) }
    }

    @Test
    fun rp09_aRepositoryWithARemoteIsNotOfferedForPublishing() {
        answerGit()
        mount(GoatRoute.GitOverview(ref)) { assertNull(find("Publish to GitHub")) }
    }

    @Test
    fun rp10_aNewPullRequestTakesItsTextBaseAndDraftState() {
        answerGit()
        answers["git_run_action"] = { """{"gitRunAction":{"action":"create_pr"}}""" }
        mount(GoatRoute.GitOverview(ref)) { click("Create PR") }
        assertEquals(GoatRoute.GitConfirm(ref, "create_pr"), navigator.topRoute)
        mount(GoatRoute.GitConfirm(ref, "create_pr")) {
            type("Title", "Fix it")
            type("Description", "Because")
            type("Base branch", "release")
            click("Create as draft")
            click("Push and create")
        }
        val request = sent("git_run_action").single()
        assertEquals("Fix it", request.getString("prTitle"))
        assertEquals("Because", request.getString("prBody"))
        assertEquals("release", request.getString("prBaseBranch"))
        assertEquals(true, request.getBoolean("prDraft"))
    }

    @Test
    fun rp10_textWrittenForOneBranchIsNotOfferedOnAnother() {
        answerGit()
        mount(GoatRoute.GitConfirm(ref, "create_pr")) { type("Title", "For one") }
        mount(GoatRoute.GitConfirm(ref, "create_pr")) { assertNotNull("the sheet keeps it", find("For one")) }
        answerGit(ref = "feat/old")
        mount(GoatRoute.GitConfirm(ref, "create_pr")) {
            assertNotNull("${texts()}", find("Push and create"))
            assertNull(find("For one"))
        }
    }

    @Test
    fun d4new19_gitWorkGetsTwoMinutes() {
        answerGit()
        mount(GoatRoute.GitConfirm(ref, "create_pr")) { click("Push and create") }
        assertEquals(120_000L, bridge.sentRpcs.last { it.method == "git_run_action" }.timeoutMs)
        val read = bridge.sentRpcs.last { it.method == "git_status" }.timeoutMs
        assertTrue("a read still answers quickly or fails: $read", read == null || read < 120_000L)
    }

    // A-05, A-21, A-22: links in a pull request ------------------------------------------------------------------------------

    private fun prRoute(number: Int = 700, repository: String = "goat-si/goat") = GoatRoute.PullRequest(ENV, "proj-goat", repository, number)

    @Test
    fun a05_aPullRequestLinkInTheDescriptionOpensInTheApp() {
        answerPullRequest(body = "Follows [the first part](https://github.com/goat-si/goat/pull/650), see [docs](https://example.com/a)")
        onPullRequest {
            follow("the first part")
            assertEquals(prRoute(650), navigator.topRoute)
            assertNull(startedUrl())
        }
        onPullRequest {
            follow("docs")
            assertEquals("https://example.com/a", startedUrl())
        }
    }

    @Test
    fun a05_aPairingLinkInAPullRequestOpensNothing() {
        answerPullRequest(body = "Please [connect](https://goat.si/pair), see [docs](https://example.com/a)")
        onPullRequest {
            follow("connect")
            assertNull(startedUrl())
            assertEquals(prRoute(), navigator.topRoute)
        }
    }

    @Test
    fun a21_linksToAPlaceInThePullRequestGoThere() {
        val link = "https://github.com/goat-si/goat/pull/700"
        fun open(url: String, verify: Screen.() -> Unit) {
            answerPullRequest(body = "[go]($url)")
            onPullRequest {
                follow("go")
                verify()
            }
        }
        open("$link/files") { assertEquals(GoatRouteName.PullRequestFiles, navigator.topRoute?.name) }
        open("$link/commits") { assertNotNull("${texts()}", find("Activity type, Commits")) }
        open("$link#discussion_r55") { assertEquals(GoatRouteName.PullRequestDiscussion, navigator.topRoute?.name) }
        open("$link#issuecomment-7") {
            assertNotNull("${texts()}", find("Activity type, All activity"))
            assertNotNull("the comment is on screen: ${texts()}", find("Thanks"))
        }
        assertNull("no browser", startedUrl())
    }

    @Test
    fun a21_aPullRequestOnAnotherHostIsAskedForThere() {
        projects("github.com/goat-si/goat")
        answerPullRequest()
        mount(prRoute(5, "team/app").copy(host = "git.other.example")) {}
        assertEquals("the host the link named", "git.other.example", sent("pull_request_get").last().getJSONObject("pullRequest").getString("host"))
        projects("git.example.com/team/app")
        answerPullRequest()
        mount(prRoute(5, "team/app")) {}
        assertEquals("git.example.com", sent("pull_request_get").last().getJSONObject("pullRequest").getString("host"))
    }

    @Test
    fun a21_aLinkFromAMessageGoesToItsPlaceOnceAndBackStaysOnThePullRequest() {
        answerPullRequest()
        val route = prRoute().copy(host = "github.com", navigationUrl = "https://github.com/goat-si/goat/pull/700/files")
        mount(route) {
            navigator.openPullRequestRoute(route)
            settle()
            assertEquals(listOf(GoatRouteName.PullRequest, GoatRouteName.PullRequestFiles), navigator.stack.map { it.route.name })
            navigator.goBack()
            settle()
            assertEquals("Files does not open again", listOf<GoatRoute>(route), navigator.stack.map { it.route })
        }
    }

    @Test
    fun a22_aVideoInTheDescriptionPlaysInTheApp() {
        answerPullRequest(body = "<video src=\"https://github.com/user-attachments/assets/demo.mp4\"></video>")
        onPullRequest {
            click("Open attachment Video")
            assertNotNull("the player is open: ${texts()}", find("Close fullscreen video Video"))
            assertNull("no browser", startedUrl())
        }
    }

    // D4-NEW-21: the pull request in the phone's language ----------------------------------------------------------------------

    @Test
    @Config(sdk = [34], qualifiers = "ko-w480dp-h2400dp")
    fun d4new21_thePullRequestIsInTheLanguageOfThePhone() {
        answerPullRequest(body = "본문")
        onPullRequest {
            val shown = texts()
            assertTrue("$shown", "설명" in shown)
            assertTrue("the state is a state, not the verb: $shown", "열림" in shown)
            val english = shown.filter { text -> ENGLISH_COPY.any { it == text } }
            assertEquals("$shown", emptyList<String>(), english)
            click("활동")
            assertNotNull("${texts()}", find("jun님이 댓글을 남겼어요"))
            assertTrue("${texts()}", texts().none { "commented" in it || "started a discussion" in it })
        }
    }

    // Fixtures -----------------------------------------------------------------------------------------------------------------

    private fun answerPullRequest(headMethods: List<String> = emptyList(), queue: String? = null, body: String = "") {
        val caps = """"capabilities":{"diff":true,"comment":true,"actions":["merge","enable-auto-merge","close"],"mergeMethods":["squash"],
            "expectedHeadMergeMethods":${JSONArray(headMethods)},"search":true},
            "viewerPermissions":{"actions":["merge","enable-auto-merge","close"],"mergeMethods":["squash"],"comment":true,"resolve":true,"verdicts":[],"requestReviewers":true}"""
        answers["pull_request_get"] = {
            """{"pullRequestDetail":{"summary":{"host":"github.com","repository":"goat-si/goat","number":700,"title":"배선",
                "url":"https://github.com/goat-si/goat/pull/700","state":"open","mergeability":"mergeable","baseBranch":"goat2","headBranch":"feat"},
                "headSha":"$HEAD","body":${JSONObject.quote(body)},${queue?.let { """"mergeQueue":$it,""" }.orEmpty()}
                "checks":[{"name":"unit","status":"success"}],$caps}}"""
        }
        answers["pull_request_capabilities"] = { """{"pullRequestCapabilities":{$caps}}""" }
        answers["pull_request_timeline"] = {
            """{"pullRequestTimeline":{"comments":[{"id":"IC_1","kind":"issue-comment","author":{"login":"jun"},"body":"Thanks",
                "createdAt":"2026-12-01T00:00:00Z","url":"https://github.com/goat-si/goat/pull/700#issuecomment-7"}],
                "reviewThreads":[{"id":"PRRT_1","path":"a.kt","line":3,"side":"right","isResolved":true,"isOutdated":false,
                "comments":[{"id":"PRRC_1","author":{"login":"mina"},"body":"Why?","createdAt":"2026-12-01T00:00:00Z",
                "url":"https://github.com/goat-si/goat/pull/700#discussion_r55"}]}]}}"""
        }
    }

    private fun onPullRequest(verify: Screen.() -> Unit) = mount(prRoute(), verify)

    private fun projects(repository: String) = frame(
        """{"type":"projects","projects":[{"id":"proj-goat","title":"goat","workspaceRoot":"$CWD","repositoryIdentity":{"canonicalKey":"$repository"}}]}""",
    )

    private fun frame(json: String) = bridge.emitInboundFrame(ENV, SOCKET, json)

    private fun sent(method: String): List<JSONObject> = bridge.sentRpcs.filter { it.method == method }.map { JSONObject(it.paramsJson) }

    private fun startedUrl(): String? = shadowOf(RuntimeEnvironment.getApplication()).nextStartedActivity?.dataString

    private fun thread() = ThreadSummary(
        id = "$ENV::$THREAD", title = "Lane", projectName = "goat", environmentName = "Mac Studio",
        updatedRelativeLabel = "now", environmentId = ENV, threadCwd = CWD, workspaceRoot = CWD,
    )

    private fun mount(route: GoatRoute, verify: Screen.() -> Unit) {
        val registry = GoatDestinationRegistry().apply {
            registerPullRequestDestinations(client, ThreadDraftStore())
            registerDevToolsDestinations(client)
            registerGitNotesMediaDestinations(client)
            GoatRouteName.entries.filterNot(::isRegistered).forEach { register(it) {} }
        }
        navigator = GoatNavigator(GoatNavigationState(), registry).apply { push(route) }
        val host = McpAppTestComposeHost()
        try {
            host.setContent {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) { GoatNativeTheme { registry.Content(route) } }
            }
            Screen(host).apply { settle() }.verify()
        } finally {
            host.dispose()
        }
    }

    /** Finds and clicks nodes in every window, sheets, menus and dialogs included (as Beta24PRsIssuesAttachTest does). */
    private inner class Screen(private val host: McpAppTestComposeHost) {
        @OptIn(ExperimentalComposeUiApi::class)
        fun settle() = repeat(5) {
            host.pumpFrames(12)
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(60))
            windows().flatMap(::roots).forEach { (it as? ViewRootForTest)?.measureAndLayoutForTest() }
        }

        private fun roots(view: View): List<RootForTest> = when (view) {
            is RootForTest -> listOf(view)
            is ViewGroup -> (0 until view.childCount).flatMap { roots(view.getChildAt(it)) }
            else -> emptyList()
        }

        @Suppress("UNCHECKED_CAST")
        private fun windows(): List<View> {
            val global = Class.forName("android.view.WindowManagerGlobal")
            val instance = global.getMethod("getInstance").invoke(null)
            return (global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<View>).toList()
        }

        /** The front-most window comes first. */
        private fun nodes(): List<SemanticsNode> {
            fun all(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::all)
            return windows().asReversed().flatMap(::roots).flatMap { all(it.semanticsOwner.unmergedRootSemanticsNode) }
        }

        private fun labels(node: SemanticsNode): List<String> =
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
                listOfNotNull(node.config.getOrNull(SemanticsProperties.EditableText)?.text) +
                node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

        fun find(label: String): SemanticsNode? = nodes().firstOrNull { label in labels(it) }

        fun click(label: String) = press(label, find(label))

        private fun press(label: String, found: SemanticsNode?) {
            val node = generateSequence(found) { it.parent }.firstOrNull { it.config.getOrNull(SemanticsActions.OnClick) != null }
                ?: throw AssertionError("'$label' cannot be clicked. Visible: ${texts()}")
            if (SemanticsProperties.Disabled !in node.config) node.config[SemanticsActions.OnClick].action!!.invoke()
            settle()
        }

        /** The merge button, then the same words in the question it asks. */
        fun confirmMerge(label: String, whileAsked: () -> Unit = {}) {
            click(label)
            whileAsked()
            val front = roots(windows().last()).toSet()
            press(label, nodes().last { label in labels(it) && it.root in front })
        }

        fun type(label: String, text: String) {
            // A heading above the field can say the same as the field.
            val field = nodes().filter { label in labels(it) }.firstNotNullOfOrNull { named ->
                generateSequence(named) { it.parent }.firstOrNull { it.config.getOrNull(SemanticsActions.SetText) != null }
            }
                ?: throw AssertionError("No field '$label'. Visible: ${texts()}")
            field.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(text))
            settle()
        }

        /** Taps the words [label] that are a link inside a text. */
        fun follow(label: String) {
            for (text in nodes().flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }) {
                val link = text.getLinkAnnotations(0, text.length).firstOrNull { text.text.substring(it.start, it.end) == label } ?: continue
                link.item.linkInteractionListener?.onClick(link.item)
                    ?: throw AssertionError("'$label' does nothing: ${(link.item as? LinkAnnotation.Url)?.url}")
                settle()
                return
            }
            throw AssertionError("No link '$label'. Visible: ${texts()}")
        }

        fun texts(): List<String> = nodes().flatMap(::labels).distinct()
    }

    private companion object {
        const val ENV = "env-hub"
        const val SOCKET = "sock-1"
        const val THREAD = "thr-1"
        const val CWD = "/work/goat"
        const val HEAD = "a1b2c3"
        val REMOTE_BRANCHES = listOf("origin/main", "origin/release", "origin/hidden-page")
        val MEDIA_IMAGE = MediaGenerateImageArgs(prompt = "a goat", model = "m")
        val MEDIA_EDIT = MediaEditImageArgs(prompt = "a goat", model = "m", referenceImages = listOf("/a.png"))
        val MEDIA_VIDEO = MediaGenerateVideoArgs(prompt = "a goat", model = "m")
        val ENGLISH_COPY = setOf(
            "Description", "Overview", "Activity", "Open", "Checks", "All checks passed", "Branch", "No conflicts", "Reviews", "Request a review",
            "Squash and merge", "More actions", "No description provided.", "Merge options", "Labels", "Add labels", "Request review", "Current",
            "Changed files", "No text changes available.", "Show test files", "Hide test files",
        )
    }
}
