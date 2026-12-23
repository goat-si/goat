package si.goat.mobile

import android.content.Context
import android.graphics.Bitmap
import android.net.Uri
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import kotlin.random.Random
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowDialog
import org.w3c.dom.Element
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.media.MediaStudioMode
import si.goat.mobile.core.media.PreviewMediaHostCalls
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffFileDetail
import si.goat.mobile.features.devtools.DiffFileStatus
import si.goat.mobile.features.devtools.DiffFileSummaryItem
import si.goat.mobile.features.devtools.DiffHunkItem
import si.goat.mobile.features.devtools.DiffLineItem
import si.goat.mobile.features.devtools.DiffLineKind
import si.goat.mobile.features.devtools.diff.DiffLineStyles
import si.goat.mobile.features.devtools.diff.ReviewCommentPasteLogic
import si.goat.mobile.features.devtools.files.FileFind
import si.goat.mobile.features.devtools.files.WorkspaceFilePaths
import si.goat.mobile.features.devtools.files.WorkspaceFileRevision
import si.goat.mobile.features.mcpapp.McpAppTestComposeHost
import si.goat.mobile.features.media.studio.FleetRoutedMediaHostCalls
import si.goat.mobile.features.media.studio.MediaStudioContent
import si.goat.mobile.features.media.studio.MediaStudioController
import si.goat.mobile.features.media.studio.MediaStudioDraft
import si.goat.mobile.features.media.studio.MediaStudioReference
import si.goat.mobile.features.media.studio.mediaCallsFor
import si.goat.mobile.features.media.studio.relayedMediaDraft
import si.goat.mobile.features.prs.data.ForgeLink
import si.goat.mobile.features.prs.data.ForgeLinks
import si.goat.mobile.features.prs.data.PullRequestAnchor
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.detail.PullRequestAttachmentKind
import si.goat.mobile.features.prs.detail.PullRequestAttachmentViewer
import si.goat.mobile.features.prs.detail.PullRequestDescriptionAttachment
import si.goat.mobile.features.prs.detail.opensInApp
import si.goat.mobile.features.prs.ui.PullRequestTranslator
import si.goat.mobile.navigation.GoatRoute

