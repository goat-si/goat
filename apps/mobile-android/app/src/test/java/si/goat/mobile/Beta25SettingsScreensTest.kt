package si.goat.mobile

import si.goat.mobile.testsupport.rootViews
import android.os.Handler
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Surface
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.android.asCoroutineDispatcher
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
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.*
import si.goat.mobile.features.settings.memory.*
import si.goat.mobile.features.settings.pages.*
import si.goat.mobile.features.settings.projectoverview.*
import si.goat.mobile.features.settings.scheduledtasks.*
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalUnsavedForms
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.open
import si.goat.mobile.preview.SettingsSuiteFixtures

/** Beta .25 lane A5: the new settings controls on their real screens, in a window tall enough to show each page whole. AND_B25_RENDER_DIR=<folder> writes each one as a PNG. */
@OptIn(ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "en-rUS-w411dp-h2400dp-xhdpi")
class Beta25SettingsScreensTest {
    private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup().visible()
    private val activity: ComponentActivity = controller.get()

    // A recomposer of its own: Compose's shared one can stay stuck after another Robolectric test in the same process.
    private val frames = BroadcastFrameClock()
    private val uiContext = Handler(Looper.getMainLooper()).asCoroutineDispatcher() + frames
    private val recomposer = Recomposer(uiContext)
    private val recomposing = CoroutineScope(uiContext).launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
    private var frameNanos = 0L

    @After
    fun tearDown() {
        activity.setContentView(View(activity))
        recomposer.cancel()
        recomposing.cancel()
        controller.pause().stop().destroy()
        shadowOf(Looper.getMainLooper()).idle()
    }

    private val opened = mutableListOf<SettingsTarget>()
    private val actions = SettingsActions(canOpen = { true }, open = { opened += it }, back = {})

    private fun show(name: String, dark: Boolean = false, content: @Composable () -> Unit) {
        val view = ComposeView(activity)
        view.setParentCompositionContext(recomposer)
        view.setContent {
            GoatNativeTheme(darkTheme = dark) { Surface(Modifier.fillMaxSize(), color = GoatTheme.colors.screen, content = content) }
        }
        activity.setContentView(view)
        idle()
    }

