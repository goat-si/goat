package si.goat.mobile.ui.adaptive.keyboard

import android.view.KeyEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyChord
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardAction
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommand
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommandRegistry
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardHostCapabilities
import si.goat.mobile.features.adaptive.keyboard.KeyboardRouteContext
import si.goat.mobile.features.adaptive.keyboard.handleHardwareKeyChord
import si.goat.mobile.features.adaptive.keyboard.hostEnabledHardwareKeyboardCommands
import si.goat.mobile.features.adaptive.keyboard.resolveHardwareKeyboardAction

/**
 * Pure JVM tests for [resolveHardwareKeyboardAction], [hostEnabledHardwareKeyboardCommands],
 * and [handleHardwareKeyChord].
 * Mirrors `onCommand` in
 * `apps/mobile/src/features/keyboard/HardwareKeyboardCommandProvider.tsx:145-226`.
 */
class HardwareKeyboardActionTest {
    private val threadRef = GoatThreadRef(environmentId = "env-1", threadId = "t-1")
    private val threadRoute = GoatRoute.Thread(GoatThreadTarget.Existing(threadRef))
    private val threadContext = KeyboardRouteContext(
        atHome = false,
        onThreadRoute = true,
        activeThread = threadRef,
        onTerminalRoute = false,
        canGoBack = true,
        reviewAvailable = true,
    )
    private val homeContext = KeyboardRouteContext(
        atHome = true,
        onThreadRoute = false,
        activeThread = null,
        onTerminalRoute = false,
        canGoBack = false,
        reviewAvailable = true,
    )

    private fun navigator(vararg missing: GoatRouteName): GoatNavigator {
        val registry = GoatDestinationRegistry()
        GoatRouteName.entries.filter { it !in missing }.forEach { registry.register(it) { } }
        return GoatNavigator(
            state = GoatNavigationState(),
            registry = registry,
            onUnregisteredRoute = { throw AssertionError("Unexpected unregistered route: $it") },
        )
    }

    @Test
    fun commandPaletteWinsBeforeRegistryDispatch() {
        var registryCalled = false
        val action = resolveHardwareKeyboardAction(
            command = HardwareKeyboardCommand.CommandPalette,
            topRoute = threadRoute,
            context = threadContext,
            dispatchRegistered = {
                registryCalled = true
                true
            },
        )
        assertEquals(HardwareKeyboardAction.OpenPalette, action)
        assertFalse(registryCalled)
    }

    @Test
    fun unavailableReviewReturnsNoneBeforeRegistryDispatch() {
        var registryCalled = false
        val action = resolveHardwareKeyboardAction(
            command = HardwareKeyboardCommand.Review,
            topRoute = threadRoute,
            context = threadContext.copy(reviewAvailable = false),
            dispatchRegistered = {
                registryCalled = true
                true
            },
        )
        assertEquals(HardwareKeyboardAction.None, action)
        assertFalse(registryCalled)
    }

    @Test
    fun registryDispatchWinsOverBuiltinActionsAndFallsThroughWhenUnhandled() {
        val handled = resolveHardwareKeyboardAction(
            command = HardwareKeyboardCommand.Back,
            topRoute = threadRoute,
            context = threadContext,
            dispatchRegistered = { true },
        )
        assertEquals(HardwareKeyboardAction.HandledByRegistry, handled)

        val fallthrough = resolveHardwareKeyboardAction(
            command = HardwareKeyboardCommand.Back,
            topRoute = threadRoute,
            context = threadContext,
            dispatchRegistered = { false },
        )
        assertEquals(HardwareKeyboardAction.GoBack, fallthrough)
    }

