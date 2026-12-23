package si.goat.mobile

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.webkit.WebView
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.IntSize
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.ArtifactText
import si.goat.mobile.core.media.ArtifactVersionRecord
import si.goat.mobile.core.media.EnvironmentLinkPhase
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.artifacts.ArtifactCacheEpochStore
import si.goat.mobile.features.artifacts.ArtifactFullBody
import si.goat.mobile.features.artifacts.ArtifactInvalidationEpochStore
import si.goat.mobile.features.artifacts.ArtifactSource
import si.goat.mobile.features.artifacts.ArtifactTextState
import si.goat.mobile.features.artifacts.ArtifactViewerScreen
import si.goat.mobile.features.artifacts.ArtifactViewerState
import si.goat.mobile.features.artifacts.ResourcesArtifactStrings
import si.goat.mobile.features.artifacts.artifactFullBody
import si.goat.mobile.features.artifacts.artifactFullBodySubtitle
import si.goat.mobile.features.artifacts.artifactViewerRoute
import si.goat.mobile.features.artifacts.standaloneVisualHtml
import si.goat.mobile.features.artifacts.viewerFor
import si.goat.mobile.features.richcontent.RustWave2RichContentAdapter
import si.goat.mobile.features.richcontent.RustWave2RichContentBindings
import si.goat.mobile.features.richcontent.Wave2LiveHtmlDocumentRequest
import si.goat.mobile.features.richcontent.Wave2LiveHtmlDocumentResult
import si.goat.mobile.features.richcontent.Wave2LiveHtmlSurface
import si.goat.mobile.features.richcontent.livehtml.LiveVisualCard
import si.goat.mobile.features.richcontent.livehtml.LiveVisualErrorKind
import si.goat.mobile.features.richcontent.livehtml.LiveVisualPatchPayload
import si.goat.mobile.features.richcontent.livehtml.LiveVisualRuntimeError
import si.goat.mobile.features.richcontent.livehtml.buildLiveVisualDocument
import si.goat.mobile.features.richcontent.livehtml.buildLiveVisualPage
import si.goat.mobile.features.richcontent.livehtml.buildLiveVisualPatchScript
import si.goat.mobile.features.richcontent.livehtml.createGoatVizThemePayload
import si.goat.mobile.features.richcontent.livehtml.errorToShow
import si.goat.mobile.features.richcontent.livehtml.isHtmlPage
import si.goat.mobile.features.richcontent.livehtml.mobileHtmlRenderTheme
import si.goat.mobile.features.richcontent.livehtml.mobileWidgetWebViewLru
import si.goat.mobile.features.richcontent.livehtml.sourcePieces
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/** Beta .25, lane A9: HTML artifacts up to 1 MiB, never cut, shown as a page that scrolls by itself. */
@OptIn(ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class Beta25ArtifactHtml1MiBTest {
    private var ui: Ui? = null

    @After
    fun tearDown() {
        ui?.close()
        ArtifactCacheEpochStore.resetForTesting()
        ArtifactInvalidationEpochStore.resetForTesting()
        RustWave2RichContentAdapter.resetForTests()
        mobileWidgetWebViewLru.reset()
    }

    // ---- The viewer ----

    @Test
    fun aPageOver256KibKeepsItsLastScript() {
        val html = page(bytes = 317_001)
        val received = viewer(html).awaitWebView().received()
        assertTrue("the script at the end is there, whole", LATE_SCRIPT in received)
        assertTrue("every byte is there", received.endsWith(html.removePrefix("<!doctype html>")))
    }

    @Test
    fun aPageOfExactlyOneMebibyteIsShown() {
        val shown = viewer(page(bytes = MIB))
        assertTrue(LATE_SCRIPT in shown.awaitWebView().received())
        assertFalse(shown.has(TOO_LARGE))
    }

    @Test
    fun aPageOverOneMebibyteIsNotCutButExplained() {
        val shown = viewer(page(bytes = MIB + 1))
        shown.await("the notice") { shown.has(TOO_LARGE) }
        assertEquals("nothing of a page that is too large is run", emptyList<WebView>(), shown.webViews())
        assertTrue("the limit is named", shown.has("1 MB"))
        shown.click("Source")
        shown.await("the source") { shown.has("<!doctype html>") }
        assertFalse(shown.has(TOO_LARGE))
    }

    @Test
    fun aPageFillsTheScreenBetweenTheBars() {
        val shown = viewer(page(bytes = 2_000))
        shown.awaitWebView()
        val web = shown.boundsOfDescribed("Draft")
        assertEquals("edge to edge", shown.width, web.width)
        assertTrue("no card height: ${web.height} of ${shown.height}", web.height > shown.height / 2)
        assertTrue("the version is still named", shown.has("v1 of 1"))
    }

    @Test
    fun aPageGetsNoneOfGoatsStyles() {
        val received = viewer(page(bytes = 2_000)).awaitWebView().received()
        for (style in listOf("overflow-y:hidden", "container-type", "goat-fullscreen", "goat-viz-root", "padding:12px 16px")) {
            assertFalse("$style breaks a sticky header", style in received)
        }
        assertTrue("the body of the page is its own", "<body class=\"mine\">" in received)
        assertTrue("the page is still sealed", "Content-Security-Policy" in received && "__goatSandboxEgressLocked" in received)
    }

    @Test
    fun aFragmentScrollsAsAPageWithGoatsStyles() {
        val shown = viewer("<div class=\"card\">Fragment</div>")
        val received = shown.awaitWebView().received()
        assertEquals(shown.width, shown.boundsOfDescribed("Draft").width)
        assertTrue("<body class=\"goat-fullscreen\">" in received)
        assertTrue("#goat-viz-root{overflow-y:visible !important" in received)
    }

    @Test
    fun aLongSourceOpensInPartsAndAShortOneAsBefore() {
        val shown = viewer(page(bytes = 317_001))
        shown.awaitWebView()
        shown.click("Source")
        shown.await("the source") { shown.has("<!doctype html>") }
        assertTrue("only what is on screen is laid out", shown.longestText() <= 1_000)
        assertEquals(emptyList<WebView>(), shown.webViews())
    }

    @Test
    fun aLostConnectionKeepsThePageOpenThatIsTooLongForTheCache() {
        val host = Host(page(bytes = 800_000))
        val shown = viewer(host)
        val web = shown.awaitWebView()
        // Somebody stars it elsewhere, which drops the stored list of versions.
        ArtifactInvalidationEpochStore.recordChange("env-1", host.record.copy(starred = true), deleted = false)
        shown.settle()
        for (phase in listOf(EnvironmentLinkPhase.RECONNECTING, EnvironmentLinkPhase.DISCONNECTED, EnvironmentLinkPhase.CONNECTED)) {
            host.link.value = phase
            shown.settle()
            assertSame("the same page, where the person had scrolled to", web, shown.awaitWebView())
            shown.await("the right label for $phase") { shown.has("Cached") == (phase != EnvironmentLinkPhase.CONNECTED) }
        }
    }

    // ---- Visuals in a chat ----

    @Test
    fun aChatVisualKeepsItsLimitAndIsNeverCut() {
        val html = "<p>chat</p>" + "x".repeat(256 * 1024) + "<script>$LATE_SCRIPT</script>"
        val shown = render { LiveVisualCard(id = "chat-1", html = html, isFinal = true, title = "Big") }
        assertTrue(shown.has(TOO_LARGE))
        assertTrue(shown.has("256 KB"))
        assertEquals(emptyList<WebView>(), shown.webViews())
        val small = render { LiveVisualCard(id = "chat-2", html = "<p>chat</p>", isFinal = true, title = "Small") }
        assertFalse(small.has(TOO_LARGE))
        assertEquals(1, small.webViews().size)
    }

    @Test
    fun aFinishedVisualIsNeverCutOnItsWayToTheWebView() {
        val html = "x".repeat(256 * 1024) + LATE_SCRIPT
        assertTrue(LATE_SCRIPT in buildLiveVisualPatchScript(LiveVisualPatchPayload(html, isFinal = true, seq = 1)))
        assertFalse(LATE_SCRIPT in buildLiveVisualPatchScript(LiveVisualPatchPayload(html, isFinal = false, seq = 1)))
    }

    // ---- The parts ----

    @Test
    fun nothingOfThePageComesBeforeThePolicyAndTheLockdown() {
        // A browser ends the comment at its first ">", so this script would run first if the comment were kept in front.
        val page = "\uFEFF<!--><script>early()</script>-->\n<!DOCTYPE html><html><body>x</body></html>"
        val built = buildLiveVisualPage(page, "s".repeat(32))
        assertTrue(built.startsWith("<!doctype html><meta http-equiv=\"Content-Security-Policy\""))
        assertTrue(built.indexOf("__goatSandboxEgressLocked") < built.indexOf("early()"))
        assertTrue("written as the author wrote it", built.endsWith(page.removePrefix("\uFEFF")))
        assertFalse("a page without a doctype keeps its own mode", buildLiveVisualPage("<html></html>", "s").startsWith("<!doctype"))
    }

    @Test
    fun aRefreshDoesNotEmptyThePage() {
        val kept = "<meta charset=\"utf-8\"><meta name=\"refresh\" content=\"no\">"
        val body = "</head><body><script>var tag='<meta http-equiv=refresh content=5>'</script></body></html>"
        val built = buildLiveVisualPage("<html><head>$kept<META content='60' HTTP-EQUIV = 'Refresh'><meta http-equiv=refresh content=1>$body", "s")
        assertTrue(built.endsWith("<html><head>$kept$body"))
    }

    @Test
    fun theErrorThatExplainsTheMostIsShown() {
        val stopped = LiveVisualRuntimeError(LiveVisualErrorKind.RUNTIME, "stopped")
        val first = LiveVisualRuntimeError(LiveVisualErrorKind.RUNTIME, "x is not defined")
        val blocked = LiveVisualRuntimeError(LiveVisualErrorKind.SCRIPT, "External script blocked")
        fun shown(vararg errors: LiveVisualRuntimeError) = errors.fold(null as LiveVisualRuntimeError?) { shown, next -> errorToShow(shown, next, "stopped") }
        assertEquals(first, shown(first, first.copy(message = "y is not defined")))
        assertEquals(blocked, shown(first, blocked, first))
        assertEquals(stopped, shown(blocked, stopped, first))
    }

    @Test
    fun aPageWithChartsGetsTheOfflineLibrary() {
        val cdn = "<script src=\"https://cdn.jsdelivr.net/npm/chart.js\"></script>"
        val page = "<!doctype html><html><head>$cdn</head><body><script>new Chart(c,{})</script></body></html>"
        val built = buildLiveVisualPage(page, "s") { "/*library*/" }
        assertTrue(built.indexOf("/*library*/") in 1 until built.indexOf("new Chart(c"))
        assertFalse(cdn in built)
        assertFalse("/*library*/" in buildLiveVisualPage("<html></html>", "s") { "/*library*/" })
    }

    @Test
    fun pagesAndFragmentsAreToldApart() {
        for (page in listOf("<!doctype html><p>1", "\uFEFF <!-- a --><!-- b -->\n<HTML lang='ko'>", "<!DOCTYPE\n HTML>", "<head></head>", "<body class=a>")) {
            assertTrue(page, isHtmlPage(page))
        }
        for (fragment in listOf("", "<div><body></div>", "<header>1</header>", "<!DOCTYPE svg><svg/>", "text <html>", "<!-- open")) {
            assertFalse(fragment, isHtmlPage(fragment))
        }
    }

    @Test(timeout = 10_000)
    fun manyCommentsBeforeAFragmentDoNotStopTheApp() {
        assertFalse(isHtmlPage("<!--a-->".repeat(100_000) + "<div>"))
    }

    @Test
    fun eachStateHasItsBody() {
        fun body(kind: String, text: String?, showSource: Boolean = false) = artifactFullBody(
            kind, viewerFor(kind), showSource, text?.let { ArtifactTextState.Ready(it, ArtifactSource.Live) } ?: ArtifactTextState.Loading,
        )
        assertEquals(ArtifactFullBody.Opening, body("html", null))
        assertNull(body("markdown", null))
        assertNull("explained below the details", body("html", "<html>" + "x".repeat(MIB)))
        assertNull("한 is three bytes", body("html", "한".repeat(MIB / 3 + 1)))
        assertEquals(ArtifactFullBody.Page("<svg/>", asWritten = false), body("svg", "<svg/>"))
        assertEquals(ArtifactFullBody.Page("<html>1</html>", asWritten = true), body("html", "<html>1</html>"))
        assertNull(body("html", "<html>short</html>", showSource = true))
        assertTrue(body("code", "x".repeat(70_000)) is ArtifactFullBody.Source)
        val theme = createGoatVizThemePayload(mobileHtmlRenderTheme(GoatTokens.LightColors))
        for (visual in listOf("<b>Hi</b>", "<!doctype html><html><body class=\"card\">Hi</body></html>")) {
            val shown = body("html", standaloneVisualHtml(visual, "Greeting", theme) { "" }) as ArtifactFullBody.Page
            assertFalse("a saved visual keeps GOAT's styles", shown.asWritten)
            assertTrue(shown.html, "Hi" in shown.html && "Content-Security-Policy" !in shown.html)
        }
    }

    @Test
    fun aSavedCopyIsStillCalledOne() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val record = ArtifactRecord(artifactId = "a", title = "T", kind = "html", latestVersion = 28, latestVersionId = "v", updatedAtMs = 1L, createdAtMs = 1L)
        fun line(source: ArtifactSource) = artifactFullBodySubtitle(
            ArtifactViewerState(record, null, source, 28, ArtifactTextState.Ready("x", source), null, false), 28, "Studio", ResourcesArtifactStrings(context.resources),
        )
        assertEquals("v28 of 28 · Latest · Studio", line(ArtifactSource.Live))
        assertTrue(line(ArtifactSource.Cached(1L)), line(ArtifactSource.Cached(1L)).endsWith(" · v28 of 28 · Latest · Studio"))
    }

    @Test
    fun theSourceIsSplitWithoutLosingACharacter() {
        val text = "one\r\n\n" + "😀".repeat(1_500) + "\nlast\n"
        val pieces = sourcePieces(text)
        assertEquals(text.replace("\n", ""), pieces.joinToString("") { text.substring(it.start, it.end) })
        assertEquals(listOf(1, 2, 3, 4, 5), pieces.mapNotNull { it.number })
        assertTrue(pieces.all { it.end - it.start <= 1_000 })
        assertTrue("no character is split", pieces.none { it.end < text.length && text[it.end].isLowSurrogate() })
        assertEquals(1, sourcePieces("").size)
    }

    @Test
    fun rustIsToldThatAnArtifactIsMeantAndItsRefusalIsFinal() {
        var options = ""
        var answer = """{"schemaVersion":1,"ok":true,"data":{"html":"<html>","csp":"default-src 'none'"}}"""
        RustWave2RichContentAdapter.bind(object : RustWave2RichContentBindings {
            override fun richBuildLiveHtmlDocumentJson(fragment: String, optionsJson: String): String = answer.also { options = optionsJson }
            override fun richExtractSegmentsJson(markdown: String): String = error("not used")
            override fun richRouteFenceJson(info: String?, isClosed: Boolean, mathEnabled: Boolean, genUiBudgeted: Boolean): String = error("not used")
            override fun richValidateGenuiCardJson(raw: String, streaming: Boolean): String = error("not used")
            override fun richNavigationDecisionJson(inputJson: String): String = error("not used")
            override fun richParseChartJson(raw: String, streaming: Boolean): String = error("not used")
        })
        val artifact = Wave2LiveHtmlDocumentRequest(surface = Wave2LiveHtmlSurface.ARTIFACT_DOCUMENT)
        assertTrue(RustWave2RichContentAdapter.buildLiveHtmlDocument("<html>", artifact) is Wave2LiveHtmlDocumentResult.Built)
        assertEquals("artifact-document", JSONObject(options).getString("surface"))
        RustWave2RichContentAdapter.buildLiveHtmlDocument("<p>", Wave2LiveHtmlDocumentRequest())
        assertFalse("a visual in a chat keeps the smaller limit", JSONObject(options).has("surface"))

        answer = """{"schemaVersion":1,"ok":false,"error":{"code":"too_large","message":"m","exceededLimit":true,"actualBytes":1048577,"maxBytes":1048576}}"""
        assertEquals(Wave2LiveHtmlDocumentResult.TooLarge, RustWave2RichContentAdapter.buildLiveHtmlDocument("<html>", artifact))
        assertNull("and nothing is built in its place", buildLiveVisualDocument("<html>", artifact))
        answer = """{"schemaVersion":1,"ok":false,"error":{"code":"invalid_options","message":"m"}}"""
        assertEquals(Wave2LiveHtmlDocumentResult.Unavailable, RustWave2RichContentAdapter.buildLiveHtmlDocument("<html>", artifact))
    }

    @Test
    fun everyLanguageHasTheNoticeAndNamesTheButton() {
        val res = listOf("src/main/res", "app/src/main/res", "apps/mobile-android/app/src/main/res").map(::File).first { it.isDirectory }
        fun strings(file: File) = Regex("""<string name="([^"]+)">([^<]*)</string>""").findAll(file.readText()).associate { it.groupValues[1] to it.groupValues[2] }
        for (locale in listOf("", "-de", "-es", "-fr", "-ja", "-ko", "-pt-rBR", "-ru", "-zh")) {
            val own = strings(File(res, "values$locale/strings_b25_a9_artifact_html.xml"))
            assertEquals(locale, setOf("b25_a9_too_large", "b25_a9_size_mb", "b25_a9_size_kb"), own.keys)
            assertTrue(locale, "%1$" + "s" in own.getValue("b25_a9_too_large"))
            assertTrue(locale, "%1$" + "d" in own.getValue("b25_a9_size_mb") && "%1$" + "d" in own.getValue("b25_a9_size_kb"))
            val button = strings(File(res, "values$locale/strings_android_native.xml")).getValue("files_mode_source")
            assertTrue("$locale: $button", button in own.getValue("b25_a9_too_large"))
        }
    }

    // ---- Harness ----

    /** A page of exactly [bytes] bytes with a sticky header and, at its very end, a script. */
    private fun page(bytes: Int): String {
        val head = "<!doctype html>\n<html lang=\"ko\"><head><style>header{position:sticky;top:0}</style></head>\n<body class=\"mine\"><header>한</header>\n"
        val tail = "\n<script>$LATE_SCRIPT</script></body></html>"
        val line = "<p>row</p>\n"
        val room = bytes - head.toByteArray().size - tail.length
        val html = head + line.repeat(room / line.length) + " ".repeat(room % line.length) + tail
        assertEquals(bytes, html.toByteArray().size)
        return html
    }

    /** One computer with one html artifact. */
    private class Host(private val text: String) : GoatRichContentHost {
        val link = MutableStateFlow(EnvironmentLinkPhase.CONNECTED)
        val record = ArtifactRecord(
            artifactId = "art_1", title = "Draft", kind = "html", latestVersion = 1, latestVersionId = "v1", updatedAtMs = 1L, createdAtMs = 1L,
        )
        private val version = ArtifactVersionRecord("art_1", 1, "v1", "sha1", 1L, pinned = false, change = "create", createdAtMs = 1L)

        override fun observeEnvironmentLink(environmentId: String): StateFlow<EnvironmentLinkPhase> = link
        override suspend fun getArtifact(environmentId: String, artifactId: String): HostCallResult<ArtifactDetail> =
            HostCallResult.Success(ArtifactDetail(record, listOf(version)))
        override suspend fun readArtifactText(environmentId: String, artifactId: String, version: Int): HostCallResult<ArtifactText> =
            HostCallResult.Success(ArtifactText(record, this.version, text))
    }

    private fun viewer(html: String): Ui = viewer(Host(html))

    private fun viewer(host: Host): Ui = render { ArtifactViewerScreen(artifactViewerRoute("env-1", "Studio", "art_1"), host) }

    private fun render(content: @Composable () -> Unit): Ui {
        ui?.close()
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        return Ui { CompositionLocalProvider(LocalGoatNavigator provides navigator) { content() } }.also { ui = it }
    }

    /** Everything the WebView was given: the document, and the script that fills GOAT's shell after it has loaded. */
    private fun WebView.received(): String {
        webViewClient.onPageFinished(this, "about:blank")
        val shadow = shadowOf(this)
        return shadow.lastLoadDataWithBaseURL.data + shadow.lastEvaluatedJavascript.orEmpty()
    }

    /** Own recomposer: the default one stays bound to the first Robolectric test (Beta25A4SurfacesTest). */
    private class Ui(content: @Composable () -> Unit) {
        private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val clock = BroadcastFrameClock()
        private val main = Handler(Looper.getMainLooper()).asCoroutineDispatcher() + clock
        private val recomposer = Recomposer(main)
        private val job = CoroutineScope(main).launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        private var frameNanos = 0L
        private val view = ComposeView(controller.get())
        val width: Int get() = view.width
        val height: Int get() = view.height

        init {
            view.setParentCompositionContext(recomposer)
            view.setContent { GoatNativeTheme { content() } }
            controller.get().setContentView(view)
            settle()
        }

        private fun views(root: View): List<View> =
            listOf(root) + ((root as? ViewGroup)?.let { group -> (0 until group.childCount).flatMap { views(group.getChildAt(it)) } }.orEmpty())

        private fun roots(): List<ViewRootForTest> = views(view).filterIsInstance<ViewRootForTest>()

        private fun nodes(): List<SemanticsNode> = roots().flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true) }

        private fun texts(node: SemanticsNode) = node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
            node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

        fun settle() = repeat(8) {
            Snapshot.sendApplyNotifications()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(50))
            frameNanos += 50_000_000L
            clock.sendFrame(frameNanos)
            roots().forEach { it.measureAndLayoutForTest() }
            shadowOf(Looper.getMainLooper()).idle()
        }

        fun webViews(): List<WebView> = views(view).filterIsInstance<WebView>()

        /** The space of the view that is described as [label]. The WebView itself gets no layout pass here. */
        fun boundsOfDescribed(label: String): IntSize =
            nodes().single { label in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }.size

        fun longestText(): Int = nodes().flatMap(::texts).maxOf { it.length }

        fun has(text: String) = nodes().any { node -> texts(node).any { text in it } }

        fun awaitWebView(): WebView {
            await("the page") { webViews().singleOrNull()?.let { shadowOf(it).lastLoadDataWithBaseURL } != null }
            return webViews().single()
        }

        fun await(what: String, ready: () -> Boolean) {
            val deadline = System.nanoTime() + 10_000_000_000L
            while (!ready()) {
                if (System.nanoTime() > deadline) throw AssertionError("Timed out waiting for $what in ${nodes().flatMap(::texts).map { it.take(80) }}")
                Thread.sleep(20) // discipline-allow: test-fixed-sleep one tick of a bounded 10 s poll
                settle()
            }
        }

        fun click(label: String) {
            val node = nodes().last { node -> label in texts(node) && node.config.getOrNull(SemanticsActions.OnClick) != null }
            node.config[SemanticsActions.OnClick].action?.invoke()
            settle()
        }

        fun close() {
            view.disposeComposition()
            shadowOf(Looper.getMainLooper()).idle()
            recomposer.cancel()
            job.cancel()
            controller.pause().stop().destroy()
        }
    }

    private companion object {
        const val MIB = 1_048_576
        const val LATE_SCRIPT = "document.title='goat-late-ran';"
        const val TOO_LARGE = "Too large to preview"
    }
}
