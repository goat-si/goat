package si.goat.mobile.ui.adaptive.keyboard

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommand
import si.goat.mobile.features.adaptive.keyboard.KeyboardRouteContext
import si.goat.mobile.features.adaptive.keyboard.THREAD_JUMP_COMMANDS
import si.goat.mobile.features.adaptive.keyboard.enabledHardwareKeyboardCommands
import si.goat.mobile.features.adaptive.keyboard.keyboardRouteContext

/**
 * Pure JVM tests for [enabledHardwareKeyboardCommands] and [keyboardRouteContext].
 * Mirrors the `enabledCommands` memo in
 * `apps/mobile/src/features/keyboard/HardwareKeyboardCommandProvider.tsx:145-163`.
 */
class HardwareKeyboardEnabledCommandsTest {
    private val threadRef = GoatThreadRef(environmentId = "env-1", threadId = "t-1")

    private fun navigator(): GoatNavigator {
        val registry = GoatDestinationRegistry()
        GoatRouteName.entries.forEach { registry.register(it) { } }
        return GoatNavigator(
            state = GoatNavigationState(),
            registry = registry,
            onUnregisteredRoute = { throw AssertionError("Unexpected unregistered route: $it") },
        )
    }

    @Test
    fun homeEnablesNewTaskPaletteAndRegisteredThreadJumpsWithoutBackOrThreadTools() {
        val context = KeyboardRouteContext(
            atHome = true,
            onThreadRoute = false,
            activeThread = null,
            onTerminalRoute = false,
            canGoBack = false,
            reviewAvailable = true,
        )
        val registered = setOf(
            HardwareKeyboardCommand.FocusSearch,
            HardwareKeyboardCommand.ThreadJump1,
            HardwareKeyboardCommand.ThreadJump9,
        )

        val enabled = enabledHardwareKeyboardCommands(registered, context)

        assertEquals(
            setOf(
                HardwareKeyboardCommand.NewTask,
                HardwareKeyboardCommand.CommandPalette,
                HardwareKeyboardCommand.FocusSearch,
                HardwareKeyboardCommand.ThreadJump1,
                HardwareKeyboardCommand.ThreadJump9,
            ),
            enabled,
        )
        assertFalse(HardwareKeyboardCommand.Back in enabled)
        assertFalse(HardwareKeyboardCommand.Files in enabled)
        assertFalse(HardwareKeyboardCommand.Terminal in enabled)
        assertFalse(HardwareKeyboardCommand.Review in enabled)
        assertFalse(HardwareKeyboardCommand.CopyThreadReference in enabled)
    }

    @Test
    fun nonThreadNonHomeRouteDropsThreadJumpsAndEnablesBack() {
        val context = KeyboardRouteContext(
            atHome = false,
            onThreadRoute = false,
            activeThread = null,
            onTerminalRoute = false,
            canGoBack = true,
            reviewAvailable = true,
        )
        val registered = THREAD_JUMP_COMMANDS.toSet() + HardwareKeyboardCommand.ToggleSidebar

        val enabled = enabledHardwareKeyboardCommands(registered, context)

        assertEquals(
            setOf(
                HardwareKeyboardCommand.NewTask,
                HardwareKeyboardCommand.CommandPalette,
                HardwareKeyboardCommand.Back,
                HardwareKeyboardCommand.ToggleSidebar,
            ),
            enabled,
        )
        for (jump in THREAD_JUMP_COMMANDS) {
            assertFalse(jump in enabled)
        }
    }

    @Test
    fun activeThreadEnablesFilesTerminalReviewCopyAndKeepsThreadJumps() {
        val context = KeyboardRouteContext(
            atHome = false,
            onThreadRoute = true,
            activeThread = threadRef,
            onTerminalRoute = false,
            canGoBack = true,
            reviewAvailable = true,
        )
        val registered = setOf(HardwareKeyboardCommand.ThreadJump2)

        val enabled = enabledHardwareKeyboardCommands(registered, context)

        assertEquals(
            setOf(
                HardwareKeyboardCommand.NewTask,
                HardwareKeyboardCommand.CommandPalette,
                HardwareKeyboardCommand.Back,
                HardwareKeyboardCommand.Files,
                HardwareKeyboardCommand.Terminal,
                HardwareKeyboardCommand.Review,
                HardwareKeyboardCommand.CopyThreadReference,
                HardwareKeyboardCommand.ThreadJump2,
            ),
            enabled,
        )
    }

