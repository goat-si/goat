package si.goat.mobile.contactsheet

import android.content.Intent
import android.os.Bundle
import android.os.Parcel
import android.os.Parcelable
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.neverEqualPolicy
import androidx.compose.runtime.referentialEqualityPolicy
import androidx.compose.runtime.saveable.LocalSaveableStateRegistry
import androidx.compose.runtime.saveable.SaveableStateRegistry
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.SnapshotMutableState
import androidx.compose.runtime.structuralEqualityPolicy
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.test.core.app.ApplicationProvider
import java.io.Serializable
import java.time.Duration
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.notes.NoteStatus
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.notes.PreviewNotesHostCalls
import si.goat.mobile.features.notes.NoteConflictDestination
import si.goat.mobile.features.notes.NoteDestination
import si.goat.mobile.features.notes.NoteStartWorkDestination
import si.goat.mobile.features.notes.NotesCreateSession
import si.goat.mobile.features.notes.NotesDestination
import si.goat.mobile.features.notes.noteRouteParams
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.LocalUnsavedForms
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.open
import si.goat.mobile.designsystem.theme.GoatNativeTheme

/**
 * Verifies SaveableStateRegistry + Android Bundle/Parcel restoration (activity recreation on
 * rotation or theme switch) across all Lane A8 Notes screens without requiring compose ui-test.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class A8NotesRestoreTest {
    private val ui = ComposeWindowDriver()


    @Before
    fun pauseChoreographer() {
        // Material 3 DropdownMenu runs Compose Popup's `withInfiniteAnimationFrameNanos` location
        // polling loop while open. With Robolectric's default unpaused Choreographer, every frame
        // immediately posts the next vsync at `now`, causing `ShadowLooper.idle()` inside
        // `ComposeWindowDriver.settle()` to spin infinitely until `ShadowTrace` OOMs and kills
        // `WindowRecomposer`. Pausing Choreographer advances frames only on `idleFor(16ms)`.
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
    }

    @After
    fun cleanup() {
        removeWindowsExceptShared(ui, keep = null)
        ShadowChoreographer.reset()
    }

    @Test
    fun notesScreensPreserveUnsavedStateAcrossRecreation() {
        val controller = Robolectric.buildActivity(
            MainActivity::class.java,
            Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
                .putExtra(DemoLaunch.EXTRA_DEMO, true),
        ).setup()
        val activity = controller.get()

        try {
            dirtyExistingNoteSurvivesRecreationAndSavesCleanly(activity)
            unsavedNewNoteSurvivesRecreationIdempotently(activity)
            dirtyDraftWithExistingOutboxRowIsNotOverwrittenOnRecreation(activity)
            notesIndexPreservesChosenHubAndNewNotePath(activity)
            noteStartWorkPreservesChosenNodeProjectAndModel(activity)
            noteConflictSurvivesRecreation(activity)
        } finally {
            controller.pause().stop().destroy()
            removeWindowsExceptShared(ui, keep = null)
        }
    }

    private fun dirtyExistingNoteSurvivesRecreationAndSavesCleanly(activity: MainActivity) {
        val core = PreviewGoatCoreClient()
        val navigator = buildNotesNavigator(core)
        val route = GoatRoute.Note(PreviewNotesHostCalls.ENV_MAC_LAN, "android/release-checklist.md")
        val host = mountRestorable(activity, navigator) {
            NoteDestination(route = route, coreClient = core)
        }

        ui.assertShows("Synced with computer")
        ui.click("Edit markdown")
        ui.click("Show markdown")
        val editedBody = "# Android release checklist\n\nEdited before rotation"
        setTextField("Note markdown", editedBody)
        ui.click("done")
        ui.assertShows("Unsaved edits")

        host.recreate()

        ui.assertShows("Unsaved edits")
        ui.assertShows("Save on phone")
        assertEquals(editedBody, readTextField("Note markdown"))

        // Back guard must still be active after recreation.
        activity.onBackPressedDispatcher.onBackPressed()
        ui.settle()
        ui.assertShows("Discard changes?")
        ui.click("Keep editing")

        // Saving after recreation must succeed using the preserved baseRevision (no conflict).
        ui.click("Save on phone")
        ui.assertShows("Synced with computer")
        val saved = runBlocking {
            (core.readNote(PreviewNotesHostCalls.ENV_MAC_LAN, "android/release-checklist.md") as CoreValueResult.Success).value
        }
        assertEquals(editedBody, saved.body)
        assertEquals(NoteStatus.DONE, saved.status)
    }

    private fun unsavedNewNoteSurvivesRecreationIdempotently(activity: MainActivity) {
        val core = PreviewGoatCoreClient()
        val navigator = buildNotesNavigator(core)
        val path = "ideas/rotation-new.md"
        NotesCreateSession.markCreating(PreviewNotesHostCalls.ENV_MAC_LAN, path)
        val route = GoatRoute.Note(PreviewNotesHostCalls.ENV_MAC_LAN, path)
        val host = mountRestorable(activity, navigator) {
            NoteDestination(route = route, coreClient = core)
        }

        ui.assertShows("New note · save on phone to create")
        ui.assertShows("Save on phone")

        // First recreation before typing anything: create-session marker must stay active.
        host.recreate()
        ui.assertShows("New note · save on phone to create")
        ui.assertShows("Save on phone")
        assertFalse("Must not show hub read error for unsaved new note", hasVisibleText("Note not found on the computer."))

        val newBody = "# Fresh note\n\nSurvives second rotation"
        ui.click("Show markdown")
        setTextField("Note markdown", newBody)
        ui.click("doing")
        ui.assertShows("Unsaved edits")

        // Second recreation after typing: unsaved body, dirty flag, editing flag, status survive.
        host.recreate()
        ui.assertShows("Unsaved edits")
        ui.assertShows("Save on phone")
        assertEquals(newBody, readTextField("Note markdown"))
        assertFalse("Must not show hub read error for dirty new note", hasVisibleText("Note not found on the computer."))

        ui.click("Save on phone")
        ui.settle()
        val created = runBlocking {
            (core.readNote(PreviewNotesHostCalls.ENV_MAC_LAN, path) as CoreValueResult.Success).value
        }
        assertEquals(newBody, created.body)
        assertEquals(NoteStatus.DOING, created.status)
    }

    private fun dirtyDraftWithExistingOutboxRowIsNotOverwrittenOnRecreation(activity: MainActivity) {
        val core = PreviewGoatCoreClient().apply { setOfflineMode(true) }
        val navigator = buildNotesNavigator(core)
        val route = GoatRoute.Note(PreviewNotesHostCalls.ENV_MAC_LAN, "android/offline-draft.md")
        val host = mountRestorable(activity, navigator) {
            NoteDestination(route = route, coreClient = core)
        }

        ui.assertShows("Saved on this phone · syncs when connected")
        ui.click("Edit markdown")
        ui.click("Show markdown")
        val unsavedOverride = "# Field sync notes\n\nUnsaved edits over existing outbox row"
        setTextField("Note markdown", unsavedOverride)
        ui.assertShows("Unsaved edits")

        host.recreate()

        ui.assertShows("Unsaved edits")
        assertEquals(unsavedOverride, readTextField("Note markdown"))

        // A link waits for the words that are not saved yet.
        for (answer in listOf("Keep editing", "Discard")) {
            setTextField("Note markdown", "$unsavedOverride, then $answer")
            assertTrue(navigator.open(GoatDeepLink.Tab(WorkspaceTab.INBOX)))
            ui.settle(300)
            ui.assertShows("Discard changes?")
            assertEquals("$unsavedOverride, then $answer", readTextField("Note markdown"))
            assertFalse(navigator.state.selectedTab == WorkspaceTab.INBOX)
            ui.click(answer)
            ui.settle()
            assertFalse(hasVisibleText("Discard changes?"))
            assertEquals(answer == "Discard", navigator.state.selectedTab == WorkspaceTab.INBOX)
        }
    }

    private fun notesIndexPreservesChosenHubAndNewNotePath(activity: MainActivity) {
        val core = PreviewGoatCoreClient()
        val navigator = buildNotesNavigator(core)
        val host = mountRestorable(activity, navigator) {
            NotesDestination(coreClient = core)
        }

        ui.assertShows("Pinned")
        ui.click("cc-03 (Linux Builder)")
        ui.assertShows("No notes yet.")
        setTextField("New note path", "sprint/plan.md")

        host.recreate()

        ui.assertShows("No notes yet.")
        assertEquals("sprint/plan.md", readTextField("New note path"))
    }

    private fun noteStartWorkPreservesChosenNodeProjectAndModel(activity: MainActivity) {
        val core = PreviewGoatCoreClient()
        val navigator = buildNotesNavigator(core)
        val route = GoatRoute.NoteStartWork(
            noteRouteParams(PreviewNotesHostCalls.ENV_MAC_LAN, "android/release-checklist.md"),
        )
        val host = mountRestorable(activity, navigator) {
            NoteStartWorkDestination(route = route, coreClient = core)
        }

        ui.assertShows("goat · Selected")
        ui.click("This computer")
        ui.click("cc-03 (Linux Builder)")
        ui.assertShows("goat-pen")
        ui.click("goat-pen")
        ui.assertShows("goat-pen · Selected")
        ui.click("Computer default")
        ui.click("OpenAI · GPT-6.3 Astra")
        ui.assertShows("OpenAI · GPT-6.3 Astra")

        host.recreate()

        ui.assertShows("cc-03 (Linux Builder)")
        ui.assertShows("goat-pen · Selected")
        ui.assertShows("OpenAI · GPT-6.3 Astra")
    }

    private fun noteConflictSurvivesRecreation(activity: MainActivity) {
        val core = PreviewGoatCoreClient()
        val navigator = buildNotesNavigator(core)
        val route = GoatRoute.NoteConflict(
            noteRouteParams(PreviewNotesHostCalls.ENV_MAC_LAN, "roadmap.md"),
        )
        val host = mountRestorable(activity, navigator) {
            NoteConflictDestination(route = route, coreClient = core)
        }

        ui.assertShows("Compare versions")
        ui.assertShows("On this phone · done")
        ui.assertShows("On the computer · doing")

        host.recreate()

        ui.assertShows("Compare versions")
        ui.assertShows("On this phone · done")
        ui.assertShows("On the computer · doing")
    }

    private inner class RestorableHost(
        private val setMounted: (Boolean) -> Unit,
        private val swapRegistry: (SaveableStateRegistry) -> Unit,
        private val currentRegistry: () -> SaveableStateRegistry,
    ) {
        fun recreate() {
            val saved = currentRegistry().performSave()
            val roundTripped = parcelRoundTrip(saved)
            setMounted(false)
            ui.settle(300)
            swapRegistry(SaveableStateRegistry(roundTripped, ::canBeSavedToAndroidBundle))
            setMounted(true)
            ui.settle()
        }
    }

    private fun mountRestorable(
        activity: MainActivity,
        navigator: GoatNavigator,
        content: @Composable () -> Unit,
    ): RestorableHost {
        removeWindowsExceptShared(ui, keep = activity.window.decorView)
        var mounted by mutableStateOf(true)
        var registry by mutableStateOf(SaveableStateRegistry(null, ::canBeSavedToAndroidBundle))
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                CompositionLocalProvider(
                    LocalGoatNavigator provides navigator,
                    LocalUnsavedForms provides navigator,
                    LocalSaveableStateRegistry provides registry,
                ) {
                    if (mounted) {
                        content()
                    }
                }
            }
        }
        ui.settle()
        return RestorableHost(
            setMounted = { mounted = it },
            swapRegistry = { registry = it },
            currentRegistry = { registry },
        )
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
    private fun allNodes() = ui.rootViews().asReversed().flatMap { root ->
        fun composeRoots(view: View): List<ViewRootForTest> = when (view) {
            is ViewRootForTest -> listOf(view)
            is ViewGroup -> (0 until view.childCount).flatMap { composeRoots(view.getChildAt(it)) }
            else -> emptyList()
        }
        composeRoots(root).flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }
    }

    private fun hasVisibleText(needle: String): Boolean =
        allNodes().any { node -> ui.labelsOf(node).any { it.contains(needle) } }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun setTextField(label: String, value: String) {
        val target = allNodes().firstOrNull { node ->
            label in ui.labelsOf(node) && node.config.getOrNull(SemanticsActions.SetText)?.action != null
        } ?: throw AssertionError("No editable node labelled '$label'")
        // The formatted editor refuses to replace text whose hidden marks the caller cannot see.
        assertTrue("'$label' refused the text", target.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(value)))
        ui.settle(300)
    }

    private fun readTextField(label: String): String {
        val target = allNodes().firstOrNull { node ->
            label in ui.labelsOf(node) && node.config.getOrNull(SemanticsProperties.EditableText) != null
        } ?: throw AssertionError("No editable node labelled '$label'")
        return target.config[SemanticsProperties.EditableText].text
    }

    private fun canBeSavedToAndroidBundle(value: Any): Boolean {
        if (value is SnapshotMutableState<*>) {
            val policy = value.policy
            if (
                policy === neverEqualPolicy<Any?>() ||
                policy === structuralEqualityPolicy<Any?>() ||
                policy === referentialEqualityPolicy<Any?>()
            ) {
                val inner = value.value
                return inner == null || canBeSavedToAndroidBundle(inner)
            }
            return false
        }
        return value is Serializable || value is Parcelable
    }

    private fun parcelRoundTrip(saved: Map<String, List<Any?>>): Map<String, List<Any?>> {
        val bundle = Bundle()
        saved.forEach { (key, list) ->
            @Suppress("UNCHECKED_CAST")
            bundle.putParcelableArrayList(key, ArrayList(list) as ArrayList<Parcelable?>)
        }
        val parcel = Parcel.obtain()
        return try {
            parcel.writeBundle(bundle)
            parcel.setDataPosition(0)
            val restored = parcel.readBundle(A8NotesRestoreTest::class.java.classLoader) ?: Bundle()
            buildMap {
                for (key in restored.keySet()) {
                    @Suppress("DEPRECATION")
                    val list = restored.getParcelableArrayList<Parcelable?>(key)
                    if (list != null) put(key, list)
                }
            }
        } finally {
            parcel.recycle()
        }
    }
}
