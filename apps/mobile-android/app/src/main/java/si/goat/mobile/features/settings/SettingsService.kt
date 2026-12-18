package si.goat.mobile.features.settings

import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.NotificationPrivacyMode

interface SettingsService {
    suspend fun loadSettings(): M4CResult<SettingsSnapshot>
    suspend fun updateAppearance(preference: AppThemeMode): M4CResult<SettingsSnapshot>
    suspend fun updateNotificationPrivacy(mode: NotificationPrivacyMode): M4CResult<SettingsSnapshot>
    suspend fun setPushNotificationsEnabled(enabled: Boolean): M4CResult<SettingsSnapshot>
    suspend fun setQuietHoursEnabled(enabled: Boolean): M4CResult<SettingsSnapshot>
    suspend fun setShowAgentCursor(enabled: Boolean): M4CResult<SettingsSnapshot>
    suspend fun setRequireBiometricLock(enabled: Boolean): M4CResult<SettingsSnapshot>
    suspend fun setProtectedAppEnabled(appId: String, isProtected: Boolean): M4CResult<SettingsSnapshot>
    suspend fun signOut(): M4CResult<SettingsSnapshot>
    suspend fun signBackIn(): M4CResult<SettingsSnapshot>
}

class UnconfiguredSettingsService : SettingsService {
    override suspend fun loadSettings(): M4CResult<SettingsSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadSettings"))

    override suspend fun updateAppearance(preference: AppThemeMode): M4CResult<SettingsSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("updateAppearance(${preference.label})"))

    override suspend fun updateNotificationPrivacy(mode: NotificationPrivacyMode): M4CResult<SettingsSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("updateNotificationPrivacy(${mode.wireName})"))

    override suspend fun setPushNotificationsEnabled(enabled: Boolean): M4CResult<SettingsSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("setPushNotificationsEnabled($enabled)"))

    override suspend fun setQuietHoursEnabled(enabled: Boolean): M4CResult<SettingsSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("setQuietHoursEnabled($enabled)"))

    override suspend fun setShowAgentCursor(enabled: Boolean): M4CResult<SettingsSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("setShowAgentCursor($enabled)"))

    override suspend fun setRequireBiometricLock(enabled: Boolean): M4CResult<SettingsSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("setRequireBiometricLock($enabled)"))

    override suspend fun setProtectedAppEnabled(appId: String, isProtected: Boolean): M4CResult<SettingsSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("setProtectedAppEnabled($appId)"))

    override suspend fun signOut(): M4CResult<SettingsSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("signOut"))

    override suspend fun signBackIn(): M4CResult<SettingsSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("signBackIn"))
}

class CutoverGatedSettingsService(
    private val underlying: SettingsService,
    private val cutoverGate: M4CCutoverGateProvider,
) : SettingsService {
    private suspend inline fun <T> guarded(
        operation: String,
        block: () -> M4CResult<T>,
    ): M4CResult<T> = when (val gate = cutoverGate.evaluate(operation)) {
        M4CCutoverGateStatus.Allowed -> block()
        is M4CCutoverGateStatus.Blocked -> M4CResult.Failure(M4CServiceError.CutoverBlocked(gate.reason))
    }

    override suspend fun loadSettings(): M4CResult<SettingsSnapshot> =
        guarded("loading settings") { underlying.loadSettings() }

    override suspend fun updateAppearance(preference: AppThemeMode): M4CResult<SettingsSnapshot> =
        guarded("updating appearance") { underlying.updateAppearance(preference) }

    override suspend fun updateNotificationPrivacy(mode: NotificationPrivacyMode): M4CResult<SettingsSnapshot> =
        guarded("updating notification privacy") { underlying.updateNotificationPrivacy(mode) }

    override suspend fun setPushNotificationsEnabled(enabled: Boolean): M4CResult<SettingsSnapshot> =
        guarded("updating push notifications") { underlying.setPushNotificationsEnabled(enabled) }

    override suspend fun setQuietHoursEnabled(enabled: Boolean): M4CResult<SettingsSnapshot> =
        guarded("updating quiet hours") { underlying.setQuietHoursEnabled(enabled) }

    override suspend fun setShowAgentCursor(enabled: Boolean): M4CResult<SettingsSnapshot> =
        guarded("updating agent cursor visibility") { underlying.setShowAgentCursor(enabled) }

    override suspend fun setRequireBiometricLock(enabled: Boolean): M4CResult<SettingsSnapshot> =
        guarded("updating biometric lock") { underlying.setRequireBiometricLock(enabled) }

    override suspend fun setProtectedAppEnabled(appId: String, isProtected: Boolean): M4CResult<SettingsSnapshot> =
        guarded("updating protected apps") { underlying.setProtectedAppEnabled(appId, isProtected) }

    override suspend fun signOut(): M4CResult<SettingsSnapshot> =
        guarded("signing out") { underlying.signOut() }

    override suspend fun signBackIn(): M4CResult<SettingsSnapshot> =
        guarded("signing back in") { underlying.signBackIn() }
}

