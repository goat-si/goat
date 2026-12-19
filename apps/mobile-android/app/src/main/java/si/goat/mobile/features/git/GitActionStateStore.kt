package si.goat.mobile.features.git

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.navigation.GoatThreadRef

/**
 * Mirrors RN `GitActionResultNotification` (`state/use-vcs-action-state.ts:15-20`).
 */
data class GitActionNotification(
    val isError: Boolean,
    val title: String,
    val description: String? = null,
    val prUrl: String? = null,
)

/**
 * Shared thread-scoped Git action state mirroring RN `use-vcs-action-state.ts` +
 * `use-selected-thread-git-state.ts`:
 * - Tracks the active `gitOperationLabel` per `(environmentId, threadId)` so all Git sheets stay in sync.
 * - Tracks the latest failure/success notification per thread (`GitActionFailure` only shows errors for its own thread).
 * - Exposes a monotonic `statusRevision` per thread so `GitOverview` refreshes after a child sheet mutates Git.
 */
object GitActionStateStore {
    data class Snapshot(
        val operationLabels: Map<GoatThreadRef, String> = emptyMap(),
        val notifications: Map<GoatThreadRef, GitActionNotification> = emptyMap(),
        val statusRevisions: Map<GoatThreadRef, Long> = emptyMap(),
    )

    private val _state = MutableStateFlow(Snapshot())
    val state: StateFlow<Snapshot> = _state.asStateFlow()

    fun operationLabelFor(ref: GoatThreadRef): String? = _state.value.operationLabels[ref]

    fun notificationFor(ref: GoatThreadRef): GitActionNotification? = _state.value.notifications[ref]

    fun beginOperation(ref: GoatThreadRef, label: String) {
        _state.update { current ->
            current.copy(
                operationLabels = current.operationLabels + (ref to label),
                notifications = current.notifications - ref,
            )
        }
    }

    fun endOperation(ref: GoatThreadRef) {
        _state.update { current ->
            current.copy(operationLabels = current.operationLabels - ref)
        }
    }

    fun showResult(ref: GoatThreadRef, notification: GitActionNotification) {
        _state.update { current ->
            current.copy(notifications = current.notifications + (ref to notification))
        }
    }

    fun showError(ref: GoatThreadRef, description: String, title: String = "Git action failed") {
        showResult(ref, GitActionNotification(isError = true, title = title, description = description))
    }

    fun dismissNotification(ref: GoatThreadRef) {
        _state.update { current ->
            current.copy(notifications = current.notifications - ref)
        }
    }

    fun bumpStatusRevision(ref: GoatThreadRef) {
        _state.update { current ->
            val next = (current.statusRevisions[ref] ?: 0L) + 1L
            current.copy(statusRevisions = current.statusRevisions + (ref to next))
        }
    }

    fun clearAllForTest() {
        _state.value = Snapshot()
    }
}
