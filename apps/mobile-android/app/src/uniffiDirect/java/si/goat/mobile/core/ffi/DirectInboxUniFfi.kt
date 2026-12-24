package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiInboxAction
import expo.modules.goatpenrs.core.FfiInboxAnswerFailure
import expo.modules.goatpenrs.core.FfiInboxAnswerRefusal
import expo.modules.goatpenrs.core.FfiInboxComputer
import expo.modules.goatpenrs.core.FfiInboxListException
import expo.modules.goatpenrs.core.FfiInboxListedRequest
import expo.modules.goatpenrs.core.FfiInboxMachineRef
import expo.modules.goatpenrs.core.FfiInboxOpenRequest
import expo.modules.goatpenrs.core.FfiInboxReadiness
import expo.modules.goatpenrs.core.FfiInboxRequestEvent
import expo.modules.goatpenrs.core.FfiInboxRequestFacts
import expo.modules.goatpenrs.core.FfiInboxRequestKind
import expo.modules.goatpenrs.core.FfiInboxRequestPhase
import expo.modules.goatpenrs.core.FfiInboxRequestRef
import expo.modules.goatpenrs.core.FfiInboxRequestState
import expo.modules.goatpenrs.core.FfiInboxRow
import expo.modules.goatpenrs.core.InboxFleetHandle
import expo.modules.goatpenrs.core.inboxActionCommand
import expo.modules.goatpenrs.core.inboxAnswerFailure
import expo.modules.goatpenrs.core.inboxAvailableActions
import expo.modules.goatpenrs.core.inboxMatchRequest
import expo.modules.goatpenrs.core.inboxOpenRequests
import expo.modules.goatpenrs.core.inboxRequestStateNew
import expo.modules.goatpenrs.core.inboxRequestTransition

/** The Inbox rules of the shared Rust library (`inbox_requests_ffi`). */
internal object DirectInboxUniFfi : InboxCore {
    override fun fleet(): InboxFleet = Fleet(InboxFleetHandle())
    override fun track(): InboxRequestTrack = Track(inboxRequestStateNew())

    override fun openRequests(linesJson: String): List<InboxOpenRequest> = inboxOpenRequests(linesJson).map {
        InboxOpenRequest(it.requestId, it.facts.toApp(), it.texts, it.readiness.toApp(), it.openedJson, it.itemJson)
    }

    override fun matchRequest(
        requestId: String?, kind: InboxKind, words: List<String>, open: List<InboxOpenRequest>, keeping: String?, answered: List<String>,
    ): String? = inboxMatchRequest(
        FfiInboxListedRequest(requestId, kind.toFfi(), words),
        open.map { FfiInboxOpenRequest(it.requestId, it.facts.kind.toFfi(), it.texts, it.facts.toFfi(), it.readiness.toFfi(), it.openedJson, it.itemJson) },
        keeping, answered,
    )

    override fun availableActions(facts: InboxFacts, phase: InboxPhase, canOperate: Boolean): List<InboxAction> =
        inboxAvailableActions(facts.toFfi(), FfiInboxRequestPhase.valueOf(phase.name), canOperate).map { InboxAction.valueOf(it.name) }

    override fun command(kind: InboxKind, action: InboxAction): InboxCommand? =
        inboxActionCommand(kind.toFfi(), FfiInboxAction.valueOf(action.name))?.let { InboxCommand(it.command, it.outcome, it.answerType, it.keepsOpen) }

    override fun answerFailure(reason: String?): InboxAnswerFailure = InboxAnswerFailure.valueOf(inboxAnswerFailure(reason).name)

    private class Fleet(private val handle: InboxFleetHandle) : InboxFleet {
        override fun setComputers(computers: List<InboxComputer>) {
            handle.setComputers(computers.map { FfiInboxComputer(it.environmentId, it.nodeId, it.name, it.isConnected) })
        }

        override fun applyList(environmentId: String, itemsJson: String): Boolean = try {
            handle.applyList(environmentId, itemsJson)
            true
        } catch (_: FfiInboxListException) {
            false
        }

        override fun removeComputer(environmentId: String) {
            handle.removeComputer(environmentId)
        }

