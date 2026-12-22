package si.goat.mobile

import android.app.Application
import android.content.res.Configuration
import android.graphics.Bitmap
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.sp
import java.io.ByteArrayOutputStream
import java.io.File
import java.lang.reflect.Proxy
import java.security.MessageDigest
import java.util.Locale
import javax.xml.parsers.DocumentBuilderFactory
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowLooper
import org.w3c.dom.Element
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.rpc.LiveGoatCoreClientItemParser
import si.goat.mobile.core.rpc.ScreenRunParser
import si.goat.mobile.core.rpc.ScreenRunTarget
import si.goat.mobile.core.rpc.ScreenStepActivity
import si.goat.mobile.core.rpc.ScreenStepSurface
import si.goat.mobile.core.rpc.TurnItemRichMetadataStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTextAppearance
import si.goat.mobile.designsystem.theme.GoatTextAppearanceStore
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.features.richcontent.math.NativeMathBlock
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ThreadControlOperationsClient
import si.goat.mobile.features.threads.ThreadFeedCheckpoint
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.FileChangeInlineDiffCard
import si.goat.mobile.features.threads.detail.FileChangeInlineDiffExtractor
import si.goat.mobile.features.threads.detail.PendingBodyStyle
import si.goat.mobile.features.threads.detail.PendingNoteStyle
import si.goat.mobile.features.threads.detail.PendingTitleStyle
import si.goat.mobile.features.threads.detail.ThreadAutomationMessageRow
import si.goat.mobile.features.threads.detail.ThreadContentPresentation
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedList
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver
import si.goat.mobile.features.threads.detail.ThreadLiveCommandOutput
import si.goat.mobile.features.threads.detail.ThreadMediaGenCard
import si.goat.mobile.features.threads.detail.ThreadWorkLogMetrics
import si.goat.mobile.features.threads.detail.TurnDiffStat
import si.goat.mobile.features.threads.detail.TurnItemLazyDetailStore
import si.goat.mobile.features.threads.detail.WorkLogOutputLinksAndImages
import si.goat.mobile.features.threads.detail.ThreadRunFoldRow
import si.goat.mobile.features.threads.detail.WorkLogSurfaceIconLoader
import si.goat.mobile.features.threads.detail.withMediaGenRows
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator

