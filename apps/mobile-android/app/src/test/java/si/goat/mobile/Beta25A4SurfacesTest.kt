package si.goat.mobile

import android.content.Context
import android.content.res.Configuration
import android.os.Handler
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.Text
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
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.time.Duration
import java.util.Locale
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactKeyValueStore
import si.goat.mobile.core.media.ArtifactListRead
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.ArtifactText
import si.goat.mobile.core.media.ArtifactVersionRecord
import si.goat.mobile.core.media.ArtifactWrite
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTextAppearance
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.LocalGoatTextAppearance
import si.goat.mobile.features.artifacts.ArtifactCacheEpochStore
import si.goat.mobile.features.artifacts.ArtifactDraftProblem
import si.goat.mobile.features.artifacts.ArtifactDrafts
import si.goat.mobile.features.artifacts.ArtifactInvalidationEvent
import si.goat.mobile.features.artifacts.ArtifactParityHost
import si.goat.mobile.features.artifacts.ArtifactSavedToWorkspace
import si.goat.mobile.features.artifacts.ArtifactTextState
import si.goat.mobile.features.artifacts.ArtifactsController
import si.goat.mobile.features.artifacts.ResourcesArtifactStrings
import si.goat.mobile.features.artifacts.RustWave2ArtifactsAdapter
import si.goat.mobile.features.artifacts.SavableVisualCard
import si.goat.mobile.features.artifacts.SavableVisualKind
import si.goat.mobile.features.artifacts.SavedVisuals
import si.goat.mobile.features.artifacts.artifactTitleFor
import si.goat.mobile.features.artifacts.artifactVisualHtml
import si.goat.mobile.features.artifacts.canEditText
import si.goat.mobile.features.artifacts.createArtifactCache
import si.goat.mobile.features.artifacts.discardDraft
import si.goat.mobile.features.artifacts.keepDraftText
import si.goat.mobile.features.artifacts.leaveEdit
import si.goat.mobile.features.artifacts.resumeDraft
import si.goat.mobile.features.artifacts.saveDraft
import si.goat.mobile.features.artifacts.setDraftText
import si.goat.mobile.features.artifacts.standaloneVisualHtml
import si.goat.mobile.features.artifacts.startEdit
import si.goat.mobile.features.artifacts.useLatestText
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.terminal.TerminalStrings
import si.goat.mobile.features.devtools.terminal.openableLink
import si.goat.mobile.features.devtools.terminal.terminalLinkRoute
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.liveview.overlay.liveWave11FServices
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserClient
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserController
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserInput
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserKey
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserLiveAccess
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserOpenResult
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.code.HighlightedCodeBlock
import si.goat.mobile.features.richcontent.livehtml.createGoatVizThemePayload
import si.goat.mobile.features.richcontent.livehtml.mobileHtmlRenderTheme
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.terminal.TerminalTap

