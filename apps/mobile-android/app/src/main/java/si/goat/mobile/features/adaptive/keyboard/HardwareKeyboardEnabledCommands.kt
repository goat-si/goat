package si.goat.mobile.features.adaptive.keyboard

import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef

/**
 * Navigation snapshot used to determine which hardware keyboard commands are currently enabled
 * and how host-level commands resolve.
 *
 * Models the route inputs to the `enabledCommands` memo in
 * `apps/mobile/src/features/keyboard/HardwareKeyboardCommandProvider.tsx:86-163`.
 */
data class KeyboardRouteContext(
    val atHome: Boolean,
    val onThreadRoute: Boolean,
    val activeThread: GoatThreadRef?,
    val onTerminalRoute: Boolean,
    val canGoBack: Boolean,
    val reviewAvailable: Boolean,
)

/**
 * Computes the enabled hardware keyboard command set from screen-registered commands and the
 * active route context.
 *
 * Exact port of `enabledCommands` in
 * `apps/mobile/src/features/keyboard/HardwareKeyboardCommandProvider.tsx:145-163`:
 * - `newTask` and `commandPalette` are always added.
 * - `thread.jump.1`..`thread.jump.9` remain enabled only at Home or on a thread route.
 * - `back` is enabled when not at Home or when the stack can go back.
 * - With an active thread: `files` and `terminal` are enabled; `review` is enabled only when
 *   [KeyboardRouteContext.reviewAvailable] is `true`; `copyThreadReference` is enabled unless on
 *   the terminal route.
 * - When [KeyboardRouteContext.reviewAvailable] is `false`, `review` is always removed even if
 *   present in [registered].
 */
fun enabledHardwareKeyboardCommands(
    registered: Set<HardwareKeyboardCommand>,
    context: KeyboardRouteContext,
): Set<HardwareKeyboardCommand> {
    val commands = registered.toMutableSet()
    commands.add(HardwareKeyboardCommand.NewTask)
    commands.add(HardwareKeyboardCommand.CommandPalette)
    if (!context.atHome && !context.onThreadRoute) {
        commands.removeAll { it.isThreadJump }
    }
    if (!context.atHome || context.canGoBack) {
        commands.add(HardwareKeyboardCommand.Back)
    }
    if (context.activeThread != null) {
        commands.add(HardwareKeyboardCommand.Files)
        commands.add(HardwareKeyboardCommand.Terminal)
        if (context.reviewAvailable) {
            commands.add(HardwareKeyboardCommand.Review)
        }
        if (!context.onTerminalRoute) {
            commands.add(HardwareKeyboardCommand.CopyThreadReference)
        }
    }
    if (!context.reviewAvailable) {
        commands.remove(HardwareKeyboardCommand.Review)
    }
    return commands
}

/**
 * Builds a [KeyboardRouteContext] from [navigator]'s current stack and top route.
 *
 * Mirrors `pathname === "/"`, `pathname.startsWith("/threads/")`, `parseActiveThreadPath(pathname)`,
 * `pathname.split("/")[4] === "terminal"`, and `navigation.canGoBack()` in
 * `apps/mobile/src/features/keyboard/HardwareKeyboardCommandProvider.tsx:86, 149-160`.
 */
fun keyboardRouteContext(
    navigator: GoatNavigator,
    reviewAvailable: Boolean,
): KeyboardRouteContext {
    val stack = navigator.stack
    val topRoute = navigator.topRoute
    val activeThread = topRoute?.threadRef
    return KeyboardRouteContext(
        atHome = stack.isEmpty(),
        onThreadRoute = activeThread != null || topRoute is GoatRoute.Thread,
        activeThread = activeThread,
        onTerminalRoute = topRoute is GoatRoute.ThreadTerminal,
        canGoBack = stack.isNotEmpty(),
        reviewAvailable = reviewAvailable,
    )
}
