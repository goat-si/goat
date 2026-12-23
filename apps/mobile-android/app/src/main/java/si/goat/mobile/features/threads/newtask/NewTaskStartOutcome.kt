package si.goat.mobile.features.threads.newtask

import java.util.UUID
import si.goat.mobile.navigation.GoatThreadRef

/** How a send ended: the new thread, a refusal to show, or nothing to do (blocked or empty). */
sealed interface NewTaskStartOutcome {
    data class Started(val thread: GoatThreadRef) : NewTaskStartOutcome
    /** [retry] when the machine was unreachable or an upload failed: the same start may work later. */
    data class Refused(val title: String, val message: String, val retry: Boolean = false, val uploadFailed: Boolean = false) : NewTaskStartOutcome

    /** The machine is offline: the message waits in the outbox. */
    data object Queued : NewTaskStartOutcome
    data object Ignored : NewTaskStartOutcome
}

/** Shown when a start was sent, its answer never came and the machine may no longer recognise a repeat. */
internal const val MAYBE_STARTED = "This task may already have started. Check Threads before you send it again."

/** Whether the start is on its way to the machine and can no longer be stopped. */
internal val NewTaskDraftState.isBeingSent: Boolean get() = submitting && sent != null

internal fun NewTaskDraftState.withoutPendingStart() = copy(sent = null, startKey = UUID.randomUUID().toString())
