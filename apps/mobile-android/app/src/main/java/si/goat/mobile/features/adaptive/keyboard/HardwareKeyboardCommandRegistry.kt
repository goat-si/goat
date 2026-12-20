package si.goat.mobile.features.adaptive.keyboard

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.focus.onFocusChanged

/**
 * Registry of screen-scoped hardware keyboard command handlers and terminal focus state.
 *
 * Port of the imperative handler registry in `apps/mobile/src/features/keyboard/hardwareKeyboardCommands.ts:22-77`
 * and the terminal focus bypass in `native/android/libs/goat-platform-core/src/main/java/si/goat/mobile/platform/GoatKeyboardCommandsCore.kt:14-26, 69-73`.
 */
class HardwareKeyboardCommandRegistry {
    private class Registration(
        val sequence: Long,
        val priority: Int,
        val handler: (HardwareKeyboardCommand) -> Boolean,
    )

    private var nextSequence = 0L
    private val registrations = LinkedHashMap<HardwareKeyboardCommand, MutableList<Registration>>()
    private val terminalFocusTokens = LinkedHashSet<Any>()

    /**
     * Snapshot-backed set of commands with at least one active handler.
     * Mirrors `getRegisteredHardwareKeyboardCommands` + `subscribeToHardwareKeyboardCommandRegistrations`
     * (`hardwareKeyboardCommands.ts:53-64`).
     */
    var registeredCommands: Set<HardwareKeyboardCommand> by mutableStateOf(emptySet())
        private set

    private var _terminalFocused: Boolean by mutableStateOf(false)

    /**
     * Snapshot-backed flag indicating whether a terminal surface currently holds focus.
     * While `true`, [HardwareKeyboardCommandHost] lets every hardware key through to the terminal
     * instead of intercepting app shortcuts (`GoatKeyboardCommandsCore.kt:69-73`).
     */
    var terminalFocused: Boolean
        get() = _terminalFocused
        set(value) {
            if (!value) terminalFocusTokens.clear()
            _terminalFocused = value
        }

    /**
     * Registers [handler] for all distinct commands in [commands] at [priority] (higher wins).
     * Returns an idempotent unregister callback (`hardwareKeyboardCommands.ts:29-51`).
     */
    fun register(
        commands: Collection<HardwareKeyboardCommand>,
        priority: Int = 0,
        handler: (HardwareKeyboardCommand) -> Boolean,
    ): () -> Unit {
        val distinctCommands = commands.toSet()
        if (distinctCommands.isEmpty()) return {}
        val entry = Registration(
            sequence = ++nextSequence,
            priority = priority,
            handler = handler,
        )
        for (command in distinctCommands) {
            registrations.getOrPut(command) { mutableListOf() }.add(entry)
        }
        syncRegisteredCommands()
        var active = true
        return {
            if (active) {
                active = false
                for (command in distinctCommands) {
                    val bucket = registrations[command] ?: continue
                    bucket.remove(entry)
                    if (bucket.isEmpty()) {
                        registrations.remove(command)
                    }
                }
                syncRegisteredCommands()
            }
        }
    }

    /**
     * Dispatches [command] to registered handlers in RN priority order:
     * higher [priority] first, newest registration first within the same priority.
     * The first handler returning `true` wins (`hardwareKeyboardCommands.ts:66-77`).
     */
    fun dispatch(command: HardwareKeyboardCommand): Boolean {
        val bucket = registrations[command] ?: return false
        val ordered = bucket.sortedWith(
            compareByDescending<Registration> { it.priority }
                .thenByDescending { it.sequence },
        )
        for (entry in ordered) {
            if (entry.handler(command)) return true
        }
        return false
    }

    /**
     * Tracks terminal focus per composable instance so overlapping terminals or disposing an
     * unfocused terminal cannot clobber another focused terminal's capture state.
     */
    internal fun setTerminalFocusCaptured(token: Any, focused: Boolean) {
        val changed = if (focused) {
            terminalFocusTokens.add(token)
        } else {
            terminalFocusTokens.remove(token)
        }
        if (changed) {
            _terminalFocused = terminalFocusTokens.isNotEmpty()
        }
    }

    private fun syncRegisteredCommands() {
        val next = registrations.keys.toSet()
        if (next != registeredCommands) {
            registeredCommands = next
        }
    }
}

/**
 * CompositionLocal providing the active [HardwareKeyboardCommandRegistry], or `null` outside a
 * [HardwareKeyboardCommandHost].
 */
val LocalHardwareKeyboardCommands = staticCompositionLocalOf<HardwareKeyboardCommandRegistry?> { null }

/**
 * Registers [handler] for [commands] with [LocalHardwareKeyboardCommands] while in composition.
 *
 * Port of `useHardwareKeyboardCommand` (`apps/mobile/src/features/keyboard/hardwareKeyboardCommands.ts:29-51`).
 * Always invokes the latest [handler] without re-registering when only the lambda changes, and
 * does nothing when no registry is provided.
 */
@Composable
fun HardwareKeyboardCommandEffect(
    commands: List<HardwareKeyboardCommand>,
    priority: Int = 0,
    handler: (HardwareKeyboardCommand) -> Boolean,
) {
    val registry = LocalHardwareKeyboardCommands.current ?: return
    val currentHandler by rememberUpdatedState(handler)
    DisposableEffect(registry, commands, priority) {
        val unregister = if (commands.isEmpty()) {
            null
        } else {
            registry.register(
                commands = commands,
                priority = priority,
                handler = { command -> currentHandler(command) },
            )
        }
        onDispose { unregister?.invoke() }
    }
}

/**
 * Convenience overload of [HardwareKeyboardCommandEffect] for a single [command]
 * (`hardwareKeyboardCommands.ts:29-33`).
 */
@Composable
fun HardwareKeyboardCommandEffect(
    command: HardwareKeyboardCommand,
    priority: Int = 0,
    handler: (HardwareKeyboardCommand) -> Boolean,
) {
    HardwareKeyboardCommandEffect(
        commands = listOf(command),
        priority = priority,
        handler = handler,
    )
}

/**
 * Marks a terminal subtree as capturing hardware keys while it (or any focusable child within it)
 * holds focus, releasing capture when focus leaves or the modifier leaves composition.
 *
 * Compose equivalent of `GoatKeyboardCommandsDispatcher.isFocusedInTerminal`
 * (`native/android/libs/goat-platform-core/src/main/java/si/goat/mobile/platform/GoatKeyboardCommandsCore.kt:14-26`).
 */
fun Modifier.capturesHardwareKeys(registry: HardwareKeyboardCommandRegistry): Modifier =
    composed {
        val token = remember { Any() }
        DisposableEffect(registry, token) {
            onDispose {
                registry.setTerminalFocusCaptured(token, focused = false)
            }
        }
        onFocusChanged { focusState ->
            registry.setTerminalFocusCaptured(token, focused = focusState.hasFocus)
        }
    }
