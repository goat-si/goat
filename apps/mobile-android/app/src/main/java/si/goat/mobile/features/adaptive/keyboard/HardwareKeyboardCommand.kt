package si.goat.mobile.features.adaptive.keyboard

/**
 * Hardware keyboard commands recognized by the Android workspace.
 *
 * Wire strings match React Native's `HardwareKeyboardCommand` union
 * (`apps/mobile/src/features/keyboard/hardwareKeyboardCommands.ts:4-18`) and
 * `THREAD_JUMP_KEYBINDING_COMMANDS` (`packages/contracts/src/keybindings.ts:10-21`),
 * and the Android platform dispatcher (`native/android/libs/goat-platform-core/.../GoatKeyboardCommandsCore.kt:28-62`).
 */
enum class HardwareKeyboardCommand(val wire: String) {
    CommandPalette("commandPalette"),
    PaletteNext("paletteNext"),
    PalettePrevious("palettePrevious"),
    PaletteDismiss("paletteDismiss"),
    NewTask("newTask"),
    FocusSearch("focusSearch"),
    Back("back"),
    Files("files"),
    Terminal("terminal"),
    Review("review"),
    CopyThreadReference("copyThreadReference"),
    ToggleSidebar("toggleSidebar"),
    CycleHost("cycleHost"),
    ThreadJump1("thread.jump.1"),
    ThreadJump2("thread.jump.2"),
    ThreadJump3("thread.jump.3"),
    ThreadJump4("thread.jump.4"),
    ThreadJump5("thread.jump.5"),
    ThreadJump6("thread.jump.6"),
    ThreadJump7("thread.jump.7"),
    ThreadJump8("thread.jump.8"),
    ThreadJump9("thread.jump.9"),
    ;

    /** True for `thread.jump.1`..`thread.jump.9` (`HardwareKeyboardCommandProvider.tsx:151`). */
    val isThreadJump: Boolean
        get() = threadJumpIndex(this) >= 0

    companion object {
        private val byWire: Map<String, HardwareKeyboardCommand> =
            entries.associateBy { it.wire }

        /** Resolves an RN wire command string, or null if unknown. */
        fun fromWire(wire: String): HardwareKeyboardCommand? = byWire[wire]
    }
}

/**
 * Ordered list of thread-jump shortcut commands (`thread.jump.1`..`thread.jump.9`).
 * Port of `THREAD_JUMP_KEYBINDING_COMMANDS` (`packages/contracts/src/keybindings.ts:10-20`).
 */
val THREAD_JUMP_COMMANDS: List<HardwareKeyboardCommand> = listOf(
    HardwareKeyboardCommand.ThreadJump1,
    HardwareKeyboardCommand.ThreadJump2,
    HardwareKeyboardCommand.ThreadJump3,
    HardwareKeyboardCommand.ThreadJump4,
    HardwareKeyboardCommand.ThreadJump5,
    HardwareKeyboardCommand.ThreadJump6,
    HardwareKeyboardCommand.ThreadJump7,
    HardwareKeyboardCommand.ThreadJump8,
    HardwareKeyboardCommand.ThreadJump9,
)

/**
 * Zero-based thread list slot (`0..8`) for a thread-jump command, or `-1` for all other commands.
 * Port of `threadJumpIndex` (`apps/mobile/src/features/keyboard/threadKeyboardShortcuts.ts:13-15`).
 */
fun threadJumpIndex(command: HardwareKeyboardCommand): Int =
    THREAD_JUMP_COMMANDS.indexOf(command)