    @Test
    fun terminalRouteOmitsCopyThreadReference() {
        val context = KeyboardRouteContext(
            atHome = false,
            onThreadRoute = true,
            activeThread = threadRef,
            onTerminalRoute = true,
            canGoBack = true,
            reviewAvailable = true,
        )

        val enabled = enabledHardwareKeyboardCommands(emptySet(), context)

        assertTrue(HardwareKeyboardCommand.Files in enabled)
        assertTrue(HardwareKeyboardCommand.Terminal in enabled)
        assertTrue(HardwareKeyboardCommand.Review in enabled)
        assertFalse(HardwareKeyboardCommand.CopyThreadReference in enabled)
    }

    @Test
    fun unavailableReviewRemovesReviewEvenWhenExplicitlyRegistered() {
        val context = KeyboardRouteContext(
            atHome = false,
            onThreadRoute = true,
            activeThread = threadRef,
            onTerminalRoute = false,
            canGoBack = true,
            reviewAvailable = false,
        )

        val enabled = enabledHardwareKeyboardCommands(
            registered = setOf(HardwareKeyboardCommand.Review),
            context = context,
        )

        assertFalse(HardwareKeyboardCommand.Review in enabled)
        assertTrue(HardwareKeyboardCommand.Files in enabled)
        assertTrue(HardwareKeyboardCommand.Terminal in enabled)
        assertTrue(HardwareKeyboardCommand.CopyThreadReference in enabled)
    }

    @Test
    fun backIsEnabledWhenCanGoBackEvenAtHome() {
        val context = KeyboardRouteContext(
            atHome = true,
            onThreadRoute = false,
            activeThread = null,
            onTerminalRoute = false,
            canGoBack = true,
            reviewAvailable = false,
        )

        val enabled = enabledHardwareKeyboardCommands(emptySet(), context)

        assertTrue(HardwareKeyboardCommand.Back in enabled)
    }

    @Test
    fun keyboardRouteContextDerivesFieldsFromNavigatorStack() {
        val nav = navigator()

        // Home (empty stack).
        val atHome = keyboardRouteContext(nav, reviewAvailable = true)
        assertTrue(atHome.atHome)
        assertFalse(atHome.onThreadRoute)
        assertNull(atHome.activeThread)
        assertFalse(atHome.onTerminalRoute)
        assertFalse(atHome.canGoBack)
        assertTrue(atHome.reviewAvailable)

        // Existing thread.
        nav.selectDetail(GoatRoute.Thread(GoatThreadTarget.Existing(threadRef)))
        val onThread = keyboardRouteContext(nav, reviewAvailable = true)
        assertFalse(onThread.atHome)
        assertTrue(onThread.onThreadRoute)
        assertEquals(threadRef, onThread.activeThread)
        assertFalse(onThread.onTerminalRoute)
        assertTrue(onThread.canGoBack)

        // Thread terminal.
        nav.navigate(GoatRoute.ThreadTerminal(threadRef))
        val onTerminal = keyboardRouteContext(nav, reviewAvailable = false)
        assertFalse(onTerminal.atHome)
        assertTrue(onTerminal.onThreadRoute)
        assertEquals(threadRef, onTerminal.activeThread)
        assertTrue(onTerminal.onTerminalRoute)
        assertTrue(onTerminal.canGoBack)
        assertFalse(onTerminal.reviewAvailable)

        // Draft thread: onThreadRoute is true, but no activeThread ref yet.
        nav.selectDetail(GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft())))
        val onDraft = keyboardRouteContext(nav, reviewAvailable = true)
        assertFalse(onDraft.atHome)
        assertTrue(onDraft.onThreadRoute)
        assertNull(onDraft.activeThread)
        assertFalse(onDraft.onTerminalRoute)
        assertTrue(onDraft.canGoBack)

        // Project-scoped ThreadFiles has no threadRef -> not a thread route.
        nav.navigate(GoatRoute.ThreadFiles(GoatFilesScope(environmentId = "env-1", projectId = "p-1")))
        val onProjectFiles = keyboardRouteContext(nav, reviewAvailable = true)
        assertFalse(onProjectFiles.atHome)
        assertFalse(onProjectFiles.onThreadRoute)
        assertNull(onProjectFiles.activeThread)
        assertFalse(onProjectFiles.onTerminalRoute)
        assertTrue(onProjectFiles.canGoBack)

        // Settings route -> neither Home nor thread route.
        nav.selectSettingsTab()
        val onSettings = keyboardRouteContext(nav, reviewAvailable = true)
        assertFalse(onSettings.atHome)
        assertFalse(onSettings.onThreadRoute)
        assertNull(onSettings.activeThread)
        assertFalse(onSettings.onTerminalRoute)
        assertTrue(onSettings.canGoBack)
    }
}