/** Android Beta .22 lane A6: table line breaks, text size, running tool rows, step icons and generated media. */
@OptIn(ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta22ToolsMediaTextSizeTablesTest {
    private val env = "env-b22"
    private val app: Application get() = RuntimeEnvironment.getApplication()

    @Before
    fun setUp() = reset()

    @After
    fun tearDown() = reset()

    private fun reset() {
        TurnItemRichMetadataStore.clearForTests()
        TurnItemLazyDetailStore.clearForTests()
        GoatTextAppearanceStore.resetForTests()
    }

    // ---- IA1-05: <br> in table cells ----

    @Test
    fun breakTagsInTableCellsBreakTheLineAndCodeKeepsThem() {
        val table = "| Step<br>name | Code |\n|---|---|\n| one<br>two <BR /> three<br/>**four<br>five** | `a<br>b` c<br>d |\n"
        withScreen({ RichMarkdownDocument(table) }) { screen ->
            val texts = screen.texts()
            assertTrue("$texts", "Step\nname" in texts)
            assertTrue("$texts", "one\ntwo\nthree\nfour\nfive" in texts)
            assertTrue("$texts", "a<br>b c\nd" in texts)
        }
    }

    @Test
    fun breakTagsOutsideTablesStayAsWritten() = withScreen({ RichMarkdownDocument("one<br>two") }) { screen ->
        assertEquals(listOf("one<br>two"), screen.texts())
    }

    // ---- G02, G07, G08, G09: text size ----

    @Test
    fun headingsStayLargerThanProseAtEveryTextSize() {
        for (size in listOf(11, 13, 16, 19, 22)) {
            useTextSize(size)
            withScreen({ RichMarkdownDocument("# One\n\n## Two\n\n### Three\n\n#### Four\n\nBody") }) { screen ->
                val sizes = listOf("One", "Two", "Three", "Four", "Body").map { screen.fontSize(it) }
                assertEquals("text size $size: $sizes", sizes.sortedDescending(), sizes)
                assertEquals("text size $size: $sizes", sizes.size, sizes.distinct().size)
            }
        }
        useTextSize(16)
        withScreen({ RichMarkdownDocument("# One\n\n#### Four") }) { screen ->
            assertEquals("the default size is unchanged", listOf(24f, 16f), listOf(screen.fontSize("One"), screen.fontSize("Four")))
        }
    }

    @Test
    fun workLogRowsAndTurnCardsFollowTheTextSize() {
        val patch = "@@ -1 +1 @@\n-old line\n+new line"
        val sizes = listOf(16, 22).associateWith { size ->
            useTextSize(size)
            var measured = emptyList<Float>()
            val rows = rowsOf(command("c1", ToolCallStatus.SUCCEEDED, "all green"), expanded = true)
            withScreen({
                Column {
                    TurnDiffStat(ThreadFeedCheckpoint("run-1", 2, 6, 1), onOpenTurnDiff = null)
                    ThreadAutomationMessageRow(
                        ThreadFeedItem("a1", ThreadMessageKind.USER, "Automation", "Check the build", "9:41"), "task-1", "Nightly",
                        onCopy = {}, onOpenAutomation = {}, onOpenThreadLink = null, initialExpanded = true,
                    )
                    FileChangeInlineDiffCard(FileChangeInlineDiffExtractor.buildLoadedState(patch, listOf("a.kt"), "a.kt"))
                    Feed(rows)
                }
            }) { screen ->
                measured = listOf("cargo test", "all green", "\u00b1 2 files", "+6", "Nightly", "Open automation", "9:41", "+new line")
                    .map { screen.fontSize(it) }
            }
            measured + listOf(PendingTitleStyle, PendingBodyStyle, PendingNoteStyle, ThreadWorkLogMetrics.LabelStyle).map { it.fontSize.value }
        }
        val normal = sizes.getValue(16)
        assertEquals(listOf(14f, 12f, 12f, 12f, 14f, 12f, 12f, 12f, 18f, 14f, 12f, 14f), normal)
        sizes.getValue(22).zip(normal).forEachIndexed { index, (large, default) ->
            assertTrue("item $index grows from $default, was $large", large > default)
        }
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun displayFormulasFollowTheTextSize() {
        val heights = listOf(16, 22).map { size ->
            useTextSize(size)
            var height = 0f
            withScreen({ Column { NativeMathBlock("x + y") } }) { screen -> height = screen.heightOf("x + y") }
            height
        }
        assertTrue("$heights", heights[1] > heights[0])
    }

    @Test
    fun textAndCodeNeverGoBelowTwelveSp() {
        for (size in listOf(4, 11, 12, 16, 22)) for (code in listOf(null, 8, 11, 12, 18)) {
            val appearance = GoatTextAppearance(textSizePt = size, codeFontPt = code)
            for (style in listOf(appearance.text(TextStyle(fontSize = 10.sp)), appearance.text(TextStyle(fontSize = 12.sp, lineHeight = 17.sp)), appearance.monoStyle)) {
                assertTrue("$size/$code: ${style.fontSize}", style.fontSize.value >= 12f)
            }
        }
    }

    // ---- IA1-10, IA1-11: running browser and desktop steps ----

    @Test
    fun aRunningBrowserStepOpensTheLiveView() {
        val navigator = navigator(GoatRouteName.ThreadBrowserPreview)
        val rows = rowsOf(screenStep("tab", "github.com", "click"))
        withScreen({ Feed(rows) }, navigator) { screen ->
            assertTrue("${screen.texts()}", screen.has("github.com \u00b7 Clicking"))
            screen.click("View live")
        }
        assertEquals(GoatRoute.ThreadBrowserPreview(GoatThreadRef(env, "parent"), surface = RemoteBrowserSurface.BROWSER), navigator.topRoute)
    }

    @Test
    fun aRunningDesktopStepOpensTheDesktop() {
        val navigator = navigator(GoatRouteName.ThreadBrowserPreview)
        withScreen({ Feed(rowsOf(screenStep("app", "Xcode", "type_text"))) }, navigator) { screen -> screen.click("View live") }
        assertEquals(GoatRoute.ThreadBrowserPreview(GoatThreadRef(env, "parent"), surface = RemoteBrowserSurface.DESKTOP), navigator.topRoute)
    }

    @Test
    fun viewLiveNeedsARunningStepAndARegisteredScreen() {
        withScreen({ Feed(rowsOf(screenStep("tab", "github.com", "click"))) }, navigator()) { screen -> assertFalse(screen.has("View live")) }
        val finished = rowsOf(screenStep("tab", "github.com", "click", status = "completed"))
        withScreen({ Feed(finished) }, navigator(GoatRouteName.ThreadBrowserPreview)) { screen -> assertFalse(screen.has("View live")) }
        withScreen({ Feed(rowsOf(command("c1", ToolCallStatus.RUNNING, ""))) }, navigator(GoatRouteName.ThreadBrowserPreview)) { screen ->
            assertFalse(screen.has("View live"))
        }
    }

    @Test
    fun aScreenStepLoadsTheRealIconOfItsSite() {
        val png = png()
        val hash = sha256(png)
        val host = FakeHost(icons = mapOf(hash to png))
        val rows = rowsOf(screenStep("tab", "github.com", "click", status = "completed", iconHash = hash))
        withScreen({ Feed(rows) }, host = host) { screen ->
            screen.settleUntil { host.loadedSources.isNotEmpty() }
            assertEquals(listOf(hash), host.iconRequests)
            assertEquals(listOf("/api/assets/token/surface-icon.png"), host.loadedSources)
        }
    }

    // ---- IA1-12: live command output ----

    @Test
    fun aCollapsedRunningCommandShowsItsThreeNewestLines() {
        val output = "one\ntwo\n\u001b[32mthree\u001b[0m\n\n 10%\r 90%\nfive\n"
        withScreen({ Feed(rowsOf(command("c1", ToolCallStatus.RUNNING, output))) }) { screen ->
            assertTrue("${screen.texts()}", screen.has("three\n 90%\nfive"))
        }
        withScreen({ Feed(rowsOf(command("c1", ToolCallStatus.SUCCEEDED, output))) }) { screen ->
            assertFalse("a finished command stays one line", screen.has("three\n 90%\nfive"))
        }
    }

    @Test
    fun expandedOutputIsCappedAndFollowsNewLines() {
        val rows = mutableStateOf(rowsOf(command("c1", ToolCallStatus.RUNNING, lines(200)), expanded = true))
        withScreen({ Feed(rows.value) }) { screen ->
            val first = screen.outputScroll()
            assertTrue("opens at the newest line", first.max > 0f && first.value == first.max)
            assertTrue("height ${first.heightDp} dp", first.heightDp <= 241f)
            rows.value = rowsOf(command("c1", ToolCallStatus.RUNNING, lines(260)), expanded = true)
            screen.settle()
            val grown = screen.outputScroll()
            assertTrue(grown.max > first.max)
            assertEquals("follows the output", grown.max, grown.value)
        }
    }

    // ---- IA1-13: generated media ----

    @Test
    fun aFinishedImageWithoutAttachmentOrFileLoadsTheItemsMedia() {
        val host = FakeHost(
            turnItem = JSONObject().put(
                "turnItem",
                JSONObject().put("id", "media-1").put("type", "dynamic_tool").put(
                    "output",
                    JSONObject().put("content", JSONArray().put(JSONObject().put("type", "image").put("mimeType", "image/png").put("attachmentId", "timg-1"))),
                ),
            ),
        )
        parseTool(mediaItem())
        val data = TurnItemRichMetadataStore.mediaGenForItem("media-1")!!
        withScreen({ ThreadMediaGenCard(data) }, host = host) { screen ->
            screen.settleUntil { "timg-1" in host.loadedAttachments }
            assertEquals(listOf("$env::parent" to "media-1"), host.turnItemRequests)
            assertTrue("${host.loadedAttachments}", "timg-1" in host.loadedAttachments)
        }
    }

    @Test
    fun aMediaCardSpeaksTheReadersLanguage() {
        parseTool(mediaItem())
        val data = TurnItemRichMetadataStore.mediaGenForItem("media-1")!!.copy(referenceCount = 2, keyframeCount = 1, hasAudio = true, transparentBackground = true)
        withScreen({ InLocale(Locale.KOREA) { ThreadMediaGenCard(data) } }) { screen ->
            for (label in listOf("\uc0dd\uc131\ub41c \uc774\ubbf8\uc9c0", "\ucc38\uc870 2\uac1c", "\ud0a4\ud504\ub808\uc784 1\uac1c", "\uc624\ub514\uc624", "\ud22c\uba85 \ubc30\uacbd")) {
                assertTrue("$label in ${screen.texts()}", screen.has(label))
            }
        }
    }

    // ---- helpers behind the rows ----

    @Test
    fun terminalTextLosesItsEscapeSequences() {
        val esc = "\u001b"
        val cases = mapOf(
            "plain\ttext\n" to "plain\ttext\n",
            "$esc[1;32mok$esc[0m" to "ok",
            "$esc]0;title\u0007body" to "body",
            "$esc]8;;https://x.test$esc\\link$esc]8;;$esc\\" to "link",
            "$esc(Bplain$esc[m" to "plain",
            " 10%\r 20%\r100%\n" to "100%\n",
            "done\r\nnext\r\r\n" to "done\nnext\n",
            "Building\r$esc[K\nok" to "\nok",
            "cut $esc[3" to "cut ",
            "cut $esc" to "cut ",
            "bell\u0007" to "bell",
        )
        for ((raw, plain) in cases) assertEquals(raw, plain, ThreadLiveCommandOutput.plainText(raw))
        assertEquals("c\nd\ne", ThreadLiveCommandOutput.tail("a\nb\nc\n\nd\n  \ne\n"))
        assertEquals("line 9998\nline 9999\nline 10000", ThreadLiveCommandOutput.tail(lines(10_000)))
        assertEquals("", ThreadLiveCommandOutput.tail("\n\n"))
    }

    @Test
    fun screenRunFactsKeepOnlySafeTargets() {
        val hash = "a".repeat(64)
        fun target(kind: String, label: String, icon: String? = null) = JSONObject().put("kind", kind).put("label", label).put("iconHash", icon)
        fun parse(run: JSONObject?, tool: String = "mcp__goat__goat_screen_run", status: String = "running") = ScreenRunParser.parse(
            JSONObject().put("status", status).apply { run?.let { put("outputMeta", JSONObject().put("screenRun", it)) } }, tool,
        )
        val run = JSONObject().put("status", "completed").put("steps", JSONArray().put("open_tab").put("read_page")).put(
            "targets",
            JSONArray().put(target("tab", "github.com", hash).put("tabId", "t1")).put(target("window", "x")).put(target("app", " \n ")).put(target("app", "Xcode", "../secret").put("bundleId", "com.apple.dt.Xcode")),
        )
        val parsed = parse(run)!!
        assertEquals(
            listOf(
                ScreenRunTarget(ScreenStepSurface.BROWSER, "github.com", tabId = "t1", iconHash = hash),
                ScreenRunTarget(ScreenStepSurface.APP, "Xcode", bundleId = "com.apple.dt.Xcode"),
            ),
            parsed.targets,
        )
        assertEquals(ScreenStepSurface.APP, parsed.surface)
        assertEquals(ScreenStepActivity.READING, parsed.activity)
        assertFalse("the run's own status wins", parsed.running)

        val started = parse(null)!!
        assertTrue(started.running && started.targets.isEmpty())
        assertEquals(null, parse(null, tool = "read_file"))
        assertEquals(null, parse(null, tool = "Inspect transcript for goat screen_run"))
        val subject = parse(JSONObject().put("calls", JSONArray().put(JSONObject().put("method", "phone_tap").put("subject", target("phone", "Pixel")))))!!
        assertEquals("Pixel", subject.primaryTarget?.label)
        assertEquals(ScreenStepActivity.TAPPING, subject.activity)
    }

    @Test
    fun aStepThatHasJustStartedNeverShowsTheToolName() {
        val step = parseTool(JSONObject().put("id", "step-1").put("type", "dynamic_tool").put("toolName", "goat_screen_run").put("status", "running"))
        withScreen({ Feed(rowsOf(step)) }, navigator(GoatRouteName.ThreadBrowserPreview)) { screen ->
            assertTrue("${screen.texts()}", screen.has("Run browser step") && screen.has("View live"))
            assertFalse(screen.has("goat_screen_run"))
        }
    }

    @Test
    fun aRunningPhoneStepOpensTheDevicePreview() {
        val navigator = navigator(GoatRouteName.ThreadBrowserPreview, GoatRouteName.ThreadDevicePreview)
        withScreen({ Feed(rowsOf(screenStep("phone", "Pixel", "phone_tap"))) }, navigator) { screen -> screen.click("View live") }
        assertEquals(GoatRoute.ThreadDevicePreview(GoatThreadRef(env, "parent")), navigator.topRoute)
    }

    @Test
    fun iconsAreCheckedSharedAndRetriedAfterAWhile() = runTest {
        val png = png()
        val hash = sha256(png)
        var now = 0L
        val loader = WorkLogSurfaceIconLoader { now }
        val wrong = FakeHost(icons = mapOf(hash to byteArrayOf(1, 2, 3)))
        assertEquals("bytes that do not match the hash are refused", null, loader.load(wrong, env, hash))
        val host = FakeHost(icons = mapOf(hash to png))
        assertEquals("a failure is remembered", null, loader.load(host, env, hash))
        assertTrue(host.iconRequests.isEmpty())
        assertNotNull("another machine is asked on its own", loader.load(host, "other", hash))
        now = 30_000L
        assertNotNull(loader.load(host, env, hash))
        assertEquals("the image is shared by hash", 1, host.iconRequests.size)
    }

    @Test
    fun anImageThatCannotBeLoadedOffersARetry() {
        val host = FakeHost()
        parseTool(mediaItem())
        withScreen({ ThreadMediaGenCard(TurnItemRichMetadataStore.mediaGenForItem("media-1")!!) }, host = host) { screen ->
            assertTrue("${screen.texts()}", screen.has("Preview unavailable"))
            screen.click("Retry")
            assertEquals(2, host.turnItemRequests.size)
        }
    }

    // ---- IC-02, IC-09: images the agent looked at ----

    @Test
    fun anImageTheAgentViewedShowsInTheFeedAndTheOpenedRow() {
        val omitted = JSONObject().put("type", "image_omitted").put("mimeType", "image/png")
            .put("reason", "viewed_image_path_present").put("viewedImagePath", "/work/shots/page.png")
        val host = FakeHost(turnItem = turnItem(JSONObject().put("content", JSONArray().put(omitted))))
        val step = parseTool(viewedImage("view_image").put("toolSummary", "/work/shots/page.png"))
        withScreen({ Feed(withMediaGenRows(settledRows(step, open = false), settledSource(step))) }, host = host) { screen ->
            screen.settleUntil { host.loadedSources.isNotEmpty() }
            assertEquals("the folded turn still shows the image", listOf("/work/shots/page.png"), host.loadedSources)
        }
        val opened = FakeHost(turnItem = turnItem(JSONObject().put("content", JSONArray().put(omitted))))
        TurnItemRichMetadataStore.clearForTests()
        TurnItemLazyDetailStore.clearForTests()
        val rows = rowsOf(parseTool(viewedImage("view_image")), expanded = true)
        withScreen({ Feed(rows) }, host = opened) { screen ->
            screen.settleUntil { opened.loadedSources.isNotEmpty() }
            assertEquals("the opened row shows the image", listOf("/work/shots/page.png"), opened.loadedSources)
        }
    }

    @Test
    fun aReadOfAnImageFileShowsTheFileAndOtherReadsDoNot() {
        fun read(path: String) = parseTool(viewedImage("Read").put("outputOmitted", false).put("input", JSONObject().put("file_path", path)).put("output", "ok"))
        val host = FakeHost()
        val image = read("/work/a%20b.PNG")
        withScreen({ Feed(withMediaGenRows(settledRows(image, open = false), settledSource(image))) }, host = host) { screen ->
            screen.settleUntil { host.loadedSources.isNotEmpty() }
            assertEquals(listOf("/work/a%20b.PNG"), host.loadedSources)
        }
        TurnItemRichMetadataStore.clearForTests()
        val text = read("/work/notes.md")
        assertEquals(0, withMediaGenRows(settledRows(text, open = false), settledSource(text)).count { it is ThreadFeedRow.WorkRow })
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun toolScreenshotsAreNeverCropped() {
        val host = FakeHost(attachment = png(90, 200))
        fun aspects(prefix: String): List<Float> {
            val shots = (0..1).map { ComposerAttachment("$prefix$it", "$prefix$it.png", AttachmentKind.IMAGE, "", mimeType = "image/png") }
            var seen = emptyList<Float>()
            withScreen({ Column { WorkLogOutputLinksAndImages(shots, emptyList()) } }, host = host) { screen ->
                val names = shots.map { "Open ${it.name}" }
                screen.settleUntil { names.all { screen.count(it) == 1 } }
                seen = names.map(screen::aspectOf)
            }
            return seen
        }
        for (aspect in aspects("tool-image-")) assertEquals(90f / 200f, aspect, 0.02f)
        for (aspect in aspects("screen-")) assertTrue("a screen step keeps its small tiles, was $aspect", aspect > 0.6f)
    }

    // ---- strings ----

    @Test
    fun everyStringOfThisLaneExistsInAllNineLocales() {
        val res = listOf(File("src/main/res"), File("app/src/main/res")).first { it.isDirectory }
        val base = strings(File(res, "values/strings_beta22_tools_media.xml"))
        assertTrue(base.isNotEmpty() && base.keys.all { it.startsWith("b22_tools_") })
        val format = Regex("%\\d\\\$[sd]")
        for (locale in listOf("de", "es", "fr", "ja", "ko", "pt-rBR", "ru", "zh")) {
            val translated = strings(File(res, "values-$locale/strings_beta22_tools_media.xml"))
            assertEquals(locale, base.keys, translated.keys)
            for ((key, value) in translated) {
                assertTrue("$locale/$key", value.isNotBlank())
                assertEquals("$locale/$key", format.findAll(base.getValue(key)).map { it.value }.toList().sorted(), format.findAll(value).map { it.value }.toList().sorted())
            }
        }
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(sdk = [34], qualifiers = "w411dp-h900dp-xxhdpi")
    fun rowLabelsUseTheFreeSpaceBeforeTheyAreCut() {
        useTextSize(22)
        val fold = "Worked for 1h 12m 34s"
        withScreen({
            Column {
                ThreadRunFoldRow(label = fold, expanded = false, lineCounts = null, onToggle = {})
                Feed(rowsOf(screenStep("tab", "github.com", "click")))
            }
        }, navigator(GoatRouteName.ThreadBrowserPreview)) { screen ->
            assertTrue(screen.has("View live"))
            for (label in listOf(fold, screen.texts().first { it.startsWith("github.com") })) {
                assertFalse("$label is cut", screen.textLayout(label).isLineEllipsized(0))
            }
        }
    }

    // ---- fixtures ----

    private fun useTextSize(size: Int) {
        GoatTextAppearanceStore.attach(app)
        GoatTextAppearanceStore.publish(app) { GoatTextAppearance(textSizePt = size) }
    }

    private fun lines(count: Int) = (1..count).joinToString("\n") { "line $it" }

    private fun strings(file: File): Map<String, String> {
        val nodes = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(file).getElementsByTagName("string")
        return (0 until nodes.length).associate { (nodes.item(it) as Element).getAttribute("name") to nodes.item(it).textContent }
    }

    private fun command(id: String, status: ToolCallStatus, output: String) = ThreadFeedItem(
        id, ThreadMessageKind.TOOL, "Command", "", "now", runId = "run-1", createdAtEpochMs = 2_000,
        toolCall = ToolCallPayload("shell", "cargo test --all", "cargo test", output, status, "", itemType = "command_execution"),
    )

    private fun screenStep(kind: String, label: String, method: String, status: String = "running", iconHash: String? = null): ThreadFeedItem {
        val target = JSONObject().put("kind", kind).put("label", label).apply { iconHash?.let { put("iconHash", it) } }
        val run = JSONObject().put("status", status).put("targets", JSONArray().put(target))
            .put("calls", JSONArray().put(JSONObject().put("method", method).put("verb", method).put("outcome", "confirmed").put("durationMs", 5)))
        return parseTool(
            JSONObject().put("id", "step-1").put("type", "dynamic_tool").put("toolName", "goat_screen_run").put("status", status)
                .put("outputMeta", JSONObject().put("screenRun", run)),
        )
    }

    private fun mediaItem() = JSONObject().put("id", "media-1").put("type", "dynamic_tool").put("toolName", "generate_image")
        .put("status", "completed").put("outputOmitted", true)

    private fun parseTool(item: JSONObject): ThreadFeedItem = LiveGoatCoreClientItemParser.parseCompletedTurnItem(
        item = item, seq = 5L, index = 0, timestampLabel = "now", runId = "run-1", tsMs = 2_000L,
        hostRequestIdByItemId = emptyMap(), runStartMsById = emptyMap(),
    )!!

    private fun rowsOf(item: ThreadFeedItem, expanded: Boolean = false): List<ThreadFeedRow> {
        val running = item.toolCall?.status == ToolCallStatus.RUNNING
        val prompt = ThreadFeedItem("prompt", ThreadMessageKind.USER, "You", "Go", "now", runId = "run-1", createdAtEpochMs = 1_000)
        val rows = ThreadFeedPresenter.rows(ThreadFeedSourceResolver.resolve(null, listOf(item, prompt), running), ThreadFeedDisclosure(folds = setOf("run-1")))
        return rows.filterIsInstance<ThreadFeedRow.WorkRow>().map { it.copy(expanded = expanded) }.also { assertEquals(1, it.size) }
    }

    private fun viewedImage(tool: String) = JSONObject().put("id", "view-1").put("type", "dynamic_tool").put("toolName", tool)
        .put("status", "completed").put("outputOmitted", true)

    private fun turnItem(output: JSONObject) = JSONObject().put(
        "turnItem", JSONObject().put("id", "item").put("type", "dynamic_tool").put("output", output),
    )

    private fun settledSource(item: ThreadFeedItem) = ThreadFeedSourceResolver.resolve(
        null,
        listOf(
            ThreadFeedItem("answer", ThreadMessageKind.ASSISTANT, "Assistant", "Done.", "now", runId = "run-1", createdAtEpochMs = 3_000), item,
            ThreadFeedItem("prompt", ThreadMessageKind.USER, "You", "Go", "now", runId = "run-1", createdAtEpochMs = 1_000),
        ),
        false,
    )

    private fun settledRows(item: ThreadFeedItem, open: Boolean) =
        ThreadFeedPresenter.rows(settledSource(item), ThreadFeedDisclosure(folds = if (open) setOf("run-1") else emptySet()))

    private fun png(width: Int = 16, height: Int = 16): ByteArray = ByteArrayOutputStream().also { out ->
        Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888).compress(Bitmap.CompressFormat.PNG, 100, out)
    }.toByteArray()

    private fun sha256(bytes: ByteArray) = MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

    private fun navigator(vararg routes: GoatRouteName) = GoatNavigator(
        GoatNavigationState(),
        GoatDestinationRegistry().apply { routes.forEach { register(it) {} } },
    )

    @Composable
    private fun InLocale(locale: Locale, content: @Composable () -> Unit) {
        val configuration = Configuration(LocalConfiguration.current).apply { setLocale(locale) }
        CompositionLocalProvider(
            LocalContext provides LocalContext.current.createConfigurationContext(configuration),
            LocalConfiguration provides configuration,
            content = content,
        )
    }

    @Composable
    private fun Feed(rows: List<ThreadFeedRow>) = ThreadFeedList(
        rows = rows, presentation = ThreadContentPresentation.Ready, listState = rememberLazyListState(),
        streamingState = mutableStateOf(""), hasFloatingChips = false,
        actions = ThreadFeedActions(
            onToggleRunFold = {}, onToggleWorkGroup = {}, onToggleWorkRow = { _, _ -> }, onCopy = {}, onRetryLoad = null,
            onRetryPending = {}, onCancelPending = {}, onEditPending = {}, onFork = null, onOpenThread = null,
        ),
    )

    private class FakeHost(
        private val icons: Map<String, ByteArray> = emptyMap(),
        private val turnItem: JSONObject? = null,
        private val attachment: ByteArray? = null,
    ) : GoatRichContentHost, LiveViewHostRpc, ThreadControlOperationsClient by unusedOperations() {
        val iconRequests = mutableListOf<String>()
        val loadedSources = mutableListOf<String>()
        val loadedAttachments = mutableListOf<String>()
        val turnItemRequests = mutableListOf<Pair<String, String>>()

        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> {
            assertEquals("surface_icon_url", method)
            iconRequests += params.getString("iconHash")
            return CoreValueResult.Success("""{"assetUrl":{"relativeUrl":"/api/assets/token/surface-icon.png","expiresAt":1}}""")
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

        override suspend fun loadThreadImage(environmentId: String, threadId: String?, source: String): HostCallResult<HostMediaPayload> {
            loadedSources += source
            val bytes = icons.values.firstOrNull() ?: return GoatRichContentHost.notAttached()
            return HostCallResult.Success(HostMediaPayload("icon.png", "image/png", bytes))
        }

        override suspend fun loadThreadAttachment(environmentId: String, threadId: String?, attachmentId: String): HostCallResult<HostMediaPayload> {
            loadedAttachments += attachmentId
            val bytes = attachment ?: return GoatRichContentHost.notAttached()
            return HostCallResult.Success(HostMediaPayload(attachmentId, "image/png", bytes))
        }

        override suspend fun getTurnItem(threadId: String, itemId: String, runId: String?): CoreValueResult<JSONObject> {
            turnItemRequests += threadId to itemId
            return turnItem?.let { CoreValueResult.Success(it) } ?: CoreValueResult.Failure("offline")
        }

        private companion object {
            fun unusedOperations() = Proxy.newProxyInstance(
                ThreadControlOperationsClient::class.java.classLoader, arrayOf(ThreadControlOperationsClient::class.java),
            ) { _, method, _ -> error("unexpected ${method.name}") } as ThreadControlOperationsClient
        }
    }

    private fun withScreen(
        content: @Composable () -> Unit,
        navigator: GoatNavigator = navigator(),
        host: GoatRichContentHost = FakeHost(),
        block: (Screen) -> Unit,
    ) {
        val screen = Screen {
            GoatNativeTheme(darkTheme = false) {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    ProvideRichContent(RichContentScope(host, env, "parent", "Mac")) { content() }
                }
            }
        }
        try {
            screen.settle()
            block(screen)
        } finally {
            screen.close()
        }
    }

    private class OutputScroll(val value: Float, val max: Float, val heightDp: Float)

    /** Owns its frame clock: Compose's shared one goes stale when many Robolectric classes run in one JVM. */
    private class Screen(content: @Composable () -> Unit) {
        private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val activity = controller.get()
        private val frameClock = BroadcastFrameClock()
        private val job = Job()
        private val scope = CoroutineScope(job + Dispatchers.Unconfined + frameClock)
        private val recomposer = Recomposer(scope.coroutineContext)
        private var frameNanos = 0L

        init {
            scope.launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
            activity.setContentView(
                ComposeView(activity).apply {
                    setParentCompositionContext(recomposer)
                    setContent(content)
                },
            )
        }

        fun settle() = repeat(8) {
            Snapshot.sendApplyNotifications()
            frameNanos += 16_000_000L
            frameClock.sendFrame(frameNanos)
            ShadowLooper.idleMainLooper()
            nodes()
        }

        /** Bounded: work on a background dispatcher finishes between frames. */
        fun settleUntil(done: () -> Boolean) {
            val deadline = System.nanoTime() + 10_000_000_000L
            while (!done() && System.nanoTime() < deadline) {
                settle()
                Thread.yield()
            }
            settle()
        }

        fun close() {
            recomposer.cancel()
            job.cancel()
            controller.pause().stop().destroy()
        }

        private fun nodes(): List<SemanticsNode> {
            val owners = mutableListOf<ViewRootForTest>()
            fun walk(view: View) {
                if (view is ViewRootForTest) owners += view
                if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
            walk(activity.window.decorView)
            return owners.flatMap { owner ->
                owner.measureAndLayoutForTest()
                owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
            }
        }

        private fun SemanticsNode.shows(label: String) =
            config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == label } ||
                config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it == label }

        private fun find(label: String) = nodes().firstOrNull { it.shows(label) }

        fun has(label: String) = find(label) != null

        fun count(label: String) = nodes().count { it.shows(label) }

        fun aspectOf(label: String): Float = find(label)!!.boundsInRoot.let { it.width / it.height }

        fun texts(): List<String> = nodes().flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }

        fun fontSize(label: String): Float = textLayout(label).layoutInput.style.fontSize.value

        fun textLayout(label: String): TextLayoutResult {
            val node = nodes().firstOrNull { node -> node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == label } }
            assertNotNull("No text $label in ${texts()}", node)
            val results = mutableListOf<TextLayoutResult>()
            node!!.config[SemanticsActions.GetTextLayoutResult].action!!.invoke(results)
            return results.single()
        }

        fun heightOf(tex: String): Float = nodes().single { node ->
            node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { tex in it }
        }.boundsInRoot.height

        /** The scroll area around the command output, not the feed's own list. */
        fun outputScroll(): OutputScroll {
            val node = nodes().first { it.config.getOrNull(SemanticsProperties.Text).orEmpty().any { text -> "line 199" in text.text } }
            val area = generateSequence(node) { it.parent }.first { it.config.getOrNull(SemanticsProperties.VerticalScrollAxisRange) != null }
            val range = area.config[SemanticsProperties.VerticalScrollAxisRange]
            return OutputScroll(range.value(), range.maxValue(), area.boundsInRoot.height / activity.resources.displayMetrics.density)
        }

        fun click(label: String) {
            val node = find(label)
            assertNotNull("No node labelled $label in ${texts()}", node)
            val target = generateSequence(node) { it.parent }.firstOrNull { it.config.getOrNull(SemanticsActions.OnClick) != null }
            assertNotNull("$label is not clickable", target)
            target!!.config[SemanticsActions.OnClick].action?.invoke()
            settle()
        }
    }
}