        override fun rows(): List<InboxRow> = handle.rows().map { it.toApp() }

        override fun find(wanted: InboxRef): InboxRow? = try {
            handle.find(wanted.toFfi()).toApp()
        } catch (_: FfiInboxAnswerRefusal) {
            null
        }

        override fun answerTarget(wanted: InboxRef, loadedRequestId: String?): InboxRoute = try {
            handle.answerTarget(wanted.toFfi(), loadedRequestId).let { InboxRoute.To(it.environmentId, it.machine?.toApp(), it.threadId, it.requestId) }
        } catch (refusal: FfiInboxAnswerRefusal) {
            InboxRoute.Refused(
                when (refusal) {
                    is FfiInboxAnswerRefusal.NotFound -> InboxRefusal.NOT_FOUND
                    is FfiInboxAnswerRefusal.Ambiguous -> InboxRefusal.AMBIGUOUS
                    is FfiInboxAnswerRefusal.OwnerOnly -> InboxRefusal.OWNER_ONLY
                    is FfiInboxAnswerRefusal.NeedsLoading -> InboxRefusal.NEEDS_LOADING
                    is FfiInboxAnswerRefusal.RequestChanged -> InboxRefusal.REQUEST_CHANGED
                    is FfiInboxAnswerRefusal.Unsupported -> InboxRefusal.UNSUPPORTED
                },
            )
        }
    }

    private data class Track(private val state: FfiInboxRequestState) : InboxRequestTrack {
        override val phase get() = InboxPhase.valueOf(state.phase.name)
        override val requestId get() = state.requestId
        override val isListed get() = state.isListed
        override val answeredRequestIds get() = state.answeredRequestIds
        override val isUnconfirmed get() = state.isUnconfirmed
        override fun on(event: InboxEvent): InboxRequestTrack? =
            inboxRequestTransition(state, event.toFfi()).let { if (it.isApplied) Track(it.state) else null }
    }

    private fun InboxEvent.toFfi(): FfiInboxRequestEvent = when (this) {
        is InboxEvent.Listed -> FfiInboxRequestEvent.Listed(requestId, readiness.toFfi(), revision)
        InboxEvent.Unlisted -> FfiInboxRequestEvent.Unlisted
        InboxEvent.Load -> FfiInboxRequestEvent.Load
        is InboxEvent.Loaded -> FfiInboxRequestEvent.Loaded(requestId, readiness.toFfi())
        InboxEvent.LoadedNothing -> FfiInboxRequestEvent.LoadedNothing
        InboxEvent.LoadFailed -> FfiInboxRequestEvent.LoadFailed
        is InboxEvent.Submit -> FfiInboxRequestEvent.Submit(requestId)
        is InboxEvent.Accepted -> FfiInboxRequestEvent.Accepted(keepsOpen)
        is InboxEvent.Reopened -> FfiInboxRequestEvent.Reopened(requestId)
        is InboxEvent.Failed -> FfiInboxRequestEvent.Failed(FfiInboxAnswerFailure.valueOf(failure.name))
    }

    private fun InboxKind.toFfi() = FfiInboxRequestKind.valueOf(name)
    private fun InboxReadiness.toFfi() = FfiInboxReadiness.valueOf(name)
    private fun FfiInboxReadiness.toApp() = InboxReadiness.valueOf(name)
    private fun InboxFacts.toFfi() = FfiInboxRequestFacts(kind.toFfi(), approvalDecisions, hasOptions, secretKind)
    private fun FfiInboxRequestFacts.toApp() = InboxFacts(InboxKind.valueOf(kind.name), approvalDecisions, hasOptions, secretKind)
    private fun FfiInboxMachineRef.toApp() = InboxMachine(nodeId, name)
    private fun InboxRef.toFfi() = FfiInboxRequestRef(environmentId, threadId, itemId, requestId)
    private fun FfiInboxRow.toApp() = InboxRow(
        key, environmentId, itemId, ownerId, threadId, requestId, readiness.toApp(), revision, facts.toApp(), routedToParent,
        routeEnvironmentId, routeMachine?.toApp(), isConnected,
    )
}