    private fun idle() = repeat(20) {
        Snapshot.sendApplyNotifications()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(50))
        frameNanos += 50_000_000L
        frames.sendFrame(frameNanos)
        roots().forEach { it.measureAndLayoutForTest() }
        shadowOf(Looper.getMainLooper()).idle()
    }

    /** The activity's window first, then dialogs and menus, which are windows of their own. */
    private fun windows(): List<View> {
        val manager = Class.forName("android.view.WindowManagerGlobal")
        val global = manager.getMethod("getInstance").invoke(null)
        return (manager.getDeclaredField("mViews").apply { isAccessible = true }.get(global) as List<*>).filterIsInstance<View>()
    }

    private fun roots(): List<ViewRootForTest> {
        val roots = mutableListOf<ViewRootForTest>()
        fun walk(view: View) {
            if (view is ViewRootForTest) roots += view
            if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
        }
        windows().forEach(::walk)
        return roots
    }

    private fun nodes(): List<SemanticsNode> {
        fun all(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::all)
        return roots().flatMap { all(it.semanticsOwner.unmergedRootSemanticsNode) }
    }

    private fun words(node: SemanticsNode) = node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
    private fun allWords() = nodes().flatMap(::words)
    private fun assertShown(text: String) = assertTrue("'$text' is not in ${allWords()}", text in allWords())
    private fun assertHidden(text: String) = assertFalse("'$text' is shown", text in allWords())

    /** The control that holds [text], in the topmost window that has one. */
    private fun control(text: String): SemanticsNode = requireNotNull(
        nodes().filter { text in words(it) }.mapNotNull { found ->
            generateSequence(found) { it.parent }.firstOrNull { it.config.getOrNull(SemanticsActions.OnClick) != null }
        }.lastOrNull(),
    ) { "'$text' is no control in ${allWords()}" }

    private fun isEnabled(text: String) = SemanticsProperties.Disabled !in control(text).config

    private fun click(text: String) {
        assertTrue("'$text' is disabled", isEnabled(text))
        control(text).config[SemanticsActions.OnClick].action?.invoke()
        idle()
    }


    // ---- memory ----

    private class MemoryService(private val snapshot: SettingsSuiteSnapshot, private val base: PreviewSettingsSuiteService = PreviewSettingsSuiteService(snapshot)) :
        SettingsSuiteService by base, SettingsMemoryWriter {
        val writes = mutableListOf<Triple<String, String?, Boolean>>()
        var next: (SettingsMemoryV2FileDraft) -> MemoryWriteOutcome = { MemoryWriteOutcome.Saved(snapshot, it) }
        override suspend fun loadMemoryFiles(environmentId: String) = M4CResult.Success(snapshot)
        override suspend fun readMemoryFile(environmentId: String, path: String) =
            M4CResult.Success(SettingsMemoryV2FileDraft(environmentId, path, "# Notes\n" + "a fact\n".repeat(900), baseRevision = "r1"))
        override suspend fun saveMemoryFile(environmentId: String, path: String, content: String, baseRevision: String?, allowShrink: Boolean): MemoryWriteOutcome {
            writes += Triple(path, baseRevision, allowShrink)
            return next(SettingsMemoryV2FileDraft(environmentId, path, content, baseRevision = "r2"))
        }
    }

    private fun memory(): Pair<MemoryService, SettingsSuiteViewModel> {
        fun file(path: String, computer: String = "env-studio") = SettingsMemoryItem(path, path, "concept", environmentId = computer, path = path)
        val base = SettingsSuiteFixtures.snapshot()
        val snapshot = base.copy(
            memory = listOf("projects/apollo.md", "people/ana.md", "bots/scout/MEMORY.md").map { file(it) } + file("USER.md", "env-other"),
        )
        val service = MemoryService(snapshot)
        return service to SettingsSuiteViewModel(service).also { it.load() }
    }

    @Test
    fun memoryFiltersAndCreatesPages() {
        val (service, viewModel) = memory()
        show("memory-overview") { SettingsMemoryV2Screen(viewModel, "env-studio") }
        assertShown("Bot: scout")
        click("Bot: scout")
        idle()
        assertShown("bots/scout/MEMORY.md")
        assertHidden("projects/apollo.md")
        assertShown("Shared")
        click("Shared")
        idle()
        assertShown("projects/apollo.md")
        assertHidden("bots/scout/MEMORY.md")

        // USER.md on another computer does not count here.
        assertShown("Create USER.md")
        click("New page")
        idle()
        assertFalse("A page needs a name", isEnabled("Create"))
        val field = nodes().single { node ->
            node.config.getOrNull(SemanticsActions.SetText) != null && node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it == "Page name" }
        }
        field.config[SemanticsActions.SetText].action?.invoke(AnnotatedString("Road map"))
        idle()
        assertShown("projects/Road-map.md")
        click("Create")
        idle()
        assertEquals(listOf(Triple("projects/Road-map.md", "", false)), service.writes)
        assertEquals("projects/Road-map.md", viewModel.uiState.value.memoryV2Editor?.path)
    }

    @Test
    fun aChangedFileAsksBeforeItsTextIsThrownAway() {
        val (_, viewModel) = memory()
        fun editor() = viewModel.uiState.value.memoryV2Editor
        show("memory-discard") { SettingsMemoryV2Screen(viewModel, "env-studio") }
        viewModel.openMemoryV2Editor("env-studio", "projects/apollo.md")
        idle()
        click("Cancel")
        assertEquals("Nothing was changed yet", null, editor())
        val question = "Discard changes?"
        val waysOut = mapOf(
            "Cancel" to { click("Cancel") },
            "Back" to { activity.onBackPressedDispatcher.onBackPressed(); idle() },
            "another file" to { click("people/ana.md") },
        )
        for ((name, leave) in waysOut) {
            viewModel.openMemoryV2Editor("env-studio", "projects/apollo.md")
            idle()
            viewModel.updateMemoryV2DraftContent("my words")
            idle()
            leave()
            assertTrue("$name asks: ${allWords()}", question in allWords())
            click("Keep editing")
            assertHidden(question)
            assertEquals(name, "my words", editor()?.content)
            leave()
            click("Discard")
            assertHidden(question)
            assertEquals(name, if (name == "another file") "people/ana.md" else null, editor()?.path)
        }
    }

    @Test
    fun aLargeCutAndAConflictAreAsked() {
        val (service, viewModel) = memory()
        show("memory-dark", dark = true) { SettingsMemoryV2Screen(viewModel, "env-studio") }
        viewModel.openMemoryV2Editor("env-studio", "projects/apollo.md")
        idle()
        assertEquals("projects/apollo.md", viewModel.uiState.value.memoryV2Editor?.path)
        assertShown("Memory Editor")
        viewModel.updateMemoryV2DraftContent("short")
        viewModel.saveMemoryV2Draft()
        idle()
        assertShown("Save a much shorter file?")
        service.next = { MemoryWriteOutcome.Conflict(MemoryConflict("what somebody else wrote", "r5"), "mismatch") }
        click("Save anyway")
        idle()
        assertEquals(Triple("projects/apollo.md", "r1", true), service.writes.last())
        assertShown("Load theirs")
        click("Show the other version")
        idle()
        assertShown("what somebody else wrote")
        service.next = { MemoryWriteOutcome.Saved(viewModel.uiState.value.visibleSnapshot!!, it) }
        click("Keep mine")
        idle()
        assertEquals(Triple("projects/apollo.md", "r5", false), service.writes.last())
    }

    // ---- appearance ----

    @Test
    fun appearanceOffersContrastAndDiffColors() {
        for (dark in listOf(false, true)) {
            val viewModel = SettingsSuiteViewModel(PreviewSettingsSuiteService()).also { it.load() }
            show("appearance", dark) { SettingsAppearanceScreen(viewModel) }
        assertShown("Blue / Orange")
            click("High contrast")
            click("Blue / Orange")
            idle()
            val shown = viewModel.uiState.value.visibleSnapshot!!.appearance
            assertTrue(shown.highContrast)
            assertEquals(si.goat.mobile.designsystem.theme.GoatDiffColors.BLUE_ORANGE, shown.diffColors)
        }
    }

    // ---- project defaults ----

    @Test
    fun projectDefaultsAreChosenFromLists() {
        val sent = mutableListOf<JSONObject>()
        val viewModel = ProjectDetailsViewModel(object : LiveViewHostRpc {
            override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?) = "s"
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

            override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> {
                sent += JSONObject(params.toString())
                return CoreValueResult.Success("{}")
            }
        })
        viewModel.follow(setOf("env"))
        HostLiveFeatureFrameBus.dispatch("env", JSONObject("""{"type":"projects","projects":[{"id":"p","title":"App","workspaceRoot":"/app","defaultModelSelection":null}]}"""))
        val ref = ProjectRef("env", "p")
        show("project-defaults") {
            val state by viewModel.uiState.collectAsState()
            Column(Modifier.padding(16.dp)) {
                state.projects[ref]?.let {
                    ProjectDefaultsSection("New thread defaults", ref, it, state, ProjectEditAccess(true, true), viewModel, listOf(ProjectModel("codex", "gpt-5", "codex · GPT-5")))
                }
            }
        }
        click("Default model")
        idle()
        click("codex · GPT-5")
        idle()
        click("Auto-pull updates")
        idle()
        assertEquals("gpt-5", sent[0].getJSONObject("defaultModelSelection").getString("model"))
        assertTrue(sent[1].getBoolean("autoPull"))
    }

    // ---- routines ----

    private fun routine(schedule: ScheduledTaskSchedule, lastRun: String? = null) = ScheduledTaskRecord(
        id = "r", environmentId = "env", title = "Daily report", prompt = "Report", enabled = true, schedule = schedule,
        projectId = "p", lastRunThreadId = lastRun, lastRunStatus = ScheduledTaskRunStatus.SUCCEEDED,
    )

    private fun editor(task: ScheduledTaskRecord) = SettingsScheduledTaskEditorViewModel(catalog(task)).also { it.openEdit("r", "env") }

    private fun catalog(task: ScheduledTaskRecord): SettingsSuiteService =
        object : SettingsSuiteService by UnconfiguredSettingsSuiteService() {
            override suspend fun loadScheduledTaskEditorData() = M4CResult.Success(
                ScheduledTaskEditorCatalog(
                    environments = listOf(
                        ScheduledTaskEnvironmentCatalog(
                            "env", "Mac Studio", timeZone = null, goat2Host = true, mobileRoutineCrud = true, settingsWrite = true,
                            projects = listOf(ScheduledTaskProjectOption("p", "env", "goat", "/goat")),
                        ),
                    ),
                    tasks = listOf(task),
                ),
            )
        }

    @Test
    fun aSavedWebhookKeepsItsRotationWithoutTheAddress() {
        val viewModel = editor(routine(ScheduledTaskSchedule.Webhook(signature = WebhookSignatureConfig("X-Sig", "hex", ""))))
        show("routine-webhook") { SettingsScheduledTaskEditorContent("Edit task", true, viewModel, actions) }
        assertShown("Rotate signing secret")
        assertHidden("Save the task to get its webhook URL.")
        click("Rotate signing secret")
        idle()
        assertTrue(viewModel.uiState.value.pendingRotateConfirm)
    }

    @Test
    fun aRoutineShowsWhereItsRunsGoAndNoZoneItDoesNotKnow() {
        val viewModel = editor(routine(ScheduledTaskSchedule.FixedTime("09:00")))
        show("routine-editor", dark = true) { SettingsScheduledTaskEditorContent("Edit task", true, viewModel, actions) }
        assertShown("Runs go to")
        click("Runs go to")
        idle()
        assertShown("One thread, fresh session")
        assertHidden("One thread, same conversation")
        click("One thread, fresh session")
        idle()
        assertEquals(ScheduledTaskThreadMode.FRESH_SESSION, viewModel.uiState.value.draft?.threadMode)
        assertShown("9:00 AM")
        for (rejected in listOf("Run in", "Base branch", "Checkout path")) assertHidden(rejected)
    }

    @Test
    fun aLinkWaitsForTheWordsInATask() {
        val viewModel = editor(routine(ScheduledTaskSchedule.FixedTime("09:00")))
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
        var left = 0
        show("routine-link") {
            CompositionLocalProvider(LocalUnsavedForms provides navigator) {
                SettingsScheduledTaskEditorContent("Edit task", true, viewModel, SettingsActions({ true }, {}, { left += 1 }))
            }
        }
        viewModel.updateDraft { it.copy(prompt = "my words") }
        viewModel.warnWhileSaving()
        idle()
        assertShown("Saving task")
        for (answer in listOf("Keep editing", "Discard")) {
            assertTrue(navigator.open(GoatDeepLink.Tab(WorkspaceTab.INBOX)))
            idle()
            assertShown("Discard changes?")
            assertHidden("Saving task")
            click(answer)
            idle()
            assertHidden("Discard changes?")
            val isGone = answer == "Discard"
            assertEquals(if (isGone) null else "my words", viewModel.uiState.value.draft?.prompt)
            assertEquals(isGone, navigator.state.selectedTab == WorkspaceTab.INBOX)
        }
        assertEquals(1, left)
    }

    @Test
    fun theLastRunOpensFromTheList() {
        val host = SettingsEnvironment("env", "Mac Studio", SettingsEnvironmentKind.GOAT2, mobileRoutineCrud = true, settingsWrite = true, canOperateRoutines = true)
        val service = catalog(routine(ScheduledTaskSchedule.Interval(600_000L), "thr-9"))
        val state = SettingsSuiteUiState(loadState = SettingsSuiteLoadState.Loaded(SettingsSuiteFixtures.snapshot().copy(environments = listOf(host))))
        val controller = ScheduledListController(service, MainScope())
        show("routine-list") { ScheduledList(controller, state, actions) }
        click("Open last run")
        assertEquals(listOf<SettingsTarget>(SettingsTarget.Thread("env", "thr-9")), opened)
    }
}

