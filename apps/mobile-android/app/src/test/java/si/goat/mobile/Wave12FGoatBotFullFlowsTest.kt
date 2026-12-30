package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.bots.chat.GoatBotApprovalRequest
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotProposalStatus
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

@OptIn(ExperimentalCoroutinesApi::class)
class Wave12FGoatBotFullFlowsTest {
    private val dispatcher = StandardTestDispatcher()
    @Before fun setup() { Dispatchers.setMain(dispatcher) }
    @After fun teardown() { Dispatchers.resetMain() }
    private fun snapshot(entries: List<GoatBotEntry> = emptyList()) = GoatBotFullSnapshot("Bot", "Machine", true, entries, emptyList())
    private fun TestScope.loaded(service: FlowService): GoatBotFullViewModel {
        val vm = GoatBotFullViewModel(service)
        vm.load(); advanceUntilIdle(); return vm
    }
    @Test fun preservesDraftAndClearsUnchanged() = runTest(dispatcher) {
        val service = FlowService(snapshot()); val gate = CompletableDeferred<Unit>(); service.sendGate = gate
        val vm = loaded(service); vm.updateComposer("first"); vm.send(); advanceUntilIdle()
        vm.updateComposer("follow-up"); gate.complete(Unit); advanceUntilIdle()
        assertEquals("follow-up", vm.uiState.value.composerText)
        vm.send(); advanceUntilIdle(); assertEquals("", vm.uiState.value.composerText)
    }
    @Test fun distinctWritesRunInStartOrder() = runTest(dispatcher) {
        val service = FlowService(snapshot()); val first = CompletableDeferred<Unit>(); val second = CompletableDeferred<Unit>()
        service.proposalGates = mapOf("p1" to first, "p2" to second)
        val vm = loaded(service); vm.resolveProposal("p1", true); vm.resolveProposal("p2", true); advanceUntilIdle()
        second.complete(Unit); advanceUntilIdle(); assertEquals(listOf("p1"), service.proposalCalls)
        first.complete(Unit); advanceUntilIdle(); assertEquals(listOf("p1", "p2"), service.proposalCalls)
        assertEquals("p2", vm.uiState.value.snapshot!!.machineName)
    }
    @Test fun answersGuardAndRecover() = runTest(dispatcher) {
        val question = GoatBotEntry.Bot("q", "Which?", 1L, options = listOf("A", "B"))
        val service = FlowService(snapshot(listOf(question))); val gate = CompletableDeferred<Unit>(); service.answerGate = gate
        service.answerResult = M4CResult.Failure(M4CServiceError.ValidationFailed("failed"))
        val vm = loaded(service); vm.answerQuestion("q", -1); vm.answerQuestion("q", 2)
        vm.answerQuestion("q", 0); vm.answerQuestion("q", 1); advanceUntilIdle()
        assertEquals(1, service.answerCount); gate.complete(Unit); advanceUntilIdle()
        assertEquals("failed", vm.uiState.value.actionErrorMessage)
        service.answerResult = null; vm.answerQuestion("q", 1); advanceUntilIdle()
        vm.answerQuestion("q", 0); advanceUntilIdle(); assertEquals(2, service.answerCount)
    }
}

private class FlowService(initial: GoatBotFullSnapshot) : GoatBotFullService {
    var snapshot = initial
    val proposalCalls = mutableListOf<String>()
    var proposalGates: Map<String, CompletableDeferred<Unit>> = emptyMap()
    var answerCount = 0
    var answerGate: CompletableDeferred<Unit>? = null
    var answerResult: M4CResult<GoatBotFullSnapshot>? = null
    var sendGate: CompletableDeferred<Unit>? = null

    override suspend fun loadSnapshot() = M4CResult.Success(snapshot)

    override suspend fun sendMessage(text: String): M4CResult<GoatBotFullSnapshot> {
        sendGate?.await()
        return M4CResult.Success(snapshot)
    }

    override suspend fun resetSession(): M4CResult<GoatBotFullSnapshot> = M4CResult.Success(snapshot)

    override suspend fun readApproval(requestId: String): M4CResult<GoatBotApprovalRequest?> = M4CResult.Success(null)

    override suspend fun respondToApproval(requestId: String, optionId: String): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Success(snapshot)

    override suspend fun resolveProposal(proposalId: String, accept: Boolean): M4CResult<GoatBotFullSnapshot> {
        proposalCalls.add(proposalId)
        proposalGates[proposalId]?.await()
        if (proposalGates.isNotEmpty()) return M4CResult.Success(snapshot.copy(machineName = proposalId))
        snapshot = snapshot.copy(entries = snapshot.entries.map { entry ->
            if (entry is GoatBotEntry.Proposal && entry.proposal.proposalId == proposalId) {
                entry.copy(proposal = entry.proposal.copy(status = if (accept) GoatBotProposalStatus.ACCEPTED else GoatBotProposalStatus.DISMISSED))
            } else entry
        })
        return M4CResult.Success(snapshot)
    }

    override suspend fun answerQuestion(messageId: String, optionIndex: Int): M4CResult<GoatBotFullSnapshot> {
        answerCount++
        answerGate?.await()
        answerResult?.let { return it }
        snapshot = snapshot.copy(entries = snapshot.entries.map { entry ->
            if (entry is GoatBotEntry.Bot && entry.id == messageId) entry.copy(answerIndex = optionIndex) else entry
        })
        return M4CResult.Success(snapshot)
    }

    override suspend fun setRoutineEnabled(routineId: String, enabled: Boolean) = M4CResult.Success(snapshot)

    override suspend fun runRoutineNow(routineId: String): M4CResult<GoatBotFullSnapshot> = M4CResult.Success(snapshot)
}
