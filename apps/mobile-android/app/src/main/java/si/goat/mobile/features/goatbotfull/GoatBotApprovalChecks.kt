package si.goat.mobile.features.goatbotfull

import si.goat.mobile.features.settings.M4CBiometricAuthorizer
import si.goat.mobile.features.settings.M4CBiometricOutcome
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

internal suspend fun checkGoatBotBiometric(
    biometricAuthorizer: M4CBiometricAuthorizer,
    request: GoatBotApprovalRequest,
    option: GoatBotApprovalOption,
    onError: (String) -> Unit,
): Boolean {
    if (!option.approves || !request.requiresBiometric) return true
    return when (val outcome = biometricAuthorizer.authorize(GoatBotApprovalCopy.reason(request.presentation.title))) {
        M4CBiometricOutcome.Authorized -> true
        M4CBiometricOutcome.Cancelled -> {
            onError(GoatBotApprovalCopy.BIOMETRIC_CANCELLED)
            false
        }
        is M4CBiometricOutcome.Denied -> {
            onError(outcome.detail)
            false
        }
        is M4CBiometricOutcome.Unavailable -> {
            onError(outcome.detail)
            false
        }
    }
}

internal suspend fun checkGoatBotApprovalUnchanged(
    service: GoatBotFullService,
    request: GoatBotApprovalRequest,
    option: GoatBotApprovalOption,
    onError: (String) -> Unit,
): Boolean {
    if (!option.approves || !request.requiresBiometric) return true
    return when (val read = service.readApproval(request.requestId)) {
        is M4CResult.Failure -> {
            onError(read.error.message)
            false
        }
        is M4CResult.Success -> {
            if (read.value == null || read.value != request) {
                onError(GoatBotApprovalCopy.changed(request.requestId))
                false
            } else {
                true
            }
        }
    }
}

internal fun applyGoatBotRespondFailure(
    state: GoatBotFullUiState,
    requestId: String,
    error: M4CServiceError,
): GoatBotFullUiState = if (error is M4CServiceError.NotFound) {
    state.copy(closedApprovalIds = state.closedApprovalIds + requestId, actionErrorMessage = null)
} else {
    state.copy(actionErrorMessage = error.message)
}
