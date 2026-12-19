package si.goat.mobile.features.settings

/**
 * Explicit fail-closed error domain shared across all M4-C Android feature services
 * (1:1 mirror of iOS SSOT `M4CServiceError`).
 */
sealed interface M4CServiceError {
    val message: String

    data class CoreBindingNotAttached(val operation: String) : M4CServiceError {
        override val message: String =
            "GOAT native core bridge is not attached for $operation."
    }

    data class CutoverBlocked(override val message: String) : M4CServiceError

    data class Offline(override val message: String) : M4CServiceError

    data class BiometricRejected(override val message: String) : M4CServiceError

    data class ValidationFailed(override val message: String) : M4CServiceError

    data class NotFound(val resource: String) : M4CServiceError {
        override val message: String = "$resource was not found."
    }

    data class RedactionFailed(override val message: String) : M4CServiceError

    data class RpcFailure(override val message: String) : M4CServiceError
}

sealed interface M4CResult<out T> {
    data class Success<T>(val value: T) : M4CResult<T>
    data class Failure(val error: M4CServiceError) : M4CResult<Nothing>
}

sealed interface M4CBiometricOutcome {
    data object Authorized : M4CBiometricOutcome
    data object Cancelled : M4CBiometricOutcome
    data class Denied(val detail: String) : M4CBiometricOutcome
    data class Unavailable(val detail: String) : M4CBiometricOutcome
}

fun interface M4CBiometricAuthorizer {
    suspend fun authorize(reason: String): M4CBiometricOutcome
}

class FailClosedM4CBiometricAuthorizer(
    private val reason: String = "Biometric authentication is required to approve this action.",
) : M4CBiometricAuthorizer {
    override suspend fun authorize(reason: String): M4CBiometricOutcome =
        M4CBiometricOutcome.Unavailable(this.reason)
}
