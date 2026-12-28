package si.goat.mobile.features.settings.agentapprovals

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

enum class ApprovalRowActionStatus { PENDING, FAILED }

enum class StandingApprovalsLoadStatus { LOADING, READY, ERROR }

data class AgentApprovalsState(
    val waitingCount: Int = 0,
    val activeLeases: List<ScopedTaskLeaseView> = emptyList(),
    val standing: List<StandingPermissionView> = emptyList(),
    val receipts: List<ApprovalReceiptView> = emptyList(),
    val standingStatus: StandingApprovalsLoadStatus = StandingApprovalsLoadStatus.READY,
    val remoteMachineId: String? = null,
    val supportsLeaseRevoke: Boolean = false,
    val supportsReceiptUndo: Boolean = false,
    val leaseActions: Map<String, ApprovalRowActionStatus> = emptyMap(),
    val standingActions: Map<String, ApprovalRowActionStatus> = emptyMap(),
    val undoActions: Map<String, ApprovalRowActionStatus> = emptyMap(),
    val showAllReceipts: Boolean = false,
) {
    fun project(nowMs: Long): AgentApprovalsProjection = AgentApprovalsCore.projectFromState(
        waitingCount = waitingCount,
        activeLeases = activeLeases,
        standing = standing,
        receipts = receipts,
        nowMs = nowMs,
        remoteMachineId = remoteMachineId,
        supportsLeaseRevoke = supportsLeaseRevoke,
        supportsReceiptUndo = supportsReceiptUndo,
    )
}

/**
 * Row-action coordinator mirroring `useRowAction` in `AgentApprovalsSection.tsx`.
 * Leases and receipt undos use `untilGone` so a slow host refresh never allows a duplicate trigger.
 */
class AgentApprovalsController(
    initial: AgentApprovalsState = AgentApprovalsState(),
    private val scope: CoroutineScope,
    private val onRevokeLease: (suspend (String) -> Boolean)? = null,
    private val onRevokeStanding: (suspend (StandingPermissionView) -> Boolean)? = null,
    private val onUndoReceipt: (suspend (String) -> Boolean)? = null,
) {
    private val _state = MutableStateFlow(
        initial.copy(
            supportsLeaseRevoke = initial.supportsLeaseRevoke || onRevokeLease != null,
            supportsReceiptUndo = initial.supportsReceiptUndo || onUndoReceipt != null,
        ),
    )
    val state: StateFlow<AgentApprovalsState> = _state.asStateFlow()

    fun updateSnapshot(
        waitingCount: Int = _state.value.waitingCount,
        activeLeases: List<ScopedTaskLeaseView> = _state.value.activeLeases,
        standing: List<StandingPermissionView> = _state.value.standing,
        receipts: List<ApprovalReceiptView> = _state.value.receipts,
        standingStatus: StandingApprovalsLoadStatus = _state.value.standingStatus,
        remoteMachineId: String? = _state.value.remoteMachineId,
    ) {
        val activeLeaseIds = activeLeases.mapTo(HashSet()) { it.leaseId }
        val undoableReceiptIds = receipts
            .filter { it.status == ApprovalReceiptStatus.ACCEPTED && it.undo == ApprovalReceiptUndoState.AVAILABLE }
            .mapTo(HashSet()) { it.receiptId }
        val standingIds = standing.mapTo(HashSet()) { it.grantId }
        _state.update { current ->
            current.copy(
                waitingCount = waitingCount,
                activeLeases = activeLeases,
                standing = standing,
                receipts = receipts,
                standingStatus = standingStatus,
                remoteMachineId = remoteMachineId,
                leaseActions = current.leaseActions.filterKeys { it in activeLeaseIds },
                undoActions = current.undoActions.filterKeys { it in undoableReceiptIds },
                standingActions = current.standingActions.filterKeys { it in standingIds },
            )
        }
    }

    fun showAllReceipts() {
        _state.update { it.copy(showAllReceipts = true) }
    }

    fun revokeLease(leaseId: String) {
        val runner = onRevokeLease ?: return
        if (_state.value.leaseActions[leaseId] == ApprovalRowActionStatus.PENDING) return
        _state.update { it.copy(leaseActions = it.leaseActions + (leaseId to ApprovalRowActionStatus.PENDING)) }
        scope.launch {
            val ok = runCatching { runner(leaseId) }.getOrDefault(false)
            if (!ok) {
                _state.update { it.copy(leaseActions = it.leaseActions + (leaseId to ApprovalRowActionStatus.FAILED)) }
            }
            // untilGone: keep PENDING until the lease leaves activeLeases.
        }
    }

    fun revokeStanding(permission: StandingPermissionView) {
        val runner = onRevokeStanding ?: return
        val id = permission.grantId
        if (_state.value.standingActions[id] == ApprovalRowActionStatus.PENDING) return
        _state.update { it.copy(standingActions = it.standingActions + (id to ApprovalRowActionStatus.PENDING)) }
        scope.launch {
            val ok = runCatching { runner(permission) }.getOrDefault(false)
            _state.update { current ->
                if (ok) current.copy(standingActions = current.standingActions - id)
                else current.copy(standingActions = current.standingActions + (id to ApprovalRowActionStatus.FAILED))
            }
        }
    }

    fun undoReceipt(receiptId: String) {
        val runner = onUndoReceipt ?: return
        if (_state.value.undoActions[receiptId] == ApprovalRowActionStatus.PENDING) return
        _state.update { it.copy(undoActions = it.undoActions + (receiptId to ApprovalRowActionStatus.PENDING)) }
        scope.launch {
            val ok = runCatching { runner(receiptId) }.getOrDefault(false)
            if (!ok) {
                _state.update { it.copy(undoActions = it.undoActions + (receiptId to ApprovalRowActionStatus.FAILED)) }
            }
            // untilGone: keep PENDING until the receipt reflects UNDONE.
        }
    }
}
