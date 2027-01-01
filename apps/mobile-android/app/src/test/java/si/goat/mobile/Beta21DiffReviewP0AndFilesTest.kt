package si.goat.mobile

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import android.os.Looper
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.core.content.FileProvider
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.time.Duration
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffLineItem
import si.goat.mobile.features.devtools.DiffLineKind
import si.goat.mobile.features.devtools.diff.ActiveReviewCommentSelection
import si.goat.mobile.features.devtools.diff.DiffLineCommentTarget
import si.goat.mobile.features.devtools.diff.DiffReviewCommentDispatcher
import si.goat.mobile.features.devtools.diff.ReviewCommentImageAttachment
import si.goat.mobile.features.devtools.diff.ReviewCommentSelectionStore
import si.goat.mobile.features.devtools.files.WorkspaceMarkdownPaths
import si.goat.mobile.features.devtools.files.contentSnippet
import si.goat.mobile.features.git.GitLiveSubscriptionStore
import si.goat.mobile.features.git.WorkspaceSearchMatch
import si.goat.mobile.features.git.WorkspaceSearchMatchRange
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.mcpapp.McpAppTestComposeHost
import si.goat.mobile.features.prs.files.PullRequestFileFilterPreferences
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.detail.ThreadDraftEntry
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.registerWorkspaceDestinations
import si.goat.mobile.testsupport.findComposeRoots
import si.goat.mobile.testsupport.rootViews

