package si.goat.mobile.features.settings

import androidx.compose.runtime.Immutable
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.NotificationPrivacyMode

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

/** Fail-closed cutover gate status mirroring iOS `BootstrapCutoverGate`. */
sealed interface M4CCutoverGateStatus {
    data object Allowed : M4CCutoverGateStatus
    data class Blocked(val reason: String) : M4CCutoverGateStatus
}

fun interface M4CCutoverGateProvider {
    suspend fun evaluate(operation: String): M4CCutoverGateStatus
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

@Immutable
data class ProtectedAppItem(
    val id: String,
    val name: String,
    val packageName: String,
    val categoryLabel: String,
    val isProtected: Boolean,
)

@Immutable
sealed interface AccountSessionState {
    val isSignedIn: Boolean

    @Immutable
    data class SignedIn(
        val displayName: String,
        val email: String,
        val initials: String,
        val workspaceLabel: String,
    ) : AccountSessionState {
        override val isSignedIn: Boolean = true
    }

    @Immutable
    data class SignedOut(val lastEmail: String) : AccountSessionState {
        override val isSignedIn: Boolean = false
    }
}

@Immutable
data class SettingsSnapshot(
    val appearance: AppThemeMode = AppThemeMode.SYSTEM,
    val notificationPrivacy: NotificationPrivacyMode = NotificationPrivacyMode.SAFE_GENERIC,
    val pushNotificationsEnabled: Boolean = true,
    val quietHoursEnabled: Boolean = false,
    val quietHoursSummary: String = "22:00 – 07:00",
    val showAgentCursor: Boolean = true,
    val requireBiometricLock: Boolean = true,
    val protectedApps: List<ProtectedAppItem> = emptyList(),
    val account: AccountSessionState,
    val isOffline: Boolean = false,
) {
    val protectedAppCount: Int
        get() = protectedApps.count { it.isProtected }
}

@Immutable
sealed interface SettingsLoadState {
    data object Idle : SettingsLoadState
    data object Loading : SettingsLoadState
    @Immutable
    data class Loaded(val snapshot: SettingsSnapshot) : SettingsLoadState
    @Immutable
    data class Failed(val message: String) : SettingsLoadState
}

@Immutable
sealed interface PendingSettingsConfirmation {
    val title: String
    val message: String
    val confirmButtonTitle: String

    @Immutable
    data class SignOut(val email: String) : PendingSettingsConfirmation {
        override val title: String = "Sign out of GOAT?"
        override val message: String =
            "Local session credentials for $email will be revoked on this device. Paired hosts remain intact and you can sign back in anytime."
        override val confirmButtonTitle: String = "Sign Out"
    }

    @Immutable
    data class UnshieldProtectedApp(
        val appId: String,
        val appName: String,
        val packageName: String,
        val categoryLabel: String,
    ) : PendingSettingsConfirmation {
        override val title: String = "Remove protection for $appName?"
        override val message: String =
            "Removing $categoryLabel protection for $appName ($packageName) allows agent observation and synthetic input in this app and requires biometric verification. You can re-enable protection at any time."
        override val confirmButtonTitle: String = "Remove Protection"
    }
}

@Immutable
data class SettingsUiState(
    val loadState: SettingsLoadState = SettingsLoadState.Idle,
    val pendingConfirmation: PendingSettingsConfirmation? = null,
    val isMutating: Boolean = false,
    val statusBannerMessage: String? = null,
    val actionErrorMessage: String? = null,
) {
    val snapshot: SettingsSnapshot?
        get() = (loadState as? SettingsLoadState.Loaded)?.snapshot
}