/** Beta .25 lane A3: the new parts behind Beta25FilesGitPrsMediaTest, each on its own. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34])
class Beta25FilesGitPrsPartsTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()

    // D4-NEW-21 ------------------------------------------------------------------------------------------------------------

    private fun resources(locale: String): Element {
        val file = listOf(File("src/main/res"), File("app/src/main/res")).first(File::isDirectory).resolve("values$locale/strings_b25_a3.xml")
        return DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(file).documentElement
    }

    private fun strings(locale: String): Map<String, String> = resources(locale).getElementsByTagName("string").let { nodes ->
        (0 until nodes.length).map { nodes.item(it) as Element }.associate { it.getAttribute("name") to it.textContent }
    }

    private fun array(locale: String, name: String): List<String> {
        val arrays = resources(locale).getElementsByTagName("string-array")
        val array = (0 until arrays.length).map { arrays.item(it) as Element }.single { it.getAttribute("name") == name }
        val items = array.getElementsByTagName("item")
        return (0 until items.length).map { items.item(it).textContent.replace("\\'", "'").replace("\\\"", "\"").replace("\\u0020", " ") }
    }

    private fun slots(text: String) = Regex("\\{\\d|%\\d\\$[sd]").findAll(text).map { it.value }.sorted().toList()

    @Test
    fun d4new21_everyLanguageHasEveryTextWithTheSameSlots() {
        val english = strings("")
        val source = array("", "b25_pr_source")
        assertEquals("no phrase twice", source.size, source.toSet().size)
        for (locale in LOCALES) {
            val texts = strings(locale)
            assertEquals(locale, english.keys, texts.keys)
            texts.forEach { (name, text) -> assertEquals("$locale $name", slots(english.getValue(name)), slots(text)) }
            val phrases = array(locale, "b25_pr_text")
            assertEquals(locale, source.size, phrases.size)
            source.zip(phrases).forEach { (from, to) -> assertEquals("$locale $from", slots(from), slots(to)) }
        }
    }

    @Test
    fun d4new21_phrasesAreTranslatedAndNamesAreLeftAlone() {
        val korean = PullRequestTranslator(array("", "b25_pr_source"), array("-ko", "b25_pr_text"))
        assertEquals("설명", korean("Description"))
        assertEquals("copy inside copy is translated too", "검사, 모든 검사 통과", korean("Checks, All checks passed"))
        assertEquals("a branch called like a label stays a name", "Open과(와) 충돌해요", korean("Conflicts with Open"))
        assertEquals("the longest phrase wins", "5개 중 3개 통과", korean("3 of 5 passed"))
        assertEquals("unknown text stays", "Fix the parser", korean("Fix the parser"))
        val refusal = "Could not identify the fork and parent repositories."
        assertEquals("a message of the computer stays whole", refusal, korean.phrase(refusal))
        assertEquals("다시 시도하세요.", korean.phrase("Try again."))
        assertEquals("님이 승인했어요", korean(" approved"))
        assertEquals("a title that ends like a phrase stays whole", "1단계: Mark the request approved", korean("Stop 1: Mark the request approved"))
        assertEquals("커밋 abc 보기, Fix jobs waiting for approval", korean("View commit abc, Fix jobs waiting for approval"))
        assertEquals("표시된 파일 1개", korean("1 visible file"))
        val english = PullRequestTranslator(array("", "b25_pr_source"), array("", "b25_pr_text"))
        for (text in listOf("Description", "Conflicts with main", "3 of 5 passed", "Checks, All checks passed")) assertEquals(text, english(text))
    }

    // A-05, A-06, A-21 ------------------------------------------------------------------------------------------------------

    @Test
    fun a21_addressesOfPullRequestsAndIssuesAreRead() {
        val cases = mapOf(
            "https://github.com/goat-si/goat/pull/7" to ForgeLink("github.com", "goat-si/goat", 7, false),
            "https://www.github.com/goat-si/goat/pull/7/files#diff-ab" to ForgeLink("github.com", "goat-si/goat", 7, false),
            "https://git.example.com:8443/team/app/pulls/3" to ForgeLink("git.example.com:8443", "team/app", 3, false),
            "https://gitlab.com/group/sub/app/-/merge_requests/9" to ForgeLink("gitlab.com", "group/sub/app", 9, false),
            "https://gitlab.com/group/app/-/issues/2" to ForgeLink("gitlab.com", "group/app", 2, true),
            "https://github.com/goat-si/goat/issues/12?x=1#issuecomment-4" to ForgeLink("github.com", "goat-si/goat", 12, true),
        )
        cases.forEach { (url, link) -> assertEquals(url, link, ForgeLink.parse(url)) }
        for (url in listOf(
            "https://github.com/goat-si/goat", "https://github.com/goat-si/goat/blob/main/pull/3", "https://github.com/goat-si/goat/pull/abc",
            "https://github.com@evil.example/goat-si/goat/pull/7/../..", "javascript:alert(1)", "/goat-si/goat/pull/7", "https://github.com/pull/7",
        )) assertNull(url, ForgeLink.parse(url))
    }

    @Test
    fun a21_theRestOfTheAddressNamesAPlace() {
        val pull = "https://github.com/goat-si/goat/pull/7"
        val sha = "0123456789abcdef0123456789abcdef01234567"
        val cases = mapOf(
            pull to null,
            "$pull/files" to PullRequestAnchor.Code(),
            "$pull/files#diff-abc123R4" to PullRequestAnchor.Code(),
            "$pull/commits" to PullRequestAnchor.Commits,
            "$pull/commits/$sha" to PullRequestAnchor.Code(sha),
            "$pull/checks" to PullRequestAnchor.Checks,
            "$pull#discussion_r55" to PullRequestAnchor.Timeline("discussion_r55"),
            "$pull/files#r55" to PullRequestAnchor.Timeline("discussion_r55"),
            "$pull#issuecomment-7" to PullRequestAnchor.Timeline("issuecomment-7"),
            "https://gitlab.com/g/a/-/merge_requests/9/diffs" to PullRequestAnchor.Code(),
            "https://gitlab.com/g/a/-/merge_requests/9#note_8" to PullRequestAnchor.Timeline("note_8"),
        )
        cases.forEach { (url, anchor) -> assertEquals(url, anchor, PullRequestAnchor.parse(url)) }
    }

    private fun project(id: String, key: String?, environment: String = "env") =
        NewTaskProject(environmentId = environment, id = id, title = id, workspaceRoot = "/w/$id", repositoryKey = key)

    @Test
    fun a21_aLinkOpensThroughAProjectOfItsRepositoryOrItsHost() {
        val projects = listOf(
            project("other", "github.com/goat-si/other"), project("goat", "github.com/goat-si/goat"),
            project("elsewhere", "git.example.com/team/app", environment = "env-2"), project("none", null),
        )
        fun open(url: String) = ForgeLinks.route(url, "env", "other", projects)
        assertEquals(GoatRoute.PullRequest("env", "goat", "goat-si/goat", 7), open("https://github.com/goat-si/goat/pull/7"))
        assertEquals("the project it came from lends its host", GoatRoute.PullRequest("env", "other", "a/b", 7), open("https://github.com/a/b/pull/7"))
        assertEquals(GoatRoute.IssueDetail("env", "goat", "github.com", "goat-si/goat", 7), open("https://github.com/goat-si/goat/issues/7"))
        assertNull("no project on that host on this computer", open("https://git.example.com/team/app/pull/7"))
    }

    @Test
    fun a21_aPullRequestIsAskedForOnTheHostOfItsProject() {
        val projects = listOf(project("app", "git.example.com/team/app"), project("local", "name-without-host/x"))
        fun host(project: String, named: String? = null) = ForgeLinks.hostOf(PullRequestRef("env", project, "team/app", 1, named), projects)
        assertEquals("git.example.com", host("app"))
        assertEquals("gitlab.com", host("app", named = "gitlab.com"))
        assertEquals("github.com", host("local"))
        assertEquals("github.com", host("unknown"))
    }

    // A-22 --------------------------------------------------------------------------------------------------------------------

    @Test
    fun a22_anImageOpensInTheAppAndOneThatDoesNotLoadGoesToTheBrowser() {
        val image = PullRequestDescriptionAttachment("https://example.com/shot.png", "shot", PullRequestAttachmentKind.IMAGE)
        fun outcome(loaded: ImageBitmap?): String {
            var unavailable = false
            val host = McpAppTestComposeHost()
            try {
                host.setContent {
                    GoatNativeTheme { PullRequestAttachmentViewer(image, onDismiss = {}, onUnavailable = { unavailable = true }, loadImage = { loaded }) }
                }
                host.pumpFrames(12)
                return if (unavailable) "browser" else if (ShadowDialog.getLatestDialog()?.isShowing == true) "viewer" else "nothing"
            } finally {
                host.dispose()
            }
        }
        assertEquals("browser", outcome(null))
        assertEquals("viewer", outcome(ImageBitmap(4, 4)))
        assertTrue(opensInApp(image))
        assertTrue("only encrypted addresses are fetched", !opensInApp(image.copy(uri = "http://example.com/shot.png")))
        assertTrue(!opensInApp(image.copy(kind = PullRequestAttachmentKind.UNKNOWN)))
    }

    // D4-NEW-20 -----------------------------------------------------------------------------------------------------------------

    private fun line(id: Int, kind: DiffLineKind, text: String) = DiffLineItem("l$id", kind, id, id, text)

    private fun kotlinDiff(vararg lines: DiffLineItem) = DiffFileDetail(
        summary = DiffFileSummaryItem(path = "a.kt", status = DiffFileStatus.entries.first(), additions = 1, deletions = 1),
        hunks = listOf(DiffHunkItem("h", "@@", oldStart = 1, oldCount = 2, newStart = 1, newCount = 2, lines = lines.toList())),
    )

    @Test
    fun d4new20_diffLinesHaveSyntaxColoursAndMarkTheChangedWord() {
        val old = line(1, DiffLineKind.DELETION, "val total = 1")
        val new = line(2, DiffLineKind.ADDITION, "val total = 2")
        val same = line(3, DiffLineKind.CONTEXT, "return total // done")
        for (dark in listOf(false, true)) {
            val styles = DiffLineStyles.build(kotlinDiff(old, new, same), isDark = dark)
            assertTrue("the keyword is coloured", styles.getValue(new).text.spanStyles.any { it.start == 0 && it.end == 3 && it.item.color != Color.Unspecified })
            assertEquals(listOf("1"), styles.getValue(old).changed.map { old.content.substring(it) })
            assertEquals(listOf("2"), styles.getValue(new).changed.map { new.content.substring(it) })
            assertEquals(emptyList<IntRange>(), styles.getValue(same).changed)

            val drawn = DiffLineStyles.compose("+val total = 2", 0, styles.getValue(new), mark = Color.Green, word = Color.Yellow)
            assertEquals("+val total = 2", drawn.text)
            assertEquals("the word behind the + is marked", listOf("2"), drawn.spanStyles.filter { it.item.background == Color.Yellow }.map { drawn.text.substring(it.start, it.end) })
            val wrapped = DiffLineStyles.compose(" = 2", 10, styles.getValue(new), mark = Color.Green, word = Color.Yellow)
            assertEquals(listOf("2"), wrapped.spanStyles.filter { it.item.background == Color.Yellow }.map { wrapped.text.substring(it.start, it.end) })
        }
    }

    // NQ-05 ----------------------------------------------------------------------------------------------------------------------

    @Test
    fun nq05_aPhotoOverTheLimitIsMadeSmallerForAReviewComment() {
        val side = 2200
        val noise = IntArray(side * side).also { pixels -> val random = Random(7); for (i in pixels.indices) pixels[i] = random.nextInt() or (0xFF shl 24) }
        val png = ByteArrayOutputStream().also { Bitmap.createBitmap(noise, side, side, Bitmap.Config.ARGB_8888).compress(Bitmap.CompressFormat.PNG, 100, it) }.toByteArray()
        assertTrue("the photo is over the limit: ${png.size}", png.size > ReviewCommentPasteLogic.MAX_IMAGE_BYTES)
        val uri = Uri.parse("content://photos/1")
        shadowOf(context.contentResolver).registerInputStreamSupplier(uri) { ByteArrayInputStream(png) }
        val payload = ReviewCommentPasteLogic.readImagePayloads(context, listOf(uri)).single()
        assertTrue("${payload.size}", payload.size <= ReviewCommentPasteLogic.MAX_IMAGE_BYTES)
        val result = ReviewCommentPasteLogic.pasteImages(emptyList(), listOf(payload))
        assertNull(result.errorMessage)
        assertEquals("image/jpeg", result.attachments.single().mimeType)
    }

    // DV-02, DV-12, A-07 -----------------------------------------------------------------------------------------------------------

    @Test
    fun dv02_onlyAFileThatCanBeWrittenBackAsItWasCanBeEdited() {
        fun read(encoding: String = "utf-8", ends: String = "lf", truncated: Boolean = false, version: String? = "v", path: String = "a.txt") =
            WorkspaceFileRevision.parse(
                path,
                """{"workspaceFile":{"contents":"a\r\nb","truncated":$truncated,"exists":true${version?.let { ""","version":"$it"""" }.orEmpty()},
                    "textFormat":{"encoding":"$encoding","bom":false,"lineEnding":"$ends"}}}""",
            )
        assertEquals("a\nb", read()?.text)
        assertNull(read(encoding = "unsupported"))
        assertNull(read(ends = "mixed"))
        assertNull(read(truncated = true))
        assertNull(read(version = null))
        assertNull("a file outside the workspace is only read", read(path = "/etc/hosts"))
    }

    @Test
    fun dv12_everyMatchIsFoundOnItsLine() {
        val found = FileFind.search("Ab\nxabab\n\naB", "ab")
        assertEquals(listOf(1 to 0..1, 2 to 1..2, 2 to 3..4, 4 to 0..1), found.matches.map { it.line to it.range })
        assertEquals(0, FileFind.search("a", "").matches.size)
        assertTrue(FileFind.search("a".repeat(5_000), "a").limited)
    }

    @Test
    fun a07_pathsStayFullOnlyOutsideTheWorkspace() {
        val cwd = "/work/goat"
        assertEquals("a/b.txt", WorkspaceFilePaths.inWorkspace("/work/goat/a/b.txt", cwd))
        assertEquals("/work/goat-2/b.txt", WorkspaceFilePaths.inWorkspace("/work/goat-2/b.txt", cwd))
        assertEquals("a/b.txt", WorkspaceFilePaths.inWorkspace("a/b.txt", cwd))
        assertEquals("src/a.txt", WorkspaceFilePaths.inWorkspace("C:\\Work\\src\\a.txt", "c:/work"))
        assertNull(WorkspaceFilePaths.problem("/etc/hosts"))
        assertNotNull(WorkspaceFilePaths.problem("/etc/../root"))
        assertNotNull(WorkspaceFilePaths.problem("../a"))
    }

    // D4-NEW-03 ----------------------------------------------------------------------------------------------------------------------

    @Test
    fun d4new03_aDraftForARelayedComputerMakesImagesFromTextOnly() {
        val draft = relayedMediaDraft(MediaStudioDraft(prompt = "a goat", mode = MediaStudioMode.VIDEO, references = listOf(MediaStudioReference("/a.png")), maskPath = "/m.png"))
        assertEquals(MediaStudioMode.IMAGE, draft.mode)
        assertEquals("a goat", draft.prompt)
        assertEquals(emptyList<MediaStudioReference>(), draft.references)
        assertNull(draft.maskPath)
    }

    @Test
    fun d4new03_theClientOfTheAppRoutesARelayedStudio() {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val live = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = FakeNativeClientBridge(), ioDispatcher = Dispatchers.Unconfined)
        val cutover = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        // The chain GoatNativeApplication builds.
        val app = HotShellOverlayGoatCoreClient(
            gated = CutoverGatedGoatCoreClient(PenChannel.DEV, cutoverState = cutover, underlyingProvider = { live }, scope = scope, ioDispatcher = Dispatchers.Unconfined),
            cutoverState = cutover, hotShellWorkspace = MutableStateFlow(null), scope = scope, dispatcher = Dispatchers.Unconfined,
        )
        val refused = runBlocking { mediaCallsFor(app, "peer", relayedBy = "hub", refusal = "Pair directly").deleteMediaItem("peer", "item") }
        assertEquals("direct_pairing_required", (refused as CoreValueResult.Failure).errorCode)
        assertTrue(mediaCallsFor(app, "peer", relayedBy = "hub", refusal = "") is FleetRoutedMediaHostCalls)
        assertTrue("a paired computer is called as it is", mediaCallsFor(app, "hub", relayedBy = null, refusal = "") === app)
        scope.cancel()
    }

    @Test
    fun d4new03_aRelayedStudioHidesWhatWouldChangeTheRelayingComputer() {
        fun labels(notice: String?): List<String> {
            val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
            val calls = PreviewMediaHostCalls()
            val controller = MediaStudioController("studio-${notice.hashCode()}", calls, scope)
            val host = McpAppTestComposeHost()
            try {
                host.setContent {
                    GoatNativeTheme {
                        MediaStudioContent(
                            controller = controller, hostCalls = calls, loadBitmap = { _, _ -> null }, canOpenProviderSettings = true,
                            onOpenProviderSettings = {}, onBack = {}, relayedNotice = notice,
                        )
                    }
                }
                host.pumpFrames(24)
                return host.collectSemanticsNodes().flatMap { node ->
                    node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
                        node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
                }
            } finally {
                host.dispose()
                scope.cancel()
            }
        }
        val paired = labels(null)
        assertTrue("$paired", "Providers" in paired && "Add image" in paired)
        val relayed = labels("Pair directly")
        assertTrue("$relayed", "Pair directly" in relayed && "Providers" !in relayed && "Add image" !in relayed)
    }

    private companion object {
        val LOCALES = listOf("", "-de", "-es", "-fr", "-ja", "-ko", "-pt-rBR", "-ru", "-zh")
    }
}
