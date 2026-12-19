package si.goat.mobile.ui.adaptive.keyboard

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.view.KeyEvent
import android.view.Window
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef

/**
 * Host capabilities that gate which built-in hardware keyboard commands are enabled and executable
 * based on available callbacks and registered [GoatNavigator] destinations.
 */
data class HardwareKeyboardHostCapabilities(
    val canCreateNewTask: Boolean = true,
    val canCopyThreadReference: Boolean = true,
    val canOpenFiles: Boolean = true,
    val canOpenTerminal: Boolean = true,
    val canOpenReview: Boolean = true,
)

/**
 * Resolved outcome of a hardware keyboard command inside [HardwareKeyboardCommandHost].
 * Mirrors the branches of `onCommand` in
 * `apps/mobile/src/features/keyboard/HardwareKeyboardCommandProvider.tsx:166-226`.
 */
sealed interface HardwareKeyboardAction {
    data object HandledByRegistry : HardwareKeyboardAction
    data object OpenPalette : HardwareKeyboardAction
    data object NewTask : HardwareKeyboardAction
    data object GoBack : HardwareKeyboardAction
    data class Navigate(val route: GoatRoute) : HardwareKeyboardAction
    data class CopyThreadReference(val ref: GoatThreadRef) : HardwareKeyboardAction
    data object None : HardwareKeyboardAction
}

/**
 * Applies host callback and destination-registration availability on top of
 * [enabledHardwareKeyboardCommands] so unavailable shortcuts are not advertised or consumed.
 */
fun hostEnabledHardwareKeyboardCommands(
    registered: Set<HardwareKeyboardCommand>,
    context: KeyboardRouteContext,
    capabilities: HardwareKeyboardHostCapabilities,
): Set<HardwareKeyboardCommand> {
    val commands = enabledHardwareKeyboardCommands(
        registered = registered,
        context = context.copy(reviewAvailable = context.reviewAvailable && capabilities.canOpenReview),
    ).toMutableSet()
    if (!capabilities.canCreateNewTask) {
        commands.remove(HardwareKeyboardCommand.NewTask)
    }
    if (!capabilities.canCopyThreadReference) {
        commands.remove(HardwareKeyboardCommand.CopyThreadReference)
    }
    if (!capabilities.canOpenFiles) {
        commands.remove(HardwareKeyboardCommand.Files)
    }
    if (!capabilities.canOpenTerminal) {
        commands.remove(HardwareKeyboardCommand.Terminal)
    }
    if (!capabilities.canOpenReview) {
        commands.remove(HardwareKeyboardCommand.Review)
    }
    return commands
}

/**
 * Pure decision function for host command handling, matching the precedence order of `onCommand`
 * in `apps/mobile/src/features/keyboard/HardwareKeyboardCommandProvider.tsx:166-226`:
 * 1. `review` when review is unavailable -> [HardwareKeyboardAction.None] (before registry dispatch).
 * 2. `commandPalette` -> [HardwareKeyboardAction.OpenPalette].
 * 3. [dispatchRegistered] -> [HardwareKeyboardAction.HandledByRegistry] if a registered handler consumes it.
 * 4. Built-in host actions: `newTask`, `back` (no-op at Home), `files`/`terminal`/`review`
 *    (unless already on that route), and `copyThreadReference` (unless on the terminal route).
 */
fun resolveHardwareKeyboardAction(
    command: HardwareKeyboardCommand,
    topRoute: GoatRoute?,
    context: KeyboardRouteContext,
    capabilities: HardwareKeyboardHostCapabilities = HardwareKeyboardHostCapabilities(),
    dispatchRegistered: (HardwareKeyboardCommand) -> Boolean,
): HardwareKeyboardAction {
    if (command == HardwareKeyboardCommand.Review && (!context.reviewAvailable || !capabilities.canOpenReview)) {
        return HardwareKeyboardAction.None
    }
    if (command == HardwareKeyboardCommand.CommandPalette) {
        return HardwareKeyboardAction.OpenPalette
    }
    if (dispatchRegistered(command)) {
        return HardwareKeyboardAction.HandledByRegistry
    }
    return when (command) {
        HardwareKeyboardCommand.NewTask -> {
            if (capabilities.canCreateNewTask) {
                HardwareKeyboardAction.NewTask
            } else {
                HardwareKeyboardAction.None
            }
        }
        HardwareKeyboardCommand.Back -> {
            if (!context.atHome && context.canGoBack) {
                HardwareKeyboardAction.GoBack
            } else {
                HardwareKeyboardAction.None
            }
        }
        HardwareKeyboardCommand.Files -> {
            val ref = context.activeThread
            if (ref != null && capabilities.canOpenFiles && topRoute !is GoatRoute.ThreadFiles) {
                HardwareKeyboardAction.Navigate(
                    GoatRoute.ThreadFiles(
                        GoatFilesScope(
                            environmentId = ref.environmentId,
                            threadId = ref.threadId,
                        ),
                    ),
                )
            } else {
                HardwareKeyboardAction.None
            }
        }
        HardwareKeyboardCommand.Terminal -> {
            val ref = context.activeThread
            if (ref != null && capabilities.canOpenTerminal && topRoute !is GoatRoute.ThreadTerminal) {
                HardwareKeyboardAction.Navigate(GoatRoute.ThreadTerminal(ref))
            } else {
                HardwareKeyboardAction.None
            }
        }
        HardwareKeyboardCommand.Review -> {
            val ref = context.activeThread
            if (ref != null && topRoute !is GoatRoute.ThreadReview) {
                HardwareKeyboardAction.Navigate(GoatRoute.ThreadReview(ref))
            } else {
                HardwareKeyboardAction.None
            }
        }
        HardwareKeyboardCommand.CopyThreadReference -> {
            val ref = context.activeThread
            if (ref != null && !context.onTerminalRoute && capabilities.canCopyThreadReference) {
                HardwareKeyboardAction.CopyThreadReference(ref)
            } else {
                HardwareKeyboardAction.None
            }
        }
        else -> HardwareKeyboardAction.None
    }
}

