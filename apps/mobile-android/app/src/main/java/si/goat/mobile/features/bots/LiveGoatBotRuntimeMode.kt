package si.goat.mobile.features.bots

import si.goat.mobile.features.threads.ComposerRuntimeMode
import si.goat.mobile.features.threads.ComposerSelection

/** The permission mode of a bot chat: what it is now, and what a pick in the model picker changes. */
internal object LiveGoatBotRuntimeMode {
    /** The main chat runs with the bot's own mode, another chat with its thread's. A bot that names none has the host default. */
    fun current(isPrimary: Boolean, profile: LiveBotProfile?, thread: ComposerSelection?): ComposerRuntimeMode {
        val ofBot = ComposerRuntimeMode.fromRaw(profile?.runtimeMode)
        val ofThread = ComposerRuntimeMode.fromRaw(thread?.runtimeMode)
        return (if (isPrimary) ofBot ?: ofThread else ofThread ?: ofBot) ?: ComposerRuntimeMode.DEFAULT
    }

    fun same(a: String?, b: String?): Boolean =
        (ComposerRuntimeMode.fromRaw(a) ?: ComposerRuntimeMode.DEFAULT) == (ComposerRuntimeMode.fromRaw(b) ?: ComposerRuntimeMode.DEFAULT)

    data class Plan(val mode: ComposerRuntimeMode, val changed: Boolean)

    /**
     * A mode is sent only when the person changed it. [pending] is a pick the computer has not reported back yet, so going
     * back to the old mode right after counts as a change too.
     */
    fun plan(requested: String?, current: ComposerRuntimeMode, pending: String?): Plan {
        val shown = ComposerRuntimeMode.fromRaw(pending) ?: current
        val wanted = ComposerRuntimeMode.fromRaw(requested) ?: shown
        return Plan(wanted, changed = wanted != current || wanted != shown)
    }
}