/** Beta .25, lane A4: artifacts, the browser's keys and tabs, terminal links and copy, and code wrapping. */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class Beta25A4SurfacesTest {
    private val context: Context get() = ApplicationProvider.getApplicationContext()
    private var ui: Ui? = null

    @After
    fun tearDown() {
        ui?.close()
        ArtifactCacheEpochStore.resetForTesting()
        ArtifactDrafts.clearForTests()
        SavedVisuals.clearForTests()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
    }

    // ---- RP-02: editing text ----

    @Test
    fun anEditIsSavedAgainstTheVersionItBeganFrom() = editing { host, controller ->
        controller.startEdit()
        controller.setDraftText("mine")
        // Somebody else saves while the person types. The viewer learns of version 2, the draft does not move.
        host.save("theirs")
        controller.applyLiveInvalidation(ArtifactInvalidationEvent("env-1", host.record(), deleted = false, epoch = 1L))
        assertEquals(2, controller.uiState.value.viewer?.artifact?.latestVersion)
        controller.saveDraft(connected = true)

        assertEquals(listOf(1 to "mine"), host.updates)
        assertEquals("nothing was overwritten", listOf("first", "theirs"), host.texts)
        val draft = checkNotNull(controller.uiState.value.draft)
        assertEquals(ArtifactDraftProblem.CONFLICT, draft.problem)
        assertEquals("mine", draft.text)
        assertEquals("theirs", draft.latest?.text)
        assertFalse("the person chooses first", draft.canSave)

        controller.keepDraftText()
        controller.saveDraft(connected = true)
        assertEquals(listOf("first", "theirs", "mine"), host.texts)
        assertNull(controller.uiState.value.draft)
        assertEquals("mine", (controller.uiState.value.viewer?.text as ArtifactTextState.Ready).text)
        assertEquals(3, controller.uiState.value.viewer?.version)
    }

    @Test
    fun theLatestTextCanReplaceTheDraft() = editing { host, controller ->
        controller.startEdit()
        controller.setDraftText("mine")
        host.save("theirs")
        controller.saveDraft(connected = true)
        controller.useLatestText()
        val draft = checkNotNull(controller.uiState.value.draft)
        assertEquals("theirs" to 2, draft.text to draft.baseVersion)
        assertFalse(draft.changed)
    }

    @Test
    fun aSaveWhoseAnswerWasLostIsNotAConflict() = editing { host, controller ->
        controller.startEdit()
        controller.setDraftText("mine")
        host.loseNextAnswer = true
        controller.saveDraft(connected = true)
        assertEquals(ArtifactDraftProblem.SAVE_FAILED, controller.uiState.value.draft?.problem)
        controller.saveDraft(connected = true)
        assertNull(controller.uiState.value.draft)
        assertEquals("saved once", listOf("first", "mine"), host.texts)
    }

    @Test
    fun changedTextIsOnlyDroppedAfterAsking() = editing { host, controller ->
        controller.startEdit()
        controller.leaveEdit()
        assertNull("nothing to lose", controller.uiState.value.draft)
        controller.startEdit()
        controller.setDraftText("mine")
        controller.leaveEdit()
        assertTrue(controller.uiState.value.draft?.confirmDiscard == true)
        controller.discardDraft()
        assertNull(controller.uiState.value.draft)
        assertEquals(listOf("first"), host.texts)
    }

    @Test
    fun leavingTheScreenKeepsTheText() = editing { host, controller ->
        controller.startEdit()
        controller.setDraftText("mine")
        controller.dispose()
        // Another screen replaced the viewer. Opening the artifact again makes a new one.
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val again = ArtifactsController(
            host = host, environmentId = "env-1", cache = createArtifactCache(MemoryKv(), "env-1"), scope = backgroundScope,
            strings = ResourcesArtifactStrings(context.resources), dispatcher = dispatcher, hasInitialArtifact = true, ioDispatcher = dispatcher,
        ).apply { resumeDraft("art_1") }
        again.openArtifact(host.record(), connected = true)
        assertEquals("mine", again.uiState.value.draft?.text)
        again.saveDraft(connected = true)
        assertEquals(listOf("first", "mine"), host.texts)
        assertNull("saved text is not offered again", ArtifactDrafts.resume("env-1", "art_1"))
        assertNull("another computer's artifact is another one", ArtifactDrafts.resume("env-2", "art_1"))
    }

    @Test
    fun aDeletedArtifactLeavesTheTextToCopy() = editing { host, controller ->
        controller.startEdit()
        controller.setDraftText("mine")
        controller.applyLiveInvalidation(ArtifactInvalidationEvent("env-1", host.record(), deleted = true, epoch = 1L))
        assertNull(controller.uiState.value.draft)
        assertEquals("mine", ArtifactDrafts.goneText("env-1", "art_1"))
        assertNull(ArtifactDrafts.resume("env-1", "art_1"))
    }

    @Test
    fun aDeletionFoundWhileSavingLeavesTheTextToCopy() = editing { host, controller ->
        controller.startEdit()
        controller.setDraftText("mine")
        host.updateFailure = "artifact_not_found"
        controller.saveDraft(connected = true)
        assertEquals("mine", ArtifactDrafts.goneText("env-1", "art_1"))
    }

    @Test
    fun onlyTheNewestTextWithinTheLimitCanBeSaved() = editing { host, controller ->
        controller.startEdit()
        controller.setDraftText("한".repeat(400_000))
        controller.saveDraft(connected = true)
        assertEquals(ArtifactDraftProblem.TOO_LARGE, controller.uiState.value.draft?.problem)
        assertEquals(emptyList<Pair<Int, String>>(), host.updates)
        controller.discardDraft()
        host.save("second")
        controller.openArtifact(host.record(), connected = true, initialVersion = 1, forceInitialVersion = true)
        assertFalse("an older version is restored, not edited", controller.canEditText(controller.uiState.value))
    }

    @Test
    fun anOwnersPhoneMayCreateAndPromote() {
        for (type in listOf("artifact_create", "artifact_promote", "artifact_update")) {
            val frame = """{"type":"$type","reqId":"r","clientRequestId":"c"}"""
            assertTrue(type, RustWave2ArtifactsAdapter.validateWireFrame(frame, phoneOnly = true).phoneAllowed)
        }
    }

    // ---- RP-02: Save as artifact ----

    @Test
    fun aVisualIsSavedOnceAndThenOpens() {
        val host = Host()
        val shown = render(host) { VisualCard(SavableVisualKind.HTML, "<b>Hi</b>", "Greeting") }
        shown.click("Save as artifact")
        shown.await("the saved state") { shown.has("Open artifact") }
        val saved = host.created.single()
        assertEquals(listOf("env-1", "Greeting", "html", "thr-1"), listOf(saved.environmentId, saved.title, saved.kind, saved.threadId))
        assertTrue(saved.text.startsWith("<!doctype html>"))
        assertEquals("the phone shows the visual again without a second frame", "<b>Hi</b>", artifactVisualHtml("html", saved.text))
        val again = render(host) { VisualCard(SavableVisualKind.HTML, "<b>Hi</b>", "Greeting") }
        assertFalse("scrolling back does not offer it again", again.has("Save as artifact"))
    }

    @Test
    fun aFailedSaveSaysWhyAndCanBeRepeated() {
        val host = Host().apply { refusal = "Storage is full." }
        val shown = render(host) { VisualCard(SavableVisualKind.CHART, CHART, null) }
        shown.click("Save as artifact")
        shown.await("the reason") { shown.has("Storage is full.") }
        host.refusal = null
        shown.click("Save as artifact")
        shown.await("the saved state") { shown.has("Open artifact") }
        assertEquals(listOf("chart_json" to CHART), host.created.map { it.kind to it.text })
    }

    @Test
    fun aRepeatedSaveFindsWhatTheFirstOneWrote() {
        val host = Host().apply { loseNextAnswer = true }
        val shown = render(host) { VisualCard(SavableVisualKind.HTML, "<b>once</b>", "Once") }
        shown.click("Save as artifact")
        shown.await("the failure") { shown.has("Could not save the artifact.") }
        shown.click("Save as artifact")
        shown.await("the saved state") { shown.has("Open artifact") }
        assertEquals("no second copy", 1, host.created.size)
    }

    @Test
    fun theActionStaysAwayWhereItCannotWork() {
        val host = Host()
        assertFalse("still being written", render(host) { VisualCard(SavableVisualKind.HTML, "<i>1</i>", null, isFinal = false) }.has("Save as artifact"))
        assertFalse("not a chart", render(host) { VisualCard(SavableVisualKind.CHART, "{}", null) }.has("Save as artifact"))
        assertFalse("view only", render(host, canOperate = false) { VisualCard(SavableVisualKind.HTML, "<i>2</i>", null) }.has("Save as artifact"))
        assertFalse("inside the artifact viewer", render(host, threadId = null) { VisualCard(SavableVisualKind.HTML, "<i>3</i>", null) }.has("Save as artifact"))
    }

    @Test
    fun aSavedVisualIsAPageOfItsOwn() {
        val theme = createGoatVizThemePayload(mobileHtmlRenderTheme(GoatTokens.LightColors))
        val plain = standaloneVisualHtml("<p>1</p>", "A <b> & c", theme) { error("no chart library needed") }
        assertTrue("<title>A &lt;b&gt; &amp; c</title>" in plain)
        assertTrue("Content-Security-Policy" in plain)
        val chart = "<canvas id=\"c\"></canvas><script>new Chart(document.getElementById('c'),{})</script>"
        val withLibrary = standaloneVisualHtml(chart, "Chart", theme) { "/*library*/" }
        assertTrue("/*library*/" in withLibrary)
        assertEquals(chart, artifactVisualHtml("html", withLibrary))
        val web = "<!doctype html><html><head></head><body><div id=\"goat-viz-root\"></div>" +
            "<script>(function(){var p={\"html\":\"\\u003cb\\u003eWeb\\u003c/b\\u003e\",\"isFinal\":true,\"seq\":1};function go(){}go();})();</script></body></html>"
        assertEquals("<b>Web</b>", artifactVisualHtml("html", web))
        assertEquals("an ordinary page is untouched", "<html><body>x</body></html>", artifactVisualHtml("html", "<html><body>x</body></html>"))
        assertEquals("Visual", artifactTitleFor(" \u0007 ", "Visual"))
        assertEquals(200, artifactTitleFor("😀".repeat(300), "Visual").let { it.codePointCount(0, it.length) })
    }

    // ---- BT-07 and BT-08: the browser ----

    @Test
    fun keysFollowTheTextTypedBeforeThem() = browser { page, vm ->
        vm.updateTextDraft("goat")
        vm.pressKey(RemoteBrowserKey.ENTER)
        vm.pressKey(RemoteBrowserKey.ARROW_DOWN)
        assertEquals(listOf("text goat", "key ENTER", "key ARROW_DOWN"), page.calls)
        assertEquals("", vm.uiState.value.textDraft)
        page.failure = "Control was lost."
        vm.updateTextDraft("kept")
        vm.pressKey(RemoteBrowserKey.TAB)
        assertEquals("unsent text stays", "kept", vm.uiState.value.textDraft)
    }

    @Test
    fun withoutControlNoKeyIsSent() = browser { page, vm ->
        vm.onControlState(vm.uiState.value.control.copy(controller = RemoteBrowserController.NONE, canOperate = false))
        vm.pressKey(RemoteBrowserKey.ENTER)
        assertEquals(emptyList<String>(), page.calls)
    }

    @Test
    fun aNewTabLeavesTheOpenOneAlone() = browser { page, vm ->
        vm.requestNewTab()
        assertTrue(vm.uiState.value.askingForNewTab)
        vm.updatePageAddress("example.com")
        vm.openPage()
        assertEquals(1, page.calls.size)
        assertTrue(page.calls.single(), page.calls.single().startsWith("new tab https://example.com"))
        assertFalse(vm.uiState.value.askingForNewTab)
    }

    @Test
    fun aThreadWithoutTabsOffersToOpenAPage() = browser(tabId = null) { page, vm ->
        vm.onTabs(emptyList(), ownersReady = true)
        assertTrue(vm.uiState.value.showsOpenPageForm)
        vm.updatePageAddress("javascript:alert(1)")
        vm.openPage()
        assertTrue(vm.uiState.value.pageError != null)
        assertEquals(emptyList<String>(), page.calls)
        vm.updatePageAddress("goat.si")
        vm.openPage()
        assertTrue(page.calls.single().startsWith("new tab https://goat.si"))
        vm.setCapabilities(phoneMayOperate = false, hostAdvertisesControl = true, hostAdvertisesStop = true)
        assertFalse(vm.uiState.value.showsOpenPageForm)
    }

    /** The answer of the host to a page that opened. */
    private class Rpc(private val base: GoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base, LiveViewHostRpc {
        val sent = mutableListOf<Pair<String, JSONObject>>()
        override val liveViewDispatcher: CoroutineDispatcher = Dispatchers.Unconfined
        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> {
            sent += method to JSONObject(params.toString())
            val control = JSONObject().put("controller", "none").put("canOperate", false).put("generation", 1L).put("tabId", "tab-9")
            return CoreValueResult.Success(JSONObject().put("openedTabId", "tab-9").put("liveViewControl", control).toString())
        }
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    }

    @Test
    fun keysAndNewTabsHaveTheHostsShape() = runTest {
        val rpc = Rpc()
        val page = checkNotNull(liveWave11FServices(rpc).remoteBrowserSource).client
        page.pressKey("hub-1::goat2-remote:peer:thr-9", RemoteBrowserSurface.DESKTOP, null, 3L, RemoteBrowserKey.ENTER)
        assertEquals(listOf("live_view_input", "live_view_input"), rpc.sent.map { it.first })
        assertEquals(listOf("down", "up"), rpc.sent.map { it.second.getJSONObject("event").getString("action") })
        val event = rpc.sent.first().second.getJSONObject("event")
        assertEquals(listOf("key", "Enter", "Enter", 13, 0), listOf("type", "key", "code", "keyCode", "modifiers").map(event::get))
        assertEquals("desktop", rpc.sent.first().second.getString("surface"))
        assertEquals("peer", rpc.sent.first().second.getJSONObject("machine").getString("nodeId"))

        rpc.sent.clear()
        assertEquals("tab-9", page.openNewTab("hub-1::thr-9", "https://goat.si").openedTabId)
        val (method, params) = rpc.sent.single()
        assertEquals("live_view_navigate", method)
        assertTrue(params.getBoolean("openNewTab"))
        assertFalse("no tab is named, so none is replaced", params.has("tabId"))
    }

    // ---- D4-NEW-18 and A-23: terminal links ----

    @Test
    fun terminalLinksOpenWhereTheyBelong() {
        fun project(environmentId: String, id: String, key: String?) =
            NewTaskProject(environmentId = environmentId, id = id, title = id, workspaceRoot = "/work/$id", repositoryKey = key)
        val catalog = NewTaskCatalog(
            attached = true,
            projects = listOf(project("mini", "p1", "github.com/goat-si/goat"), project("studio", "p2", "github.com/goat-si/goat"), project("studio", "p3", "gitlab.com/a/b/c")),
        )
        fun route(url: String) = terminalLinkRoute(url, catalog, "studio")
        assertEquals(GoatRoute.PullRequest("studio", "p2", "goat-si/goat", 7062, "github.com", "https://github.com/goat-si/goat/pull/7062/files#diff"), route("https://github.com/goat-si/goat/pull/7062/files#diff"))
        assertEquals(GoatRoute.IssueDetail("studio", "p2", "github.com", "Goat-si/goat", 12), route("https://www.GitHub.com/Goat-si/goat/issues/12"))
        assertEquals(GoatRoute.PullRequest("studio", "p3", "a/b/c", 4, "gitlab.com", "https://gitlab.com/a/b/c/-/merge_requests/4"), route("https://gitlab.com/a/b/c/-/merge_requests/4"))
        assertEquals("another computer has it", "mini", (terminalLinkRoute("https://github.com/goat-si/goat/pull/1", catalog, "laptop") as GoatRoute.PullRequest).environmentId)
        for (other in listOf("https://github.com/else/where/pull/1", "https://github.com/goat-si/goat/pulls", "https://github.com/goat-si/goat/pull/0", "https://github.com@evil.example/goat-si/goat/pull/1", "https://goat.si")) {
            assertNull(other, route(other))
        }
    }

    @Test
    fun anAttachedAddressThatIsNotOnScreenIsShownFirst() {
        val attached = TerminalTap("see PR 7", 5, "https://goat.si/7").openableLink()
        assertEquals("https://goat.si/7" to true, attached?.let { it.url to it.hidden })
        val written = TerminalTap("see https://goat.si/7.", 8, null).openableLink()
        assertEquals("https://goat.si/7" to false, written?.let { it.url to it.hidden })
        assertNull(TerminalTap("notes", 1, "file:///etc/passwd").openableLink())
        assertNull(TerminalTap("notes", 1, "javascript:alert(1)").openableLink())
    }

    // ---- D4-NEW-22: every language ----

    @Test
    fun everyLanguageHasEveryString() {
        val res = listOf("src/main/res", "app/src/main/res", "apps/mobile-android/app/src/main/res").map(::File).first { it.isDirectory }
        fun strings(dir: String) = Regex("""<string name="([^"]+)">([^<]*)</string>""").findAll(File(res, "$dir/strings_b25_a4.xml").readText())
            .associate { it.groupValues[1] to it.groupValues[2] }
        fun slots(text: String) = Regex("""%\d\$[sd]""").findAll(text).map { it.value }.sorted().toList()
        val english = strings("values")
        assertTrue(english.size > 100)
        for (locale in listOf("de", "es", "fr", "ja", "ko", "pt-rBR", "ru", "zh")) {
            val translated = strings("values-$locale")
            assertEquals(locale, english.keys, translated.keys)
            for ((name, text) in english) assertEquals("$locale $name", slots(text), slots(translated.getValue(name)))
        }
        // The terminal's own source has no copy left that only exists in English.
        val source = File(res, "../java/si/goat/mobile/features/devtools/terminal")
        val slot = Regex("""\b(?:Text\(|text = |title = |subtitle = |contentDescription = |stateDescription = )"([^"$]*[A-Za-z]{3}[^"]*)"""")
        val left = source.listFiles().orEmpty().flatMap { file -> slot.findAll(file.readText()).map { "${file.name}: ${it.groupValues[1]}" } }
        assertEquals(emptyList<String>(), left)
    }

    @Test
    fun messagesFollowTheLanguageOfTheScreen() {
        val english = TerminalStrings.reconnected("zsh")
        val korean = context.createConfigurationContext(Configuration(context.resources.configuration).apply { setLocale(Locale.KOREAN) })
        try {
            TerminalStrings.bind(korean.resources)
            assertEquals("zsh 터미널에 다시 연결했어요.", TerminalStrings.reconnected("zsh"))
            assertEquals("CLI TUI를 열려면 스레드를 열어 주세요.", TerminalStrings.tuiNeedsThread)
        } finally {
            TerminalStrings.bind(context.resources)
        }
        assertEquals(english, TerminalStrings.reconnected("zsh"))
    }

    // ---- AS-07: code wrapping ----

    @Test
    fun aCodeBlockStartsAsTheSettingSays() {
        fun block(wordBreak: Boolean) = render(Host()) {
            CompositionLocalProvider(LocalGoatTextAppearance provides GoatTextAppearance(codeWordBreak = wordBreak)) {
                HighlightedCodeBlock(code = "val x = 1", language = "kotlin")
            }
        }
        val plain = block(wordBreak = false)
        assertTrue(plain.has("Wrap lines"))
        val wrapping = block(wordBreak = true)
        assertTrue(wrapping.has("Disable line wrap"))
        wrapping.click("Disable line wrap")
        assertTrue("one block can still differ", wrapping.has("Wrap lines"))
    }

    // ---- Harness ----

    @Composable
    private fun VisualCard(kind: SavableVisualKind, source: String, title: String?, isFinal: Boolean = true) =
        SavableVisualCard(kind, source, title, isFinal) { Text("card") }

    private fun editing(body: suspend TestScope.(Host, ArtifactsController) -> Unit) = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val host = Host().apply { save("first") }
        val controller = ArtifactsController(
            host = host, environmentId = "env-1", cache = createArtifactCache(MemoryKv(), "env-1"), scope = backgroundScope,
            strings = ResourcesArtifactStrings(context.resources), dispatcher = dispatcher, hasInitialArtifact = true, ioDispatcher = dispatcher,
        )
        controller.openArtifact(host.record(), connected = true)
        assertTrue(controller.canEditText(controller.uiState.value))
        body(host, controller)
    }

    private fun browser(tabId: String? = "tab-1", body: suspend TestScope.(Page, RemoteBrowserViewModel) -> Unit) = runTest {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        try {
            val page = Page()
            val vm = RemoteBrowserViewModel(
                client = page,
                initialControl = RemoteBrowserControlState(threadId = "thr-1", surface = RemoteBrowserSurface.BROWSER, tabId = tabId),
            )
            vm.setCapabilities(phoneMayOperate = true, hostAdvertisesControl = true, hostAdvertisesStop = true)
            vm.setLiveAccess(RemoteBrowserLiveAccess.CONTROL)
            if (tabId != null) {
                vm.onControlState(vm.uiState.value.control.copy(controller = RemoteBrowserController.YOU, canOperate = true, generation = 1L))
                assertTrue(vm.uiState.value.canInteract)
            }
            body(page, vm)
        } finally {
            Dispatchers.resetMain()
        }
    }

    private class Page : RemoteBrowserClient {
        val calls = mutableListOf<String>()
        var failure: String? = null
        private fun call(what: String) { failure?.let(::error); calls += what }
        private fun state(threadId: String, tabId: String?) = RemoteBrowserControlState(threadId = threadId, surface = RemoteBrowserSurface.BROWSER, tabId = tabId)
        override suspend fun takeControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) = state(threadId, tabId)
        override suspend fun releaseControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) = Unit
        override suspend fun sendInput(threadId: String, surface: RemoteBrowserSurface, tabId: String?, generation: Long, input: RemoteBrowserInput) =
            call(if (input is RemoteBrowserInput.Text) "text ${input.text}" else input.toString())
        override suspend fun pressKey(threadId: String, surface: RemoteBrowserSurface, tabId: String?, generation: Long, key: RemoteBrowserKey) = call("key $key")
        override suspend fun openAddress(threadId: String, tabId: String?, url: String): RemoteBrowserOpenResult {
            call("$tabId $url")
            return RemoteBrowserOpenResult(state(threadId, tabId), tabId)
        }
        override suspend fun openNewTab(threadId: String, url: String): RemoteBrowserOpenResult {
            call("new tab $url")
            return RemoteBrowserOpenResult(state(threadId, "tab-2"), "tab-2")
        }
        override suspend fun emergencyStop(threadId: String, surface: RemoteBrowserSurface, reason: String) = Unit
    }

    private class MemoryKv : ArtifactKeyValueStore {
        private val map = linkedMapOf<String, String>()
        override fun read(key: String): String? = map[key]
        override fun write(key: String, value: String) { map[key] = value }
        override fun remove(key: String) { map.remove(key) }
        override fun keys(prefix: String): List<String> = map.keys.filter { it.startsWith(prefix) }
    }

    private data class Created(val environmentId: String, val title: String, val kind: String, val text: String, val threadId: String?)

    /** A machine with one text artifact that refuses to overwrite a version it was not told about. */
    private class Host : GoatRichContentHost, ArtifactParityHost {
        val texts = mutableListOf<String>()
        val updates = mutableListOf<Pair<Int, String>>()
        val created = mutableListOf<Created>()
        var loseNextAnswer = false
        var refusal: String? = null
        var updateFailure: String? = null

        fun save(text: String) { texts += text }
        fun record(id: String = "art_1", title: String = "Notes", kind: String = "markdown") = ArtifactRecord(
            artifactId = id, title = title, kind = kind, latestVersion = texts.size.coerceAtLeast(1), latestVersionId = "v${texts.size}", updatedAtMs = 1L, createdAtMs = 1L,
        )
        private fun version(n: Int) = ArtifactVersionRecord("art_1", n, "v$n", "sha$n", 1L, pinned = false, change = "edit", createdAtMs = n.toLong())

        override suspend fun getArtifact(environmentId: String, artifactId: String): HostCallResult<ArtifactDetail> =
            HostCallResult.Success(ArtifactDetail(record(), texts.indices.reversed().map { version(it + 1) }))
        override suspend fun readArtifactText(environmentId: String, artifactId: String, version: Int): HostCallResult<ArtifactText> =
            HostCallResult.Success(ArtifactText(record(), version(version), if (artifactId == "art_1" && texts.isNotEmpty()) texts[version - 1] else created.last().text))
        override suspend fun listArtifacts(environmentId: String): HostCallResult<ArtifactListRead> =
            HostCallResult.Success(ArtifactListRead(created.mapIndexed { i, it -> record("art_${i + 1}", it.title, it.kind) }, complete = true))

        override suspend fun updateArtifact(environmentId: String, artifactId: String, expectedVersion: Int, text: String): HostCallResult<ArtifactWrite> {
            updates += expectedVersion to text
            updateFailure?.let { return HostCallResult.Failure(HostCallError(code = it)) }
            if (expectedVersion != texts.size) return HostCallResult.Failure(HostCallError(code = "version_conflict"))
            save(text)
            if (loseNextAnswer) {
                loseNextAnswer = false
                return HostCallResult.Failure(HostCallError(code = "timeout"))
            }
            return HostCallResult.Success(ArtifactWrite(record(), version(texts.size), replayed = false))
        }

        override suspend fun createArtifact(environmentId: String, title: String, kind: String, text: String, threadId: String?, projectId: String?): HostCallResult<ArtifactWrite> {
            refusal?.let { return HostCallResult.Failure(HostCallError(code = "refused", message = it)) }
            created += Created(environmentId, title, kind, text, threadId)
            if (loseNextAnswer) {
                loseNextAnswer = false
                return HostCallResult.Failure(HostCallError(code = "timeout"))
            }
            return HostCallResult.Success(ArtifactWrite(record("art_${created.size}", title, kind), version(1), replayed = false))
        }

        override suspend fun promoteArtifact(environmentId: String, threadId: String, path: String, title: String?, kind: String?): HostCallResult<ArtifactWrite> =
            error("not used")
        override suspend fun saveArtifactToWorkspace(environmentId: String, artifactId: String, version: Int, threadId: String, path: String, overwrite: Boolean): HostCallResult<ArtifactSavedToWorkspace> =
            error("not used")
    }

    private fun render(host: Host, canOperate: Boolean = true, threadId: String? = "thr-1", content: @Composable () -> Unit): Ui {
        ui?.close()
        val scope = RichContentScope(host = host, environmentId = "env-1", threadId = threadId, machineLabel = "Studio", canOperateHost = canOperate)
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry().apply { register(GoatRouteName.ArtifactViewer) {} })
        return Ui {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) { ProvideRichContent(scope) { Column { content() } } }
        }.also { ui = it }
    }

    /** Own recomposer: the default one stays bound to the first Robolectric test (Beta21SettingsUsageWorktreesTest). */
    private class Ui(content: @Composable () -> Unit) {
        private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val clock = BroadcastFrameClock()
        private val main = Handler(Looper.getMainLooper()).asCoroutineDispatcher() + clock
        private val recomposer = Recomposer(main)
        private val job = CoroutineScope(main).launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        private var frameNanos = 0L
        private val view = ComposeView(controller.get())

        init {
            view.setParentCompositionContext(recomposer)
            view.setContent { GoatNativeTheme { content() } }
            controller.get().setContentView(view)
            settle()
        }

        private fun roots(): List<ViewRootForTest> = buildList {
            fun walk(v: android.view.View) {
                if (v is ViewRootForTest) add(v)
                if (v is android.view.ViewGroup) for (i in 0 until v.childCount) walk(v.getChildAt(i))
            }
            walk(view)
        }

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

        fun has(text: String) = nodes().any { node -> texts(node).any { text in it } }

        fun await(what: String, ready: () -> Boolean) {
            val deadline = System.nanoTime() + 10_000_000_000L
            while (!ready()) {
                if (System.nanoTime() > deadline) throw AssertionError("Timed out waiting for $what in ${nodes().flatMap(::texts)}")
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
        const val CHART = """{"type":"bar","labels":["a","b"],"series":[{"name":"n","data":[1,2]}]}"""
    }
}