/**
 * Runs the full hardware key dispatch pipeline for [chord] against [navigator] and [registry].
 *
 * Returns `true` when an enabled command matched and was handled (consuming the key event), or
 * `false` while [HardwareKeyboardCommandRegistry.terminalFocused] is `true` or when no enabled
 * command matches (`GoatKeyboardCommandsCore.kt:64-77`, `HardwareKeyboardCommandProvider.tsx:145-226`).
 */
fun handleHardwareKeyChord(
    chord: HardwareKeyChord,
    navigator: GoatNavigator,
    registry: HardwareKeyboardCommandRegistry,
    onNewTask: (() -> Unit)?,
    onOpenPalette: () -> Unit,
    onCopyThreadReference: ((GoatThreadRef) -> Unit)?,
): Boolean {
    if (registry.terminalFocused) return false
    val canOpenReview = navigator.canOpen(GoatRouteName.ThreadReview)
    val capabilities = HardwareKeyboardHostCapabilities(
        canCreateNewTask = onNewTask != null,
        canCopyThreadReference = onCopyThreadReference != null,
        canOpenFiles = navigator.canOpen(GoatRouteName.ThreadFiles),
        canOpenTerminal = navigator.canOpen(GoatRouteName.ThreadTerminal),
        canOpenReview = canOpenReview,
    )
    val context = keyboardRouteContext(
        navigator = navigator,
        reviewAvailable = canOpenReview,
    )
    val enabled = hostEnabledHardwareKeyboardCommands(
        registered = registry.registeredCommands,
        context = context,
        capabilities = capabilities,
    )
    val command = commandFor(chord, enabled) ?: return false
    when (
        val action = resolveHardwareKeyboardAction(
            command = command,
            topRoute = navigator.topRoute,
            context = context,
            capabilities = capabilities,
            dispatchRegistered = registry::dispatch,
        )
    ) {
        HardwareKeyboardAction.OpenPalette -> onOpenPalette()
        HardwareKeyboardAction.HandledByRegistry -> Unit
        HardwareKeyboardAction.NewTask -> onNewTask?.invoke()
        HardwareKeyboardAction.GoBack -> navigator.goBack()
        is HardwareKeyboardAction.Navigate -> navigator.navigate(action.route)
        is HardwareKeyboardAction.CopyThreadReference -> onCopyThreadReference?.invoke(action.ref)
        HardwareKeyboardAction.None -> Unit
    }
    return true
}

/**
 * Provides [LocalHardwareKeyboardCommands] and intercepts workspace hardware keyboard shortcuts before any view
 * sees them, whether or not a view has focus: RN's GoatKeyboardCommands view overrides dispatchKeyEvent above the
 * whole app, and Compose only delivers key events to a focused node, so the host wraps the activity window's
 * key dispatch while it is composed and restores it afterwards.
 *
 * Port of `HardwareKeyboardCommandProvider` + `GoatKeyboardCommands`
 * (`apps/mobile/src/features/keyboard/HardwareKeyboardCommandProvider.tsx:80-241`,
 * `native/android/libs/goat-platform-core/src/main/java/si/goat/mobile/platform/GoatKeyboardCommandsCore.kt:64-91`).
 */
@Composable
fun HardwareKeyboardCommandHost(
    navigator: GoatNavigator,
    registry: HardwareKeyboardCommandRegistry,
    onNewTask: (() -> Unit)?,
    onOpenPalette: () -> Unit,
    onCopyThreadReference: ((GoatThreadRef) -> Unit)?,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    val currentOnNewTask by rememberUpdatedState(onNewTask)
    val currentOnOpenPalette by rememberUpdatedState(onOpenPalette)
    val currentOnCopyThreadReference by rememberUpdatedState(onCopyThreadReference)
    val window = LocalContext.current.findActivity()?.window
    DisposableEffect(window, navigator, registry) {
        val original = window?.callback
        val wrapper = original?.let { delegate ->
            KeyInterceptingWindowCallback(delegate) { event ->
                handleHardwareKeyChord(
                    chord = toHardwareKeyChord(event),
                    navigator = navigator,
                    registry = registry,
                    onNewTask = currentOnNewTask,
                    onOpenPalette = currentOnOpenPalette,
                    onCopyThreadReference = currentOnCopyThreadReference,
                )
            }
        }
        if (window != null && wrapper != null) window.callback = wrapper
        onDispose {
            if (window != null && wrapper != null && window.callback === wrapper) window.callback = original
        }
    }

    CompositionLocalProvider(LocalHardwareKeyboardCommands provides registry) {
        Box(modifier = modifier) {
            content()
        }
    }
}

/** The window's own callback, except that a key event [intercept] handles never reaches the views. */
private class KeyInterceptingWindowCallback(
    private val delegate: Window.Callback,
    private val intercept: (KeyEvent) -> Boolean,
) : Window.Callback by delegate {
    override fun dispatchKeyEvent(event: KeyEvent): Boolean = intercept(event) || delegate.dispatchKeyEvent(event)
}

private tailrec fun Context.findActivity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivity()
    else -> null
}
