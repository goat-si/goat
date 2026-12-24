package si.goat.mobile.ui.adaptive.palette

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.features.adaptive.palette.PaletteLabels
import si.goat.mobile.features.adaptive.palette.PaletteSources
import si.goat.mobile.features.adaptive.palette.buildCommandPaletteItems
import si.goat.mobile.features.adaptive.palette.threadSearchMatchKey

/** Pass-4 N5-110: the palette's actions inside a thread, in RN order (features/keyboard/CommandPalette.tsx:340-476). */
class CommandPaletteModelTest {
    private val ref = GoatThreadRef("env-1", "thread-1")
    private val thread = ThreadSummary(
        id = "thread-1",
        title = "Fix the build",
        projectName = "goat",
        environmentName = "Mac",
        updatedRelativeLabel = "now",
        environmentId = "env-1",
    )
    private val labels = PaletteLabels(
        openNotes = "Open notes",
        newThreadIn = "New thread in…",
        newThreadInProject = { "New thread in $it" },
        addProject = "Add project",
        openSettings = "Open settings",
        appearance = "Appearance",
        manageEnvironments = "Manage environments",
        scheduledTasks = "Scheduled tasks",
        usage = "Usage",
        archivedThreads = "Archived threads",
        openMemory = "Open memory",
        copyThreadId = "Copy thread ID",
        goToFile = "Go to file",
        openTerminal = "Open terminal",
        reviewChanges = "Review changes",
        copyReference = "Copy PR link or thread",
        newThread = "New thread",
        untitledThread = "Untitled thread",
    )

    private fun navigator(vararg missing: GoatRouteName): GoatNavigator {
        val registry = GoatDestinationRegistry().apply { GoatRouteName.entries.filter { it !in missing }.forEach { register(it) {} } }
        return GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
    }

    private fun items(
        navigator: GoatNavigator,
        memoryAvailable: Boolean = true,
        notesAvailable: Boolean = true,
        onCopyThreadReference: ((GoatThreadRef) -> Unit)? = {},
    ) = buildCommandPaletteItems(
        navigator = navigator,
        labels = labels,
        sources = PaletteSources(listOf(thread), emptyList(), ref, mapOf("env-1" to "Mac")),
        onNewTask = {},
        copyText = {},
        onCopyThreadReference = onCopyThreadReference,
        memoryAvailable = memoryAvailable,
        notesAvailable = notesAvailable,
    )

    @Test
    fun insideAThreadThePaletteHasMemoryAndTheThreadActionsInRnOrder() {
        val keys = items(navigator()).map { it.key }
        assertEquals(
            listOf(
                "notes", "newTask", "addProject", "settings", "appearance", "environments", "scheduledTasks", "usage",
                "archive", "memory", "copy-thread-id", "files", "terminal", "review", "copyThreadReference",
                threadSearchMatchKey("env-1", "thread-1"),
            ),
            keys,
        )
    }

    @Test
    fun copyReferenceRunsTheChordActionAndMemoryOpensWithTheThread() {
        var copied: GoatThreadRef? = null
        val nav = navigator()
        val all = items(nav, onCopyThreadReference = { copied = it })
        all.single { it.key == "copyThreadReference" }.run()
        assertEquals(ref, copied)
        all.single { it.key == "memory" }.run()
        val page = nav.topRoute as GoatRoute.SettingsPage
        assertEquals(GoatRouteName.SettingsMemory, page.name)
        assertEquals("env-1", page.params["environmentId"])
        assertEquals("thread-1", page.params["threadId"])
    }

    @Test
    fun memoryAndCopyStayHiddenWithoutTheirScreenOrHost() {
        assertFalse(items(navigator(), memoryAvailable = false).any { it.key == "memory" })
        assertFalse(items(navigator(), notesAvailable = false).any { it.key == "notes" })
        assertFalse(items(navigator(GoatRouteName.SettingsMemory)).any { it.key == "memory" })
        assertFalse(items(navigator(), onCopyThreadReference = null).any { it.key == "copyThreadReference" })
    }
}
