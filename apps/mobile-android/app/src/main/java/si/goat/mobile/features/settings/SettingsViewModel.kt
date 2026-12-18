package si.goat.mobile.features.settings

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.NotificationPrivacyMode

class SettingsViewModel(
    private val service: SettingsService,
    private val scope: CoroutineScope,
    private val biometricAuthorizer: M4CBiometricAuthorizer = FailClosedM4CBiometricAuthorizer(),
) {
    private val _uiState = MutableStateFlow(SettingsUiState())
    val uiState: StateFlow<SettingsUiState> = _uiState.asStateFlow()

    private var loadGeneration = 0L
    private var appearanceGeneration = 0L
    private var privacyGeneration = 0L

    fun load(preserveBanner: Boolean = false) {
        val gen = ++loadGeneration
        _uiState.update {
            it.copy(
                loadState = SettingsLoadState.Loading,
                actionErrorMessage = null,
                statusBannerMessage = if (preserveBanner) it.statusBannerMessage else null,
            )
        }
        scope.launch {
            when (val res = service.loadSettings()) {
                is M4CResult.Failure -> {
                    if (gen != loadGeneration) return@launch
                    _uiState.update { it.copy(loadState = SettingsLoadState.Failed(res.error.message)) }
                }
                is M4CResult.Success -> {
                    if (gen != loadGeneration) return@launch
                    _uiState.update { it.copy(loadState = SettingsLoadState.Loaded(res.value)) }
                }
            }
        }
    }

    fun updateAppearance(preference: AppThemeMode, onApplied: ((AppThemeMode) -> Unit)? = null) {
        val gen = ++appearanceGeneration
        _uiState.update { it.copy(actionErrorMessage = null) }
        scope.launch {
            when (val res = service.updateAppearance(preference)) {
                is M4CResult.Failure -> {
                    if (gen != appearanceGeneration) return@launch
                    _uiState.update { it.copy(actionErrorMessage = res.error.message) }
                }
                is M4CResult.Success -> {
                    if (gen != appearanceGeneration) return@launch
                    _uiState.update {
                        it.copy(
                            loadState = SettingsLoadState.Loaded(res.value),
                            statusBannerMessage = "Appearance set to ${preference.label}.",
                        )
                    }
                    onApplied?.invoke(preference)
                }
            }
        }
    }

    fun updateNotificationPrivacy(mode: NotificationPrivacyMode) {
        val gen = ++privacyGeneration
        _uiState.update { it.copy(actionErrorMessage = null) }
        scope.launch {
            when (val res = service.updateNotificationPrivacy(mode)) {
                is M4CResult.Failure -> {
                    if (gen != privacyGeneration) return@launch
                    _uiState.update { it.copy(actionErrorMessage = res.error.message) }
                }
                is M4CResult.Success -> {
                    if (gen != privacyGeneration) return@launch
                    _uiState.update {
                        it.copy(
                            loadState = SettingsLoadState.Loaded(res.value),
                            statusBannerMessage = "Lock-screen privacy set to ${mode.title}.",
                        )
                    }
                }
            }
        }
    }

    fun setPushNotificationsEnabled(enabled: Boolean) {
        _uiState.update { it.copy(actionErrorMessage = null) }
        scope.launch {
            when (val res = service.setPushNotificationsEnabled(enabled)) {
                is M4CResult.Failure -> _uiState.update { it.copy(actionErrorMessage = res.error.message) }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        loadState = SettingsLoadState.Loaded(res.value),
                        statusBannerMessage = if (enabled) "Push notifications enabled." else "Push notifications paused.",
                    )
                }
            }
        }
    }

    fun setQuietHoursEnabled(enabled: Boolean) {
        _uiState.update { it.copy(actionErrorMessage = null) }
        scope.launch {
            when (val res = service.setQuietHoursEnabled(enabled)) {
                is M4CResult.Failure -> _uiState.update { it.copy(actionErrorMessage = res.error.message) }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        loadState = SettingsLoadState.Loaded(res.value),
                        statusBannerMessage = if (enabled) "Quiet hours enabled." else "Quiet hours disabled.",
                    )
                }
            }
        }
    }

    fun setShowAgentCursor(enabled: Boolean) {
        _uiState.update { it.copy(actionErrorMessage = null) }
        scope.launch {
            when (val res = service.setShowAgentCursor(enabled)) {
                is M4CResult.Failure -> _uiState.update { it.copy(actionErrorMessage = res.error.message) }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        loadState = SettingsLoadState.Loaded(res.value),
                        statusBannerMessage = if (enabled) {
                            "Agent cursor overlay enabled."
                        } else {
                            "Agent cursor overlay hidden."
                        },
                    )
                }
            }
        }
    }

    /** Changing biometric lock status fails closed unless biometric authorization succeeds. */
    fun setRequireBiometricLock(enabled: Boolean) {
        if (_uiState.value.isMutating) return
        _uiState.update { it.copy(isMutating = true, actionErrorMessage = null) }
        scope.launch {
            val reason = if (enabled) {
                "Authenticate to require biometrics for GOAT approvals and lock."
            } else {
                "Authenticate to disable biometric lock on this device."
            }
            when (val outcome = biometricAuthorizer.authorize(reason)) {
                M4CBiometricOutcome.Authorized -> {
                    when (val res = service.setRequireBiometricLock(enabled)) {
                        is M4CResult.Failure -> _uiState.update {
                            it.copy(isMutating = false, actionErrorMessage = res.error.message)
                        }
                        is M4CResult.Success -> _uiState.update {
                            it.copy(
                                isMutating = false,
                                loadState = SettingsLoadState.Loaded(res.value),
                                statusBannerMessage = if (enabled) "Biometric lock enabled." else "Biometric lock disabled.",
                            )
                        }
                    }
                }
                M4CBiometricOutcome.Cancelled -> _uiState.update {
                    it.copy(
                        isMutating = false,
                        actionErrorMessage = "Biometric verification cancelled; lock setting unchanged.",
                    )
                }
                is M4CBiometricOutcome.Denied -> _uiState.update {
                    it.copy(
                        isMutating = false,
                        actionErrorMessage = "Biometric verification denied: ${outcome.detail}",
                    )
                }
                is M4CBiometricOutcome.Unavailable -> _uiState.update {
                    it.copy(
                        isMutating = false,
                        actionErrorMessage = "Biometric lock change blocked: ${outcome.detail}",
                    )
                }
            }
        }
    }

    fun toggleProtectedApp(appId: String) {
        val current = _uiState.value.snapshot?.protectedApps?.firstOrNull { it.id == appId } ?: return
        _uiState.update { it.copy(actionErrorMessage = null) }
        scope.launch {
            val nextProtected = !current.isProtected
            when (val res = service.setProtectedAppEnabled(appId, nextProtected)) {
                is M4CResult.Failure -> _uiState.update { it.copy(actionErrorMessage = res.error.message) }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        loadState = SettingsLoadState.Loaded(res.value),
                        statusBannerMessage = if (nextProtected) {
                            "${current.name} added to protected apps."
                        } else {
                            "${current.name} removed from protected apps."
                        },
                    )
                }
            }
        }
    }

    fun requestSignOutConfirmation() {
        val account = _uiState.value.snapshot?.account as? AccountSessionState.SignedIn ?: return
        _uiState.update { it.copy(pendingConfirmation = PendingSettingsConfirmation.SignOut(account.email)) }
    }

    fun cancelConfirmation() {
        _uiState.update { it.copy(pendingConfirmation = null) }
    }

    fun confirmSignOut() {
        val pending = _uiState.value.pendingConfirmation ?: return
        if (_uiState.value.isMutating || pending !is PendingSettingsConfirmation.SignOut) return
        _uiState.update { it.copy(pendingConfirmation = null, isMutating = true, actionErrorMessage = null) }
        scope.launch {
            when (val res = service.signOut()) {
                is M4CResult.Failure -> _uiState.update {
                    it.copy(isMutating = false, actionErrorMessage = res.error.message)
                }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        isMutating = false,
                        loadState = SettingsLoadState.Loaded(res.value),
                        statusBannerMessage = "Signed out of this device.",
                    )
                }
            }
        }
    }

    fun signBackIn() {
        if (_uiState.value.isMutating) return
        _uiState.update { it.copy(isMutating = true, actionErrorMessage = null) }
        scope.launch {
            when (val res = service.signBackIn()) {
                is M4CResult.Failure -> _uiState.update {
                    it.copy(isMutating = false, actionErrorMessage = res.error.message)
                }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        isMutating = false,
                        loadState = SettingsLoadState.Loaded(res.value),
                        statusBannerMessage = "Signed back in.",
                    )
                }
            }
        }
    }
}
