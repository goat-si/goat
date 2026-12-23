package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.material3.Text
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.test.core.app.ApplicationProvider
import java.io.File
import kotlinx.coroutines.CompletableDeferred
import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.notes.NoteOutboxRow
import si.goat.mobile.features.notes.NoteStatus
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.notes.PreviewNotesHostCalls
import si.goat.mobile.features.notes.NoteConflictDestination
import si.goat.mobile.features.notes.NoteDestination
import si.goat.mobile.features.notes.NoteStartWorkDestination
import si.goat.mobile.features.notes.NotesDestination
import si.goat.mobile.features.notes.noteRouteParams
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatNativeTheme

/**
 * Headless Light and Dark render evidence for every Lane A8 Notes screen and state.
 * Outputs land in `build/outputs/a8-evidence/notes/<screen>-<state>-<light|dark>.png`.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class A8NotesRenderTest {
    private val ui = ComposeWindowDriver()
    private val outputDir = File("build/outputs/a8-evidence/notes")

    private fun removeWindowsExcept(keep: View?) {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().filter { it !== keep }.forEach { remove.invoke(global, it, true) }
    }

    @After
    fun cleanup() {
        removeWindowsExcept(keep = null)
    }

    @Test
    fun renderAllNotesScreensAndStatesLightAndDark() {
        outputDir.deleteRecursively()
        val files = mutableListOf<File>()
        for (dark in listOf(false, true)) {
            files += captureTheme(dark)
        }
        assertTrue("Expected PNG renders to be non-empty", files.isNotEmpty() && files.all { it.length() > 0 })
    }

    private fun captureTheme(darkTheme: Boolean): List<File> {
        val suffix = if (darkTheme) "dark" else "light"
        val metrics = Resources.getSystem().displayMetrics
        val saved = mutableListOf<File>()

        fun capture(name: String) {
            val file = File(outputDir, "$name-$suffix.png")
            ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
            saved += file
        }

        val controller = Robolectric.buildActivity(
            MainActivity::class.java,
            Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
                .putExtra(DemoLaunch.EXTRA_DEMO, true),
        ).setup()
        val activity = controller.get()

        fun renderDirect(coreClient: GoatCoreClient, navigator: GoatNavigator, content: @androidx.compose.runtime.Composable () -> Unit) {
            activity.setContent {
                GoatNativeTheme(darkTheme = darkTheme, dynamicColor = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        content()
                    }
                }
            }
            ui.settle()
            activity.window.decorView.findFocus()?.clearFocus()
            ui.settle(300)
        }

        // 1. Notes index: hub list with groups, create error, empty hub
        run {
            val core = PreviewGoatCoreClient()
            val navigator = buildNotesNavigator(core)
            renderDirect(core, navigator) { NotesDestination(coreClient = core) }
            ui.assertShows("Notes live on the selected hub")
            ui.assertShows("Pinned")
            ui.assertShows("Android release checklist")
            capture("notes-hub-list")

            // Invalid path -> create error banner
            setTextField("New note path", ".hidden/bad.md")
            ui.click("Create note")
            ui.assertShows("Use note.md or folder/note.md")
            capture("notes-create-error")

            // Switch hub to cc-03 -> empty state "No notes yet."
            ui.click("cc-03 (Linux Builder)")
            ui.assertShows("No notes yet.")
            capture("notes-empty")
        }

        // 2. Note screen: read mode + edit mode
        run {
            val core = PreviewGoatCoreClient()
            val navigator = buildNotesNavigator(core)
            val route = GoatRoute.Note(PreviewNotesHostCalls.ENV_MAC_LAN, "android/release-checklist.md")
            renderDirect(core, navigator) { NoteDestination(route = route, coreClient = core) }
            ui.assertShows("Synced with hub")
            ui.assertShows("Edit markdown")
            ui.assertShows("Start work from this note")
            capture("note-read")

            ui.click("Edit markdown")
            ui.assertShows("Save on phone")
            capture("note-edit")
        }

        // 3. Note screen: saving state (in-flight local save)
        run {
            val gate = CompletableDeferred<Unit>()
            val base = PreviewGoatCoreClient()
            val core = GatedSaveCoreClient(base, gate)
            val navigator = buildNotesNavigator(core)
            val route = GoatRoute.Note(PreviewNotesHostCalls.ENV_MAC_LAN, "android/release-checklist.md")
            renderDirect(core, navigator) { NoteDestination(route = route, coreClient = core) }
            ui.click("Edit markdown")
            ui.click("Bold")
            ui.click("Save on phone")
            ui.assertShows("Saving on phone…")
            capture("note-saving")
            gate.complete(Unit)
            ui.settle()
        }

        // 4. Note screen: offline queued draft
        run {
            val core = PreviewGoatCoreClient().apply { setOfflineMode(true) }
            val navigator = buildNotesNavigator(core)
            val route = GoatRoute.Note(PreviewNotesHostCalls.ENV_MAC_LAN, "android/offline-draft.md")
            renderDirect(core, navigator) { NoteDestination(route = route, coreClient = core) }
            ui.assertShows("Saved on this phone · syncs when connected")
            ui.assertShows("Discard saved edits")
            capture("note-offline-queued")
        }

        // 5. Note conflict screen: Compare versions
        run {
            val core = PreviewGoatCoreClient()
            val navigator = buildNotesNavigator(core)
            val route = GoatRoute.NoteConflict(
                noteRouteParams(PreviewNotesHostCalls.ENV_MAC_LAN, "roadmap.md"),
            )
            renderDirect(core, navigator) { NoteConflictDestination(route = route, coreClient = core) }
            ui.assertShows("Compare versions")
            ui.assertShows("On this phone · done")
            ui.assertShows("On the hub · doing")
            capture("note-conflict")
        }

        // 6. NoteStartWork form sheet inside GoatNavigationHost (real detent sheet + grabber + scrim)
        run {
            val core = PreviewGoatCoreClient()
            val navigator = buildNotesNavigator(core)
            val startRoute = GoatRoute.NoteStartWork(
                noteRouteParams(PreviewNotesHostCalls.ENV_MAC_LAN, "android/release-checklist.md"),
            )
            activity.setContent {
                GoatNativeTheme(darkTheme = darkTheme, dynamicColor = false) {
                    GoatNavigationHost(navigator) {
                        NoteDestination(
                            route = GoatRoute.Note(PreviewNotesHostCalls.ENV_MAC_LAN, "android/release-checklist.md"),
                            coreClient = core,
                        )
                    }
                }
            }
            ui.settle()
            navigator.navigate(startRoute)
            ui.settle()
            ui.assertShows("Start work")
            ui.assertShows("goat · Selected")
            ui.assertShows("Hub default")
            capture("note-start-work")
        }

        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
        return saved
    }

    private fun buildNotesNavigator(coreClient: GoatCoreClient): GoatNavigator {
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.Notes) { NotesDestination(coreClient) }
            register(GoatRouteName.Note) { route ->
                NoteDestination(route as GoatRoute.Note, coreClient)
            }
            register(GoatRouteName.NoteConflict) { route ->
                NoteConflictDestination(route as GoatRoute.NoteConflict, coreClient)
            }
            register(GoatRouteName.NoteStartWork) { route ->
                NoteStartWorkDestination(route as GoatRoute.NoteStartWork, coreClient)
            }
            register(GoatRouteName.Thread) { Text("Thread") }
        }
        return GoatNavigator(GoatNavigationState(), registry)
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun setTextField(label: String, value: String) {
        fun composeRoots(view: View): List<ViewRootForTest> = when (view) {
            is ViewRootForTest -> listOf(view)
            is ViewGroup -> (0 until view.childCount).flatMap { composeRoots(view.getChildAt(it)) }
            else -> emptyList()
        }
        val target = ui.rootViews()
            .asReversed()
            .flatMap { root ->
                composeRoots(root).flatMap { owner ->
                    owner.measureAndLayoutForTest()
                    owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
                }
            }
            .firstOrNull { node ->
                label in ui.labelsOf(node) && node.config.getOrNull(SemanticsActions.SetText)?.action != null
            }
            ?: throw AssertionError("No editable node labelled '$label'")
        target.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(value))
        ui.settle(300)
    }

    private class GatedSaveCoreClient(
        private val delegate: GoatCoreClient,
        private val gate: CompletableDeferred<Unit>,
    ) : GoatCoreClient by delegate {
        override suspend fun enqueueNoteOutboxRow(
            environmentId: String,
            path: String,
            body: String,
            status: NoteStatus?,
            baseRevision: String?,
            nowMs: Long,
            title: String?,
            tags: List<String>,
        ): CoreValueResult<NoteOutboxRow> {
            gate.await()
            return delegate.enqueueNoteOutboxRow(environmentId, path, body, status, baseRevision, nowMs, title, tags)
        }

        override suspend fun saveNoteOutboxRow(row: NoteOutboxRow): CoreValueResult<Unit> {
            gate.await()
            return delegate.saveNoteOutboxRow(row)
        }
    }
}