class PreviewSettingsService(
    initialSnapshot: SettingsSnapshot = defaultSnapshot(),
) : SettingsService {
    private val lock = Any()
    private var snapshot: SettingsSnapshot = initialSnapshot
    private val savedAccount: AccountSessionState.SignedIn =
        (initialSnapshot.account as? AccountSessionState.SignedIn)
            ?: AccountSessionState.SignedIn(
                displayName = "Jun",
                email = (initialSnapshot.account as? AccountSessionState.SignedOut)?.lastEmail ?: "jun@goat.si",
                initials = "J",
                workspaceLabel = "GOAT Personal",
            )

    @Volatile
    var forcedError: M4CServiceError? = null

    fun setOffline(offline: Boolean) {
        synchronized(lock) {
            snapshot = snapshot.copy(isOffline = offline)
        }
    }

    private inline fun mutate(transform: (SettingsSnapshot) -> M4CResult<SettingsSnapshot>): M4CResult<SettingsSnapshot> {
        forcedError?.let { return M4CResult.Failure(it) }
        return synchronized(lock) {
            val result = transform(snapshot)
            if (result is M4CResult.Success) {
                snapshot = result.value
            }
            result
        }
    }

    override suspend fun loadSettings(): M4CResult<SettingsSnapshot> = mutate { M4CResult.Success(it) }

    override suspend fun updateAppearance(preference: AppThemeMode): M4CResult<SettingsSnapshot> =
        mutate { M4CResult.Success(it.copy(appearance = preference)) }

    override suspend fun updateNotificationPrivacy(mode: NotificationPrivacyMode): M4CResult<SettingsSnapshot> =
        mutate { M4CResult.Success(it.copy(notificationPrivacy = mode)) }

    override suspend fun setPushNotificationsEnabled(enabled: Boolean): M4CResult<SettingsSnapshot> =
        mutate { M4CResult.Success(it.copy(pushNotificationsEnabled = enabled)) }

    override suspend fun setQuietHoursEnabled(enabled: Boolean): M4CResult<SettingsSnapshot> =
        mutate { M4CResult.Success(it.copy(quietHoursEnabled = enabled)) }

    override suspend fun setShowAgentCursor(enabled: Boolean): M4CResult<SettingsSnapshot> =
        mutate { M4CResult.Success(it.copy(showAgentCursor = enabled)) }

    override suspend fun setRequireBiometricLock(enabled: Boolean): M4CResult<SettingsSnapshot> =
        mutate { M4CResult.Success(it.copy(requireBiometricLock = enabled)) }

    override suspend fun setProtectedAppEnabled(appId: String, isProtected: Boolean): M4CResult<SettingsSnapshot> =
        mutate { current ->
            if (current.protectedApps.none { it.id == appId }) {
                return@mutate M4CResult.Failure(M4CServiceError.NotFound("Protected app $appId"))
            }
            val updated = current.protectedApps.map { app ->
                if (app.id == appId) app.copy(isProtected = isProtected) else app
            }
            M4CResult.Success(current.copy(protectedApps = updated))
        }

    override suspend fun signOut(): M4CResult<SettingsSnapshot> =
        mutate { current ->
            val email = when (val acc = current.account) {
                is AccountSessionState.SignedIn -> acc.email
                is AccountSessionState.SignedOut -> acc.lastEmail
            }
            M4CResult.Success(current.copy(account = AccountSessionState.SignedOut(lastEmail = email)))
        }

    override suspend fun signBackIn(): M4CResult<SettingsSnapshot> =
        mutate { current -> M4CResult.Success(current.copy(account = savedAccount)) }

    companion object {
        fun defaultSnapshot(): SettingsSnapshot = SettingsSnapshot(
            appearance = AppThemeMode.SYSTEM,
            notificationPrivacy = NotificationPrivacyMode.SAFE_GENERIC,
            pushNotificationsEnabled = true,
            quietHoursEnabled = false,
            quietHoursSummary = "22:00 – 07:00",
            showAgentCursor = true,
            requireBiometricLock = true,
            protectedApps = listOf(
                ProtectedAppItem(
                    id = "app-1password",
                    name = "1Password",
                    packageName = "com.onepassword.android",
                    categoryLabel = "Password Manager",
                    isProtected = true,
                ),
                ProtectedAppItem(
                    id = "app-keychain",
                    name = "Android Keystore",
                    packageName = "com.android.keychain",
                    categoryLabel = "System Credentials",
                    isProtected = true,
                ),
                ProtectedAppItem(
                    id = "app-banking",
                    name = "Mercury Banking",
                    packageName = "com.mercury.mobile",
                    categoryLabel = "Finance",
                    isProtected = true,
                ),
                ProtectedAppItem(
                    id = "app-messages",
                    name = "Messages",
                    packageName = "com.google.android.apps.messaging",
                    categoryLabel = "Private Comms",
                    isProtected = false,
                ),
            ),
            account = AccountSessionState.SignedIn(
                displayName = "Jun",
                email = "jun@goat.si",
                initials = "J",
                workspaceLabel = "GOAT Personal",
            ),
            isOffline = false,
        )
    }
}
