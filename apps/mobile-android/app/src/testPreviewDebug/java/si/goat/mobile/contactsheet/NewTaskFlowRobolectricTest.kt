package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Rect
import android.view.View
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.time.Duration
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.newtask.DelayedNewTaskClient
import si.goat.mobile.features.threads.newtask.NO_PROJECT_START_LOCATION_ID
import si.goat.mobile.features.threads.newtask.NewTaskFlowHolder
import si.goat.mobile.features.threads.newtask.startNewTask
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.open
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.registerWorkspaceDestinations

/**
 * Lane A9 headless renders and flow: New thread's draft, Choose project, Environment, Branch, Folder path and
 * prompt links, Light and Dark, through the registered destinations. Images land in build/outputs/new-task-renders/.
 */
@RunWith(RobolectricTestRunner::class)
// Its own SDK, so its own Robolectric sandbox and Compose main dispatcher (see WorkspaceNavigationRobolectricTest).
@Config(sdk = [33], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskFlowRobolectricTest {
    private val ui = ComposeWindowDriver()
    private val outputDir = File("build/outputs/new-task-renders")
    private val shots = mutableListOf<Pair<String, File>>()

    private fun removeAllWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { remove.invoke(global, it, true) }
    }

    // Material DropdownMenu (the composer + menu) polls its position every frame; pause Choreographer so
    // ShadowLooper.idle() does not spin infinitely (same rule as DemoContactSheetTest).
    @Before
    fun pauseChoreographer() {
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
    }

    @After
    fun closeWindows() {
        removeAllWindows()
        ShadowChoreographer.reset()
    }

    private class Session(val navigator: GoatNavigator, val activity: MainActivity, val close: () -> Unit)

    private fun open(client: GoatCoreClient, dark: Boolean, compactHeight: Boolean = false): Session {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        ui.settle()
        val activity = controller.get()
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(client, ThreadDraftStore(), isPreviewDemoActive = true) { null }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        activity.setContent {
            GoatNativeTheme(darkTheme = dark, dynamicColor = false) {
                val host: @androidx.compose.runtime.Composable () -> Unit = {
                    GoatNavigationHost(navigator) { androidx.compose.material3.Text("Workspace body") }
                }
                if (compactHeight) Box(Modifier.fillMaxWidth().height(470.dp)) { host() } else host()
            }
        }
        ui.settle()
        activity.window.decorView.findFocus()?.clearFocus()
        return Session(navigator, activity) {
            controller.pause().stop().destroy()
            removeAllWindows()
        }
    }

    private fun shot(name: String, dark: Boolean) {
        ui.settle()
        val metrics = Resources.getSystem().displayMetrics
        val file = File(outputDir, "$name-${if (dark) "dark" else "light"}.png")
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
        shots += "$name-${if (dark) "dark" else "light"}" to file
    }

    private fun back(session: Session) {
        session.activity.onBackPressedDispatcher.onBackPressed()
        ui.settle()
    }

    /** One test method: Compose's main dispatcher keeps the first test's Choreographer (see WorkspaceNavigationRobolectricTest). */
    @Test
    fun newTaskFlowInLightAndDark() {
        outputDir.deleteRecursively()
        for (dark in listOf(false, true)) {
            draftAndPickers(dark)
            sendingAndEmptyThreads(dark)
            noProjectAndPromptLinks(dark)
            notAttached(dark)
        }
        assertTrue(shots.all { it.second.length() > 0 })
        for (theme in listOf("light", "dark")) {
            writeSheet(shots.filter { it.first.endsWith("-$theme") }, File(outputDir, "android-a9-new-task-$theme.png"))
        }
    }

    private fun draftAndPickers(dark: Boolean) {
        val client = PreviewGoatCoreClient()
        val session = open(client, dark)
        val nav = session.navigator
        assertTrue(nav.startNewTask(client.newTaskCatalog.value))
        ui.assertShows("What should we build")
        ui.assertShows("on Mac Studio (Office)")
        // Draft header 3-icon action pill + composer '+' menu are wired on New thread drafts.
        val draftClickables = ui.describeClickables()
        assertTrue("Expected composer + button on draft", "Add attachment" in draftClickables)
        assertTrue("Expected Terminal action in draft header pill", "Terminal" in draftClickables)
        assertTrue("Expected Files action in draft header pill", "Files" in draftClickables)
        assertTrue("Expected Git action in draft header pill", "Git" in draftClickables)
        ui.click("Add attachment")
        ui.assertShows("Photo Library")
        ui.assertShows("Take Photo")
        ui.dismissTopmost()
        shot("01-draft", dark)

        ui.click("goat")
        ui.assertShows("Choose project")
        shot("02-choose-project", dark)
        ui.click("docs-site")
        ui.assertShows("What should we build")
        assertEquals("docs-site", ((nav.topRoute as GoatRoute.Thread).target as GoatThreadTarget.Draft).draft.projectId)
        assertEquals(1, nav.stack.size)

        ui.click("Choose environment, Mac Studio (Office), connected")
        shot("03-environment", dark)
        // Pass 6 N7-207: a paired machine's connection details.
        ui.click("Show connection details for Cloud EU")
        shot("03b-environment-details", dark)
        ui.click("cc-03 (Linux Builder)")
        ui.assertShows("on cc-03 (Linux Builder)")
        assertEquals("host-cc03-ts", ((nav.topRoute as GoatRoute.Thread).target as GoatThreadTarget.Draft).draft.environmentId)

        ui.click("Branch: goat2")
        shot("04-branch", dark)
        ui.click("main")
        ui.assertShows("Branch: main")
        ui.click("Local")
        ui.assertShows("Base branch: From main (remote)")
        ui.click("Base branch: From main (remote)")
        ui.assertShows("Start from remote")
        shot("05-base-branch", dark)
        back(session)

        val draft = ((nav.topRoute as GoatRoute.Thread).target as GoatThreadTarget.Draft).draft
        val store = ViewModelProvider(session.activity)[NewTaskFlowHolder::class.java].store
        store.update(draft.requestId) { it.copy(text = "Port the new-task draft screen") }
        ui.settle()
        shot("06-draft-ready", dark)
        // Pass 6 N7-205 & P1-3: the model pill opens the registered Thread settings sheet with Runtime.
        ui.click(ui.labelStartingWith("Model "))
        ui.assertShows("Runtime, Full access")
        shot("06b-thread-settings", dark)
        // P1-1 & P2-6: full-screen Model picker card with status-bar padding and full-height list.
        ui.clickContaining("Change model")
        ui.assertShows("Back to reasoning")
        shot("06c-model-picker", dark)
        back(session)
        back(session)
        ui.click("Send message")
        val opened = (nav.topRoute as GoatRoute.Thread).target as GoatThreadTarget.Existing
        assertEquals("host-cc03-ts", opened.ref.environmentId)
        assertTrue(client.workspace.value.threads.any { it.id == opened.ref.threadId && it.title == "Port the new-task draft screen" })
        session.close()
    }

    private fun sendingAndEmptyThreads(dark: Boolean) {
        // P1-8 & P2-2: draft screen while sending (locked text field, attachment removal, and project controls).
        val heldClient = DelayedNewTaskClient().apply { holdStart = true }
        val sending = open(heldClient, dark)
        try {
            assertTrue(sending.navigator.startNewTask(heldClient.newTaskCatalog.value))
            ui.assertShows("What should we build")
            val draft = ((sending.navigator.topRoute as GoatRoute.Thread).target as GoatThreadTarget.Draft).draft
            val store = ViewModelProvider(sending.activity)[NewTaskFlowHolder::class.java].store
            store.update(draft.requestId) {
                it.copy(attachments = listOf(ComposerAttachment("a1", "trace.log", AttachmentKind.FILE, "4 KB")))
            }
            ui.settle()
            ui.typeInto("Ask anything", "Port the new-task draft screen")
            ui.click("Send message")
            ui.assertShows("Starting the thread…")
            shot("06d-draft-sending", dark)
        } finally {
            heldClient.releaseStart()
            sending.close()
        }

        // P1-6: Threads screen with only pending drafts (allThreads empty).
        val base = PreviewGoatCoreClient()
        val emptyClient = object : GoatCoreClient by base {
            private val emptyWorkspace = MutableStateFlow(base.workspace.value.copy(threads = emptyList()))
            override val workspace: StateFlow<WorkspaceSnapshot> get() = emptyWorkspace
        }
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val activity = controller.get()
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(emptyClient, ThreadDraftStore(), isPreviewDemoActive = true) { null }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        val store = ViewModelProvider(activity)[NewTaskFlowHolder::class.java].store
        store.update("pending-only-1") {
            it.copy(project = NewTaskProjectRef("host-mac-lan", "goat"), text = "Fix the relay backoff then measure it")
        }
        activity.setContent {
            GoatNativeTheme(darkTheme = dark, dynamicColor = false) {
                GoatNavigationHost(navigator) {
                    ThreadsScreen(coreClient = emptyClient, onOpenPairing = {}, onOpenThread = {})
                }
            }
        }
        ui.settle()
        try {
            ui.assertShows("Fix the relay backoff then measure it")
            ui.assertAbsent("No threads in Mac Studio (Office)")
            shot("14-threads-pending-drafts-only", dark)
        } finally {
            controller.pause().stop().destroy()
            removeAllWindows()
        }
    }

    private fun noProjectAndPromptLinks(dark: Boolean) {
        val client = PreviewGoatCoreClient()
        val session = open(client, dark)
        val nav = session.navigator
        nav.selectDetail(GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft(environmentId = "host-mac-lan", projectId = NO_PROJECT_START_LOCATION_ID))))
        ui.assertShows("What should we work on?")
        shot("07-draft-no-project", dark)
        ui.click("No project")
        ui.click("Folder path")
        // The preview has no computer behind it, so its folders cannot be listed (NewTaskFolderBrowserRobolectricTest has some).
        ui.assertShows("This phone cannot list or check the folders on Mac Studio (Office).")
        shot("08-folder-path", dark)
        ui.click("Close")
        nav.popToWorkspace()

        assertTrue(nav.open("goat2://new?prompt=Fix%20the%20relay%20backoff&repo=goat-si/goat&provider=openai"))
        ui.assertShows("Prompt from a link")
        shot("09-prompt-link-notice", dark)
        ui.click("OK")
        val linked = ((nav.topRoute as GoatRoute.Thread).target as GoatThreadTarget.Draft).draft
        val store = ViewModelProvider(session.activity)[NewTaskFlowHolder::class.java].store
        assertEquals("Fix the relay backoff", store.get(linked.requestId).text)
        assertEquals("gpt-6.3-astra", store.get(linked.requestId).selection?.modelId)
        assertEquals("goat", linked.projectId)
        nav.popToWorkspace()

        assertTrue(nav.open("goat2://new?prompt=Try%20it&repo=goat-si/unknown"))
        ui.assertShows("You don't have goat-si/unknown")
        shot("10-prompt-link-missing-repository", dark)
        ui.click("Use without project")
        ui.assertShows("What should we work on?")
        nav.popToWorkspace()

        // Review finding 10: a pull request with a linked thread opens that thread with the prompt in its draft.
        assertTrue(nav.open("goat2://new?pr=goat-si/goat%236423&prompt=Review%20the%20relay"))
        ui.assertShows("Prompt from a link")
        shot("10b-pull-request-link-thread", dark)
        ui.click("OK")
        val thread = (nav.topRoute as GoatRoute.Thread).target as GoatThreadTarget.Existing
        assertEquals("thread-m3b", thread.ref.threadId)
        session.close()

        val compactClient = PreviewGoatCoreClient()
        val compact = open(compactClient, dark, compactHeight = true)
        compact.navigator.startNewTask(compactClient.newTaskCatalog.value)
        ui.assertShows("Choose environment, Mac Studio (Office), connected")
        shot("11-draft-compact", dark)
        compact.close()
    }

    private fun notAttached(dark: Boolean) {
        val session = open(UnboundGoatCoreClient(), dark)
        val nav = session.navigator
        assertTrue(nav.startNewTask(UnboundGoatCoreClient().newTaskCatalog.value))
        ui.assertShows("Connect your computer before creating a task.")
        shot("12-choose-project-not-attached", dark)
        nav.popToWorkspace()
        nav.selectDetail(GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft(environmentId = "env-1", projectId = NO_PROJECT_START_LOCATION_ID))))
        ui.assertShows("Connect to an environment to choose its first model.")
        shot("13-draft-no-model", dark)
        session.close()
    }

    private fun writeSheet(items: List<Pair<String, File>>, target: File) {
        val bitmaps = items.map { android.graphics.BitmapFactory.decodeFile(it.second.path) }
        val cellWidth = bitmaps.first().width / 2
        val cellHeight = bitmaps.first().height / 2
        val columns = 5
        val rows = (bitmaps.size + columns - 1) / columns
        val label = 40
        val sheet = Bitmap.createBitmap(cellWidth * columns, (cellHeight + label) * rows, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(sheet)
        canvas.drawColor(Color.DKGRAY)
        val paint = Paint().apply { color = Color.WHITE; textSize = 26f; isAntiAlias = true }
        bitmaps.forEachIndexed { index, bitmap ->
            val x = (index % columns) * cellWidth
            val y = (index / columns) * (cellHeight + label)
            canvas.drawText(items[index].first, x + 8f, y + 30f, paint)
            canvas.drawBitmap(bitmap, null, Rect(x, y + label, x + cellWidth, y + label + cellHeight), null)
        }
        ui.writePng(sheet, target)
    }
}