/**
 * Lane B21-A2 (audit B22: P0-03, P2-87, P1-22, P2-88, P2-45). Every test opens the route the app registers and reads
 * the frames that leave the phone, so a review comment that is sent anywhere, or a screen that is not wired, fails here.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w480dp-h2400dp")
class Beta21DiffReviewP0AndFilesTest {
    private val bridge = FakeNativeClientBridge()
    private val clientScope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
    private val answers = HashMap<String, (JSONObject) -> String>()
    private val refusals = HashMap<String, (JSONObject) -> Pair<String, String>?>()
    private val drafts = ThreadDraftStore(persistence = null)
    private val ref = GoatThreadRef(ENV, THREAD)
    private lateinit var client: GoatCoreClient
    private val draft: ThreadDraftEntry get() = drafts.get("$ENV::$THREAD")

    @Before
    fun setUp() {
        forgetFileProviderRoots()
        GitLiveSubscriptionStore.resetForTesting()
        ReviewCommentSelectionStore.clear()
        PullRequestFileFilterPreferences.Shared.showAllFiles()
        bridge.rpcResponder = { rpc -> respond(rpc) }
        val live = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, ioDispatcher = Dispatchers.Unconfined)
        bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = SOCKET, attachmentEpoch = 1L, connected = true,
            ),
        )
        frame("""{"type":"phone_hello","environmentId":"$ENV","label":"Mac Studio"}""")
        frame("""{"type":"projects","projects":[{"id":"proj-goat","title":"goat","workspaceRoot":"$CWD"}]}""")
        live.runtime.workspaceFlow.update {
            it.copy(
                threads = listOf(
                    ThreadSummary(
                        id = "$ENV::$THREAD", title = "Lane", projectName = "goat", environmentName = "Mac Studio",
                        updatedRelativeLabel = "now", environmentId = ENV, threadCwd = CWD, workspaceRoot = CWD,
                    ),
                ),
            )
        }
        val cutover = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV, cutoverState = cutover, underlyingProvider = { live },
            scope = clientScope, ioDispatcher = Dispatchers.Unconfined,
        )
        client = HotShellOverlayGoatCoreClient(
            gated = gated, cutoverState = cutover, hotShellWorkspace = MutableStateFlow(null),
            scope = clientScope, dispatcher = Dispatchers.Unconfined,
        )
    }

    @After
    fun tearDown() {
        clientScope.cancel()
        forgetFileProviderRoots()
        GitLiveSubscriptionStore.resetForTesting()
        ReviewCommentSelectionStore.clear()
        PullRequestFileFilterPreferences.Shared.showAllFiles()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(400))
    }

    /** FileProvider keeps each authority's folders in a static map, but every Robolectric test has its own cache folder. */
    private fun forgetFileProviderRoots() {
        val roots = FileProvider::class.java.getDeclaredField("sCache").apply { isAccessible = true }.get(null) as MutableMap<*, *>
        synchronized(roots) { roots.clear() }
    }

    // P0-03 ----------------------------------------------------------------------------------------------------------

    @Test
    @Config(sdk = [34], qualifiers = "ko-rKR-w480dp-h2400dp")
    fun theReviewSpeaksKoreanAndTheDraftKeepsTheWordsTheAgentReads() {
        answerDiff()
        answerLinkedPullRequest()
        open(GoatRoute.ThreadReview(ref)) {
            listOf("작업 트리", "변경된 파일(0/1 검토함)").forEach { assertNotNull("$it: ${texts()}", find(it)) }
            click("src/App.kt 검토함으로 표시")
            assertNotNull("${texts()}", find("App.kt을(를) 검토함으로 표시했습니다."))
            click("+val two = 2")
            assertNotNull("${texts()}", find("2번째 줄"))
            type("코멘트를 입력하세요…", "Name this better")
            click("코멘트")
            assertNotNull("${texts()}", find("초안에 있음"))
            assertNotNull("${texts()}", find("나"))
        }
        assertDraftHasComment()
        assertTrue(draft.draftText, "sectionTitle=\"Working Tree\"" in draft.draftText)
    }

    @Test
    fun p0_aLineCommentJoinsTheThreadDraftAndNothingLeavesThePhone() {
        answerDiff()
        answerLinkedPullRequest()
        drafts.put("$ENV::$THREAD", ThreadDraftEntry(draftText = "Earlier text"))
        open(GoatRoute.ThreadReview(ref)) {
            click("+val two = 2")
            type("Leave a comment…", "Name this better")
            assertNothingSent { click("Comment") }
            assertNull("the sheet closes", find("Leave a comment…"))
            assertNotNull("the diff shows it as unsent: ${texts()}", find("In draft"))
        }
        assertDraftHasComment()
        assertTrue("typed text stays first: ${draft.draftText}", draft.draftText.startsWith("Earlier text"))
    }

    @Test
    fun p0_theFullScreenInspectorAlsoOnlyFillsTheThreadDraft() {
        answerDiff()
        answerLinkedPullRequest()
        open(GoatRoute.ThreadInspectorFullscreen(ref)) {
            click("+val two = 2")
            type("Leave a comment…", "Name this better")
            assertNothingSent { click("Comment") }
        }
        assertDraftHasComment()
    }

    @Test
    fun p0_theCommentRouteAddsTextAndPastedImageToTheThreadDraftOnly() {
        answerLinkedPullRequest()
        val line = DiffLineItem("h0-l1", DiffLineKind.ADDITION, null, 2, "val two = 2")
        ReviewCommentSelectionStore.set(
            ActiveReviewCommentSelection(DiffLineCommentTarget("src/App.kt", line), "src/App.kt", "Working tree", "uncommitted"),
        )
        open(GoatRoute.ThreadReviewComment(ref)) {
            val uri = image(activity, "content://pics/clip")
            activity.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newRawUri("image", uri))
            click("Paste image")
            waitFor("the pasted image") { texts().any { it.endsWith(".png") } }
            type("Leave a comment…", "Name this better")
            assertNothingSent { click("Comment") }
        }
        assertDraftHasComment()
        assertEquals(listOf("image/png"), draft.attachments.map { it.mimeType })
        assertNotNull("the composer can read the image", draft.attachments.single().uriString)
    }

    @Test
    fun p0_imagesBeyondTheMessageLimitAreLeftOutAndSaidSo() {
        val image = ReviewCommentImageAttachment(filename = "a.png", mimeType = "image/png", bytes = PNG, uriString = "file:///a.png")
        val full = List(99) { ComposerAttachment(id = "f$it", name = "f$it", kind = AttachmentKind.FILE, sizeLabel = "1 B") }
        drafts.put("k", ThreadDraftEntry(attachments = full))
        val added = DiffReviewCommentDispatcher.appendToDraft(drafts, "k", "<review_comment/>", listOf(image, image.copy(id = "second")))
        assertEquals("1 comment attachment was not added. Messages can contain at most 100 attachments.", added.notice)
        assertEquals(100, drafts.get("k").attachments.size)
    }

    // P2-87 ----------------------------------------------------------------------------------------------------------

    @Test
    fun p2_87_aLongPressStartsARangeAndTheCommentCarriesEveryLine() {
        answerDiff()
        open(GoatRoute.ThreadReview(ref)) {
            longClick("+val two = 2")
            assertNotNull("${texts()}", find("Select range end"))
            click("+val three = 3")
            click("Comment on +2 to +3")
            assertNotNull("${texts()}", find("2 lines selected"))
            type("Leave a comment…", "Merge these")
            assertNothingSent { click("Comment") }
        }
        val text = draft.draftText
        assertTrue(text, "rangeLabel=\"+2 to +3\"" in text)
        assertTrue(text, "@@ -0,0 +2,2 @@\n+val two = 2\n+val three = 3" in text)
    }

    @Test
    fun p2_87_hideTestFilesRemovesThemFromTheReview() {
        answerDiff("src/App.kt", "src/test/AppTest.kt")
        open(GoatRoute.ThreadReview(ref)) {
            assertNotNull(find("AppTest.kt"))
            click("Select diff")
            click("Hide test files")
            assertNull("${texts()}", find("AppTest.kt"))
            assertNotNull(find("App.kt"))
        }
    }

    @Test
    fun p2_87_hidingTestsLeavesAnOpenTestFileAndCanBeUndone() {
        answerDiff("src/test/AppTest.kt", "src/App.kt")
        open(GoatRoute.ThreadReview(ref)) {
            assertTrue("the test file is open first", sent("vcs_diff_file_contents").last().getString("newPath").endsWith("AppTest.kt"))
            click("Select diff")
            click("Hide test files")
            assertEquals("src/App.kt", sent("vcs_diff_file_contents").last().getString("newPath"))
            assertNotNull("${texts()}", find("Changed files (0/1 reviewed) · 1 test hidden"))
            click("Select diff")
            click("Hide test files")
            assertNotNull(find("AppTest.kt"))
        }
    }

    @Test
    fun p2_87_aRangePickedUpwardsStillReadsDownwards() {
        answerDiff()
        open(GoatRoute.ThreadReview(ref)) {
            longClick("+val three = 3")
            click(" val one = 1")
            click("Comment on 1 to 3")
            assertNotNull("${texts()}", find("LINES 1-3"))
            click("Close")
            assertNull("closing drops the range", find("Comment on 1 to 3"))
        }
        assertEquals("", draft.draftText)
    }

    @Test
    fun p2_87_addImageOpensThePhotoPickerAndAttachesThePick() {
        answerDiff()
        open(GoatRoute.ThreadReview(ref)) {
            click("+val two = 2")
            click("Add image")
            val request = shadowOf(activity).nextStartedActivityForResult
            assertTrue("a photo picker opens, got ${request?.intent}", request?.intent?.type?.startsWith("image/") == true)
            shadowOf(activity).receiveResult(request.intent, Activity.RESULT_OK, Intent().setData(image(activity, "content://pics/1")))
            waitFor("the picked image") { texts().any { it.endsWith(".png") } }
            type("Leave a comment…", "See this")
            assertNothingSent { click("Comment") }
        }
        assertEquals(1, draft.attachments.size)
    }

    @Test
    fun p2_87_aCommentWaitsForAnImageThatIsStillBeingRead() {
        answerDiff()
        val mayRead = CountDownLatch(1)
        open(GoatRoute.ThreadReview(ref)) {
            click("+val two = 2")
            click("Add image")
            val request = shadowOf(activity).nextStartedActivityForResult
            val uri = image(activity, "content://pics/slow")
            shadowOf(activity.contentResolver).registerInputStreamSupplier(uri) {
                mayRead.await(10, TimeUnit.SECONDS)
                ByteArrayInputStream(PNG)
            }
            shadowOf(activity).receiveResult(request.intent, Activity.RESULT_OK, Intent().setData(uri))
            type("Leave a comment…", "See this")
            click("Comment")
            assertEquals("nothing is added without the image", "", draft.draftText)
            assertNotNull("${texts()}", find("Adding image…"))
            mayRead.countDown()
            waitFor("the picked image") { texts().any { it.endsWith(".png") } }
            assertNull("${texts()}", find("Adding image…"))
            click("Comment")
        }
        assertTrue(draft.draftText, "See this" in draft.draftText)
        assertEquals(1, draft.attachments.size)
    }

    // P1-22 ----------------------------------------------------------------------------------------------------------

    @Test
    fun p1_22_markdownReadsImagesAndOpensLinksRelativeToItsOwnFolder() {
        answerFile("docs/guide.md", "# Guide\n\n![shot](img/shot.png)\n\nSee [App](../src/App.kt#L3).\n")
        answerFile("src/App.kt", "one\ntwo\nthree\n")
        val nav = open(threadFile("docs", "guide.md")) {
            assertEquals("docs/img/shot.png", sent("workspace_asset_url").firstOrNull()?.getString("relativePath"))
            openLink("App")
        }
        assertEquals(threadFile("src", "App.kt").copy(line = 3), nav.topRoute)
        assertEquals("Back returns to the document", 2, nav.stack.size)
    }

    @Test
    fun p1_22_aProjectWithoutAThreadOpensItsMarkdownLinksToo() {
        answerFile("docs/guide.md", "See [App](../src/App.kt).\n")
        answerFile("src/App.kt", "one\n")
        val scope = GoatFilesScope(environmentId = ENV, projectId = "proj-goat", cwd = CWD)
        val nav = open(GoatRoute.ThreadFile(scope, listOf("docs", "guide.md"))) { openLink("App") }
        assertEquals(GoatRoute.ThreadFile(scope, listOf("src", "App.kt")), nav.topRoute)
    }

    @Test
    fun p1_22_onlyRelativeTargetsOutsideCodeAreRebased() {
        fun rebased(markdown: String) = WorkspaceMarkdownPaths.rebase(markdown, "docs/en/guide.md")
        assertEquals("![a](docs/img/a.png \"T\") [b](./docs/en/b.md#L2)", rebased("![a](../img/a.png \"T\") [b](b.md#L2)"))
        assertEquals("[![a](docs/en/a.png)](./docs/en/b.md)", rebased("[![a](a.png)](./b.md)"))
        assertEquals("[b](<./docs/en/my file.md>)", rebased("[b](<my file.md>)"))
        assertEquals("[b](./docs/en/b(1).md)", rebased("[b](b(1).md)"))
        listOf(
            "[web](https://goat.si/a.md)", "[mail](mailto:a@b.c)", "[top](#intro)", "[abs](/etc/hosts.conf)", "[home](~/a.md)",
            "![data](data:image/png;base64,AA==)", "[out](../../../secret.md)", "`[code](b.md)`", "```\n[fence](b.md)\n```", "\\[no](b.md)",
        ).forEach { assertEquals(it, rebased(it)) }
        assertEquals("img/my shot.png", WorkspaceMarkdownPaths.workspacePath("img/my%20shot.png?raw=1"))
        assertNull(WorkspaceMarkdownPaths.workspacePath("https://goat.si/a.png"))
    }

    @Test
    fun p1_22_aLinkThatWrapsOverLinesIsRebasedWithinItsOwnBlock() {
        fun rebased(markdown: String) = WorkspaceMarkdownPaths.rebase(markdown, "docs/en/guide.md")
        assertEquals("See [the long\nlabel](./docs/en/b.md) here", rebased("See [the long\nlabel](b.md) here"))
        assertEquals("- [the long\n  label](./docs/en/b.md)", rebased("- [the long\n  label](b.md)"))
        assertEquals("> [the long\n> label](./docs/en/b.md)", rebased("> [the long\n> label](b.md)"))
        assertEquals("[b](\n./docs/en/b.md)", rebased("[b](\nb.md)"))
        assertEquals("a `code\nspan [x](b.md)` b", rebased("a `code\nspan [x](b.md)` b"))
        // A stray backtick does not reach into the next block.
        listOf("\n\n", "\n- ", "\n> ", "\n# ").forEach { gap ->
            assertEquals("a `tick${gap}[b](./docs/en/b.md) `", rebased("a `tick${gap}[b](b.md) `"))
        }
        assertEquals("# a `\n[b](./docs/en/b.md) `", rebased("# a `\n[b](b.md) `"))
        val table = "| a ` | b |\n|---|---|\n"
        assertEquals("$table| [b](./docs/en/b.md) | ` |", rebased("$table| [b](b.md) | ` |"))
        val windows = "```kt\r\n[fence](b.md)\r\n```\r\n"
        assertEquals("${windows}[b](./docs/en/b.md)\r\n", rebased("${windows}[b](b.md)\r\n"))
    }

    @Test
    fun p1_22_anImagePreviewCanBeSavedAndShared() {
        answer("workspace_asset_url") { """{"assetUrl":{"relativeUrl":"/api/assets/tok/shot.png"}}""" }
        val host = client
        client = object : GoatCoreClient by host, LiveViewHostRpc by (host as LiveViewHostRpc) {
            override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String) = CoreValueResult.Success(PNG to "image/png")
        }
        open(threadFile("img", "shot.png")) {
            click("Save")
            val request = shadowOf(activity).nextStartedActivityForResult
            assertEquals(Intent.ACTION_CREATE_DOCUMENT, request?.intent?.action)
            assertEquals("shot.png", request.intent.getStringExtra(Intent.EXTRA_TITLE))
            val saved = ByteArrayOutputStream()
            val uri = Uri.parse("content://docs/shot.png")
            shadowOf(activity.contentResolver).registerOutputStream(uri, saved)
            shadowOf(activity).receiveResult(request.intent, Activity.RESULT_OK, Intent().setData(uri))
            waitFor("the saved file") { saved.size() == PNG.size }

            click("Share")
            // The Save picker is in this list too, so wait for the chooser itself.
            waitFor("the share sheet") { shadowOf(activity).peekNextStartedActivity()?.action == Intent.ACTION_CHOOSER }
        }
    }

    // P2-88 ----------------------------------------------------------------------------------------------------------

    @Test
    fun p2_88_aFolderLinkOpensTheFolderBrowser() {
        refusals["workspace_read_file"] = { "failed_precondition" to "The path is not a file." }
        answer("workspace_list_entries") { params ->
            if (params.getString("directoryPath") == "docs") entries("docs/guide.md" to "file") else entries("docs" to "directory")
        }
        open(threadFile("docs")) {
            assertNull("${texts()}", find("Preview failed"))
            assertNotNull("${texts()}", find("guide.md"))
            assertNotNull("the breadcrumb names the folder", find("Workspace"))
        }
    }

    @Test
    fun p2_88_aFileTheHostRefusesKeepsItsOwnError() {
        refusals["workspace_read_file"] = { "failed_precondition" to "The file is binary." }
        refusals["workspace_list_entries"] = { if (it.getString("directoryPath").isEmpty()) null else "failed_precondition" to "Not a folder." }
        answer("workspace_list_entries") { entries("notes" to "file") }
        open(threadFile("notes")) {
            assertNotNull("${texts()}", find("The file is binary."))
            assertNull("the listing's error is not shown", find("Not a folder."))
        }
    }

    // P2-45 ----------------------------------------------------------------------------------------------------------

    @Test
    fun p2_45_contentSearchListsMatchesAndOpensTheFileAtTheLine() {
        answer("workspace_search_contents") {
            """{"workspaceSearchContents":{"matches":[{"path":"src/App.kt","lineNumber":305,"lineContent":"val needle = 1",
                "matchRanges":[{"start":4,"end":10}]}],"truncated":false}}"""
        }
        answerFile("src/App.kt", (1..400).joinToString("\n") { if (it == 305) "val needle = 1" else "line $it" })
        open(GoatRoute.ThreadFiles(GoatFilesScope(environmentId = ENV, threadId = THREAD))) {
            type("Search files", "needle")
            click("Contents")
            val input = sent("workspace_search_contents").last().getJSONObject("input")
            assertEquals("needle", input.getString("query"))
            assertEquals(CWD, input.getString("cwd"))
            click("val needle = 1")
            assertNotNull("${texts()}", find("305"))
            assertNull("the page with the match is shown", find("line 1"))
        }
    }

    @Test
    @Config(sdk = [34], qualifiers = "ko-rKR-w480dp-h2400dp")
    fun theFileSearchSpeaksKorean() {
        answer("workspace_search_contents") { """{"workspaceSearchContents":{"matches":[],"truncated":false}}""" }
        open(GoatRoute.ThreadFiles(GoatFilesScope(environmentId = ENV, threadId = THREAD))) {
            type("파일 검색", "user’s note")
            click("내용")
            assertNotNull("${texts()}", find("일치하는 결과 없음"))
            assertNotNull("${texts()}", find("\"user’s note\"이(가) 들어 있는 파일이 없습니다."))
        }
    }

    @Test
    fun p2_45_onlyTheLatestTextIsSearchedAndAFailureCanBeRetried() {
        val host = client
        var busy = true
        client = object : GoatCoreClient by host, LiveViewHostRpc by (host as LiveViewHostRpc) {
            override suspend fun performLiveViewRpc(
                environmentId: String?, method: String, params: JSONObject, clientRequestId: String?,
            ): CoreValueResult<String> {
                val answer = (host as LiveViewHostRpc).performLiveViewRpc(environmentId, method, params, clientRequestId)
                return if (busy && method == "workspace_search_contents") CoreValueResult.Failure("Search is busy.") else answer
            }
        }
        open(GoatRoute.ThreadFiles(GoatFilesScope(environmentId = ENV, projectId = "proj-goat", cwd = "/work/other"))) {
            type("Search files", "nee")
            click("Contents")
            type("nee", "needle")
            val queries = sent("workspace_search_contents").map { it.getJSONObject("input") }
            assertEquals("needle", queries.last().getString("query"))
            assertEquals("the folder on screen is searched", "/work/other", queries.last().getString("cwd"))
            assertNotNull("${texts()}", find("Search is busy."))
            busy = false
            click("Try again")
            assertNotNull("${texts()}", find("No matches found"))
        }
    }

    @Test
    fun p2_45_aLongLineIsCutAroundItsMatch() {
        val line = "    " + "a".repeat(300) + "needle" + "b".repeat(300)
        val snippet = contentSnippet(WorkspaceSearchMatch("a.kt", 1, line, listOf(WorkspaceSearchMatchRange(304, 310))))
        assertEquals("needle", snippet.text.substring(snippet.highlights.single()))
        assertTrue(snippet.text.startsWith("…") && snippet.text.endsWith("…") && snippet.text.length <= 202)
        assertEquals("x = 1", contentSnippet(WorkspaceSearchMatch("a.kt", 1, "\tx = 1")).text)
    }

    // Fixtures -------------------------------------------------------------------------------------------------------

    private fun assertDraftHasComment() {
        val text = draft.draftText
        listOf("<review_comment", "filePath=\"src/App.kt\"", "rangeLabel=\"+2\"", "Name this better", "+val two = 2").forEach {
            assertTrue("the draft misses '$it': $text", it in text)
        }
    }

    private fun respond(rpc: FakeNativeClientBridge.SentRpc): Pair<Boolean, String> {
        val params = JSONObject(rpc.paramsJson)
        val (code, message) = refusals[rpc.method]?.invoke(params)
            ?: return true to (answers[rpc.method]?.invoke(params) ?: "{}")
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = ENV, requestId = rpc.requestId,
                method = rpc.method, ok = false, errorCodeText = code, errorMessage = message, revision = 1L,
            ),
        )
        return false to "{}"
    }

    private fun answer(method: String, body: (JSONObject) -> String) {
        answers[method] = body
    }

    private val files = HashMap<String, String>()

    private fun answerFile(path: String, contents: String) {
        files[path] = contents
        answer("workspace_read_file") { params ->
            val name = params.getString("relativePath")
            JSONObject().put("workspaceFile", JSONObject().put("relativePath", name).put("contents", files[name].orEmpty())).toString()
        }
    }

    private fun answerDiff(vararg paths: String = arrayOf("src/App.kt")) {
        val list = JSONArray(paths.map { JSONObject().put("path", it).put("changeType", "change").put("additions", 2).put("deletions", 0) })
        answer("vcs_diff") { JSONObject().put("diff", JSONObject().put("from", "aaa").put("to", "bbb").put("files", list)).toString() }
        answer("vcs_diff_file_contents") {
            val contents = JSONObject().put("oldContents", "val one = 1\n").put("newContents", "val one = 1\nval two = 2\nval three = 3\n")
            JSONObject().put("contents", contents).toString()
        }
    }

    private fun answerLinkedPullRequest() = answer("thread_pull_request") {
        """{"threadPullRequest":{"pullRequests":[{"url":"https://github.com/goat-si/goat/pull/7","provider":"github",
            "repository":"goat-si/goat","number":7,"projectId":"proj-goat","source":"manual","watching":false,
            "snapshot":{"title":"PR","state":"open","isDraft":false}}]}}"""
    }

    private fun entries(vararg items: Pair<String, String>): String = JSONObject().put(
        "workspaceListing",
        JSONObject().put("entries", JSONArray(items.map { (path, kind) -> JSONObject().put("path", path).put("kind", kind) })),
    ).toString()

    private fun threadFile(vararg path: String) =
        GoatRoute.ThreadFile(GoatFilesScope(environmentId = ENV, threadId = THREAD), path.toList())

    private fun image(activity: Activity, uri: String): Uri = Uri.parse(uri).also {
        shadowOf(activity.contentResolver).registerInputStreamSupplier(it) { ByteArrayInputStream(PNG) }
    }

    private fun frame(json: String) = bridge.emitInboundFrame(ENV, SOCKET, json)

    private fun sent(method: String): List<JSONObject> =
        bridge.sentRpcs.filter { it.method == method }.map { JSONObject(it.paramsJson) }

    /** Runs [act] and fails when any frame left the phone or a message was queued for sending. */
    private fun assertNothingSent(act: () -> Unit) {
        val rpcs = bridge.sentRpcs.size
        val queued = bridge.outbox.size
        act()
        assertEquals("a review comment must not leave the phone", emptyList<String>(), bridge.sentRpcs.drop(rpcs).map { it.method })
        assertEquals("a review comment must not be queued", queued, bridge.outbox.size)
        assertEquals(emptyList<JSONObject>(), sent("pull_request_submit_review"))
    }

    /** Draws the top route of a real navigator on a manual frame clock: an open Compose menu asks for frames forever. */
    private fun open(route: GoatRoute, verify: Screen.() -> Unit): GoatNavigator {
        val registry = GoatDestinationRegistry().apply { registerWorkspaceDestinations(client, drafts, false) { null } }
        val nav = GoatNavigator(GoatNavigationState(), registry)
        nav.push(route)
        val host = McpAppTestComposeHost()
        try {
            host.setContent {
                CompositionLocalProvider(LocalGoatNavigator provides nav) { GoatNativeTheme { nav.registry.Content(route) } }
            }
            val screen = Screen(host)
            screen.settle()
            screen.verify()
        } finally {
            host.dispose()
        }
        return nav
    }

    /** Finds and uses nodes in every attached window, menus and sheets included. */
    private inner class Screen(private val host: McpAppTestComposeHost) {
        val activity: Activity get() = host.activity

        @OptIn(ExperimentalComposeUiApi::class)
        fun settle() = repeat(5) {
            host.pumpFrames(12)
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(120))
            rootViews().flatMap(::findComposeRoots).forEach { it.measureAndLayoutForTest() }
        }

        /** Waits for work on a real background thread, such as reading an image. */
        fun waitFor(what: String, ready: () -> Boolean) {
            val deadline = System.nanoTime() + Duration.ofSeconds(10).toNanos()
            while (!ready()) {
                assertTrue("$what never appeared: ${texts()}", System.nanoTime() < deadline)
                Thread.sleep(20) // discipline-allow: test-fixed-sleep polls a condition with a deadline
                settle()
            }
        }

        private fun nodes(): List<SemanticsNode> =
            rootViews().asReversed().flatMap(::findComposeRoots)
                .flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }

        private fun SemanticsNode.texts() = config.getOrNull(SemanticsProperties.Text).orEmpty()

        private fun matches(label: String): List<SemanticsNode> = nodes().filter { node ->
            node.texts().any { it.text == label } || node.config.getOrNull(SemanticsProperties.EditableText)?.text == label || label in node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
        }

        fun find(label: String): SemanticsNode? = matches(label).firstOrNull()

        fun texts(): List<String> = nodes().flatMap { node -> node.texts().map { it.text } }.distinct()

        /** The first node named [label], or its closest parent, that offers what [action] reads. */
        private fun <T : Any> actionOf(label: String, action: (SemanticsNode) -> T?): T =
            matches(label).firstNotNullOfOrNull { node -> generateSequence(node) { it.parent }.firstNotNullOfOrNull(action) }
                ?: throw AssertionError("No usable node '$label'. Visible: ${texts()}")

        fun click(label: String) {
            actionOf(label) { it.config.getOrNull(SemanticsActions.OnClick)?.action }.invoke()
            settle()
        }

        fun longClick(label: String) {
            actionOf(label) { it.config.getOrNull(SemanticsActions.OnLongClick)?.action }.invoke()
            settle()
        }

        /** Types into the field labelled [label]. */
        fun type(label: String, text: String) {
            actionOf(label) { it.config.getOrNull(SemanticsActions.SetText)?.action }.invoke(AnnotatedString(text))
            settle()
        }

        /** Follows the Markdown link whose text is [label]. */
        fun openLink(label: String) {
            val link = nodes().flatMap { it.texts() }.firstNotNullOfOrNull { text ->
                text.getLinkAnnotations(0, text.length).firstOrNull { label in text.text.substring(it.start, it.end) }?.item
            } as? LinkAnnotation.Clickable ?: throw AssertionError("No link '$label'. Visible: ${texts()}")
            link.linkInteractionListener!!.onClick(link)
            settle()
        }
    }

    private companion object {
        const val ENV = "env-hub"
        const val SOCKET = "sock-1"
        const val THREAD = "thr-1"
        const val CWD = "/work/goat"
        val PNG = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A)
    }
}