    @Test
    fun resolvesBuiltinActionsAndSuppressesDuplicatesOrUnavailableTargets() {
        // NewTask
        assertEquals(
            HardwareKeyboardAction.NewTask,
            resolveHardwareKeyboardAction(
                command = HardwareKeyboardCommand.NewTask,
                topRoute = null,
                context = homeContext,
                dispatchRegistered = { false },
            ),
        )
        assertEquals(
            HardwareKeyboardAction.None,
            resolveHardwareKeyboardAction(
                command = HardwareKeyboardCommand.NewTask,
                topRoute = null,
                context = homeContext,
                capabilities = HardwareKeyboardHostCapabilities(canCreateNewTask = false),
                dispatchRegistered = { false },
            ),
        )

        // Back does nothing at Home.
        assertEquals(
            HardwareKeyboardAction.None,
            resolveHardwareKeyboardAction(
                command = HardwareKeyboardCommand.Back,
                topRoute = null,
                context = homeContext,
                dispatchRegistered = { false },
            ),
        )

        // Files
        val expectedFilesRoute = GoatRoute.ThreadFiles(
            GoatFilesScope(environmentId = threadRef.environmentId, threadId = threadRef.threadId),
        )
        assertEquals(
            HardwareKeyboardAction.Navigate(expectedFilesRoute),
            resolveHardwareKeyboardAction(
                command = HardwareKeyboardCommand.Files,
                topRoute = threadRoute,
                context = threadContext,
                dispatchRegistered = { false },
            ),
        )
        assertEquals(
            HardwareKeyboardAction.None,
            resolveHardwareKeyboardAction(
                command = HardwareKeyboardCommand.Files,
                topRoute = expectedFilesRoute,
                context = threadContext,
                dispatchRegistered = { false },
            ),
        )
        assertEquals(
            HardwareKeyboardAction.None,
            resolveHardwareKeyboardAction(
                command = HardwareKeyboardCommand.Files,
                topRoute = threadRoute,
                context = threadContext,
                capabilities = HardwareKeyboardHostCapabilities(canOpenFiles = false),
                dispatchRegistered = { false },
            ),
        )

        // Terminal
        val expectedTerminalRoute = GoatRoute.ThreadTerminal(threadRef)
        assertEquals(
            HardwareKeyboardAction.Navigate(expectedTerminalRoute),
            resolveHardwareKeyboardAction(
                command = HardwareKeyboardCommand.Terminal,
                topRoute = threadRoute,
                context = threadContext,
                dispatchRegistered = { false },
            ),
        )
        assertEquals(
            HardwareKeyboardAction.None,
            resolveHardwareKeyboardAction(
                command = HardwareKeyboardCommand.Terminal,
                topRoute = expectedTerminalRoute,
                context = threadContext.copy(onTerminalRoute = true),
                dispatchRegistered = { false },
            ),
        )

        // Review
        val expectedReviewRoute = GoatRoute.ThreadReview(threadRef)
        assertEquals(
            HardwareKeyboardAction.Navigate(expectedReviewRoute),
            resolveHardwareKeyboardAction(
                command = HardwareKeyboardCommand.Review,
                topRoute = threadRoute,
                context = threadContext,
                dispatchRegistered = { false },
            ),
        )
        assertEquals(
            HardwareKeyboardAction.None,
            resolveHardwareKeyboardAction(
                command = HardwareKeyboardCommand.Review,
                topRoute = expectedReviewRoute,
                context = threadContext,
                dispatchRegistered = { false },
            ),
        )

        // CopyThreadReference
        assertEquals(
            HardwareKeyboardAction.CopyThreadReference(threadRef),
            resolveHardwareKeyboardAction(
                command = HardwareKeyboardCommand.CopyThreadReference,
                topRoute = threadRoute,
                context = threadContext,
                dispatchRegistered = { false },
            ),
        )
        assertEquals(
            HardwareKeyboardAction.None,
            resolveHardwareKeyboardAction(
                command = HardwareKeyboardCommand.CopyThreadReference,
                topRoute = expectedTerminalRoute,
                context = threadContext.copy(onTerminalRoute = true),
                dispatchRegistered = { false },
            ),
        )
        assertEquals(
            HardwareKeyboardAction.None,
            resolveHardwareKeyboardAction(
                command = HardwareKeyboardCommand.CopyThreadReference,
                topRoute = threadRoute,
                context = threadContext,
                capabilities = HardwareKeyboardHostCapabilities(canCopyThreadReference = false),
                dispatchRegistered = { false },
            ),
        )
    }

