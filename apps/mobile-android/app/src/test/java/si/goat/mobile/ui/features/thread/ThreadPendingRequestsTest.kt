package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.features.threads.ProviderRequestKind
import si.goat.mobile.features.threads.RequestResponseCapability
import si.goat.mobile.features.threads.UserInputOption
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.features.threads.resolveApprovalPresentation
import si.goat.mobile.features.threads.responseCapability
import si.goat.mobile.features.threads.detail.ThreadPendingRequestsState
import si.goat.mobile.features.threads.detail.canRespondToApproval
import si.goat.mobile.features.threads.detail.canRespondToUserInput

class ThreadPendingRequestsTest {
    @Test fun defaultAndSpecialApprovalsHaveRnOptionSets() {
        val command = PendingApproval("r", ProviderRequestKind.COMMAND)
        assertEquals(listOf("Allow once", "Allow session", "Decline"), resolveApprovalPresentation(command).options.map { it.label })
        assertEquals("Run a command", resolveApprovalPresentation(command).title)
        assertEquals(listOf("Continue", "Cancel"), resolveApprovalPresentation(command.copy(appName = "Sign in")).options.map { it.label })
        assertEquals(listOf("Resume", "Keep paused"), resolveApprovalPresentation(command.copy(appName = "Computer use paused")).options.map { it.label })
    }

    @Test fun responseRequiresLivePendingOpenAndOperableRequest() {
        val request = PendingApproval("r", ProviderRequestKind.COMMAND)
        assertTrue(canRespondToApproval(request, true, false, false, setOf("r")))
        assertFalse(canRespondToApproval(request, true, false, false, emptySet()))
        assertFalse(canRespondToApproval(request, false, false, false, setOf("r")))
        assertFalse(canRespondToApproval(request, true, true, false, setOf("r")))
        assertFalse(canRespondToApproval(request, true, false, true, setOf("r")))
        assertFalse(canRespondToApproval(request.copy(responseCapability = RequestResponseCapability.NOT_RESUMABLE), true, false, false, setOf("r")))
    }

    @Test fun userInputRequiresLivePendingOpenAndOperableRequest() {
        val request = PendingUserInput("r", emptyList())
        assertTrue(canRespondToUserInput(request, true, false, false, setOf("r")))
        assertFalse(canRespondToUserInput(request, true, false, false, emptySet()))
        assertFalse(canRespondToUserInput(request, false, false, false, setOf("r")))
        assertFalse(canRespondToUserInput(request, true, true, false, setOf("r")))
        assertFalse(canRespondToUserInput(request, true, false, true, setOf("r")))
        assertFalse(canRespondToUserInput(
            request.copy(responseCapability = RequestResponseCapability.NOT_RESUMABLE), true, false, false, setOf("r"),
        ))
    }

    @Test fun optionsEditDraftAndAnswersRequireEveryQuestion() {
        val question = UserInputQuestion("q", "Choose", "Choose one", listOf(UserInputOption("A"), UserInputOption("B")))
        val request = PendingUserInput("r", listOf(question))
        val state = ThreadPendingRequestsState()
        assertNull(state.answersOrNull(request))
        state.selectUserInputOption(request.requestId, question, "A")
        assertEquals(mapOf("q" to listOf("A")), state.answersOrNull(request))
        state.selectUserInputOption(request.requestId, question, "B")
        assertEquals(mapOf("q" to listOf("B")), state.answersOrNull(request))
    }

    @Test fun multiSelectTogglesWithoutSubmittingAndCustomAnswersAreTrimmed() {
        val multi = UserInputQuestion("multi", "Select", "Select several", listOf(UserInputOption("A"), UserInputOption("B")), multiSelect = true)
        val custom = UserInputQuestion("custom", "Other", "Explain", emptyList())
        val request = PendingUserInput("r", listOf(multi, custom), dismissible = true)
        val state = ThreadPendingRequestsState()
        state.selectUserInputOption("r", multi, "A")
        state.selectUserInputOption("r", multi, "B")
        assertNull(state.answersOrNull(request))
        state.changeUserInputCustomAnswer("r", custom.id, "  text  ")
        assertEquals(mapOf("multi" to listOf("A", "B"), "custom" to listOf("text")), state.answersOrNull(request))
        state.selectUserInputOption("r", multi, "A")
        assertEquals(listOf("B"), state.answersOrNull(request)?.get("multi"))
    }

    @Test fun optionalQuestionsAreOmittedAndInitialAnswersPreserveWhitespace() {
        val optional = UserInputQuestion("optional", "Optional", "Choose", listOf(UserInputOption("A")), required = false)
        val initial = UserInputQuestion("initial", "Initial", "Edit", emptyList(), initialAnswer = " text ")
        val request = PendingUserInput("r", listOf(optional, initial))
        val state = ThreadPendingRequestsState()
        assertEquals(mapOf("initial" to listOf(" text ")), state.answersOrNull(request))
    }
}