    @Test
    fun hostEnabledCommandsRespectCallbacksAndRegisteredDestinations() {
        val enabled = hostEnabledHardwareKeyboardCommands(
            registered = setOf(HardwareKeyboardCommand.FocusSearch),
            context = threadContext,
            capabilities = HardwareKeyboardHostCapabilities(
                canCreateNewTask = false,
                canCopyThreadReference = false,
                canOpenFiles = false,
                canOpenTerminal = true,
                canOpenReview = false,
            ),
        )
        assertEquals(
            setOf(
                HardwareKeyboardCommand.CommandPalette,
                HardwareKeyboardCommand.FocusSearch,
                HardwareKeyboardCommand.Back,
                HardwareKeyboardCommand.Terminal,
            ),
            enabled,
        )
    }

    @Test
    fun handleHardwareKeyChordBypassesAllShortcutsWhileTerminalFocused() {
        val nav = navigator()
        nav.selectDetail(threadRoute)
        val registry = HardwareKeyboardCommandRegistry().apply {
            terminalFocused = true
        }
        var paletteOpened = 0
        var newTasks = 0

        assertFalse(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_K, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = null,
                onGoBack = { nav.goBack() },
            ),
        )
        assertFalse(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_N, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = null,
                onGoBack = { nav.goBack() },
            ),
        )
        assertFalse(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_LEFT_BRACKET, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = null,
                onGoBack = { nav.goBack() },
            ),
        )
        assertEquals(0, paletteOpened)
        assertEquals(0, newTasks)
        assertEquals(threadRoute, nav.topRoute)
    }

    @Test
    fun handleHardwareKeyChordExecutesNavigationCallbacksAndRegistryHandlers() {
        val nav = navigator(GoatRouteName.ThreadReview)
        val registry = HardwareKeyboardCommandRegistry()
        var paletteOpened = 0
        var newTasks = 0
        val copiedRefs = mutableListOf<GoatThreadRef>()
        val searchCalls = mutableListOf<HardwareKeyboardCommand>()

        registry.register(listOf(HardwareKeyboardCommand.FocusSearch)) { cmd ->
            searchCalls += cmd
            true
        }

        // At Home: Back is not enabled, Ctrl+N works when callback provided, Ctrl+K opens palette.
        assertFalse(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_LEFT_BRACKET, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertFalse(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_N, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = null,
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertTrue(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_N, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertTrue(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_K, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertTrue(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_F, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertEquals(1, newTasks)
        assertEquals(1, paletteOpened)
        assertEquals(listOf(HardwareKeyboardCommand.FocusSearch), searchCalls)

        // Open a thread: Files & Terminal navigate, unregistered Review does not consume, Copy fires.
        nav.selectDetail(threadRoute)
        assertFalse(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_R, ctrl = true, shift = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertTrue(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_C, ctrl = true, shift = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertEquals(listOf(threadRef), copiedRefs)

        assertTrue(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_F, ctrl = true, shift = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertEquals(
            GoatRoute.ThreadFiles(GoatFilesScope(environmentId = "env-1", threadId = "t-1")),
            nav.topRoute,
        )

        // Pressing Ctrl+Shift+F again while on ThreadFiles consumes without pushing again.
        val stackSizeOnFiles = nav.stack.size
        assertTrue(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_F, ctrl = true, shift = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertEquals(stackSizeOnFiles, nav.stack.size)

        // Navigate to terminal, verify CopyThreadReference is disabled there, then Back pops.
        assertTrue(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_T, ctrl = true, shift = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertEquals(GoatRoute.ThreadTerminal(threadRef), nav.topRoute)
        assertFalse(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_C, ctrl = true, shift = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertEquals(1, copiedRefs.size)

        assertTrue(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_LEFT_BRACKET, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertEquals(GoatRouteName.ThreadFiles, nav.topRoute?.name)
    }
}
