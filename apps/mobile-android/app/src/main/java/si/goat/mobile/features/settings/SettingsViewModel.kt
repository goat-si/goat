package si.goat.mobile.features.settings

import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.NotificationPrivacyMode

class SettingsViewModel(
    private val service: SettingsService,
    private val scope: CoroutineScope,
    private val biometricAuthorizer: M4CBiometricAuthorizer = FailClosedM4CBiometricAuthorizer(),
) {
    private val _uiState = MutableStateFlow(SettingsUiState())
    val uiState: StateFlow<SettingsUiState> = _uiState.asStateFlow()

    /**
     * Strict FIFO serialization mutex across all Settings writes so concurrent operations
     * execute in order against authoritative service state, never publish stale snapshots,
     * and never drop completion callbacks (e.g., [updateAppearance]'s `onApplied`).
     */
    private val writeMutex = Mutex()
    private val activeWrites = AtomicInteger(0)
    private val biometricGateInFlight = AtomicBoolean(false)
    private val loadGeneration = AtomicLong(0L)

    private inline fun runSerializedWrite(crossinline block: suspend () -> Unit) {
        activeWrites.incrementAndGet()
        _uiState.update { it.copy(isMutating = true, actionErrorMessage = null) }
        scope.launch {
            try {
                writeMutex.withLock {
                    loadGeneration.incrementAndGet()
                    block()
                    loadGeneration.incrementAndGet()
                }
            } finally {
                val remaining = activeWrites.decrementAndGet()
                if (remaining <= 0) {
                    _uiState.update { it.copy(isMutating = false) }
                }
            }
        }
    }

    private fun tryConsumePendingSignOut(): PendingSettingsConfirmation.SignOut? {
        var consumed: PendingSettingsConfirmation.SignOut? = null
        _uiState.update { state ->
            consumed = null
            val pending = state.pendingConfirmation as? PendingSettingsConfirmation.SignOut
            if (state.isMutating || pending == null) {
                state
            } else {
                consumed = pending
                state.copy(pendingConfirmation = null, actionErrorMessage = null)
            }
        }
        return consumed
    }

    private fun tryConsumePendingUnshield(): PendingSettingsConfirmation.UnshieldProtectedApp? {
        var consumed: PendingSettingsConfirmation.UnshieldProtectedApp? = null
        _uiState.update { state ->
            consumed = null
            val pending = state.pendingConfirmation as? PendingSettingsConfirmation.UnshieldProtectedApp
            if (state.isMutating || pending == null) {
                state
            } else {
                consumed = pending
                state.copy(pendingConfirmation = null, actionErrorMessage = null)
            }
        }
        return consumed
    }

    fun load(preserveBanner: Boolean = false) {
        val gen = loadGeneration.incrementAndGet()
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
                    if (gen != loadGeneration.get()) return@launch
                    _uiState.update { it.copy(loadState = SettingsLoadState.Failed(res.error.message)) }
                }
                is M4CResult.Success -> {
                    if (gen != loadGeneration.get()) return@launch
                    _uiState.update { it.copy(loadState = SettingsLoadState.Loaded(res.value)) }
                }
            }
        }
    }

    fun updateAppearance(preference: AppThemeMode, onApplied: ((AppThemeMode) -> Unit)? = null) {
        runSerializedWrite {
            when (val res = service.updateAppearance(preference)) {
                is M4CResult.Failure -> _uiState.update { it.copy(actionErrorMessage = res.error.message) }
                is M4CResult.Success -> {
                    _uiState.update {
                        it.copy(
                            loadState = SettingsLoadState.Loaded(res.value),
                            statusBannerMessage = "Appearance set to ${preference.label}.",
                        )
                    }
                    onApplied?.invoke(res.value.appearance)
                }
            }
        }
    }

    fun updateNotificationPrivacy(mode: NotificationPrivacyMode) {
        runSerializedWrite {
            when (val res = service.updateNotificationPrivacy(mode)) {
                is M4CResult.Failure -> _uiState.update { it.copy(actionErrorMessage = res.error.message) }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        loadState = SettingsLoadState.Loaded(res.value),
                        statusBannerMessage = "Lock-screen privacy set to ${mode.title}.",
                    )
                }
            }
        }
    }

    fun setPushNotificationsEnabled(enabled: Boolean) {
        runSerializedWrite {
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
        runSerializedWrite {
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
        runSerializedWrite {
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
        if (!biometricGateInFlight.compareAndSet(false, true)) return
        runSerializedWrite {
            try {
                val reason = if (enabled) {
                    "Authenticate to require biometrics for GOAT approvals and lock."
                } else {
                    "Authenticate to disable biometric lock on this device."
                }
                when (val outcome = biometricAuthorizer.authorize(reason)) {
                    M4CBiometricOutcome.Authorized -> {
                        when (val res = service.setRequireBiometricLock(enabled)) {
                            is M4CResult.Failure -> _uiState.update {
                                it.copy(actionErrorMessage = res.error.message)
                            }
                            is M4CResult.Success -> _uiState.update {
                                it.copy(
                                    loadState = SettingsLoadState.Loaded(res.value),
                                    statusBannerMessage = if (enabled) "Biometric lock enabled." else "Biometric lock disabled.",
                                )
                            }
                        }
                    }
                    M4CBiometricOutcome.Cancelled -> _uiState.update {
                        it.copy(actionErrorMessage = "Biometric verification cancelled; lock setting unchanged.")
                    }
                    is M4CBiometricOutcome.Denied -> _uiState.update {
                        it.copy(actionErrorMessage = "Biometric verification denied: ${outcome.detail}")
                    }
                    is M4CBiometricOutcome.Unavailable -> _uiState.update {
                        it.copy(actionErrorMessage = "Biometric lock change blocked: ${outcome.detail}")
                    }
                }
            } finally {
                biometricGateInFlight.set(false)
            }
        }
    }

    /**
     * Canonical UI entry point for toggling a Protected App:
     * - Enabling protection (shielding) applies immediately via serialized write.
     * - Removing protection (unshielding) opens an explicit confirmation dialog and subsequently
     *   requires biometric authorization via [confirmUnshieldProtectedApp] / [confirmPendingAction].
     */
    fun requestProtectedAppToggle(appId: String) {
        val current = _uiState.value.snapshot?.protectedApps?.firstOrNull { it.id == appId } ?: return
        if (!current.isProtected) {
            shieldProtectedApp(current)
            return
        }
        if (_uiState.value.isMutating) return
        _uiState.update {
            it.copy(
                actionErrorMessage = null,
                pendingConfirmation = PendingSettingsConfirmation.UnshieldProtectedApp(
                    appId = current.id,
                    appName = current.name,
                    packageName = current.packageName,
                    categoryLabel = current.categoryLabel,
                ),
            )
        }
    }

    /**
     * Confirms unshielding a Protected App and enforces fail-closed biometric authorization
     * before calling [SettingsService.setProtectedAppEnabled].
     */
    fun confirmUnshieldProtectedApp() {
        val pending = tryConsumePendingUnshield() ?: return
        executeBiometricGatedUnshield(appId = pending.appId, appName = pending.appName)
    }

    /**
     * Legacy direct toggle entry point kept strictly for backward compatibility with existing
     * unit test contracts outside Wave 7F ownership (`M4CSettingsAndMachinesTest`). Still enforces
     * fail-closed biometric authorization when unshielding. All UI surfaces MUST call
     * [requestProtectedAppToggle] + [confirmPendingAction].
     */
    @Deprecated(
        message = "Use requestProtectedAppToggle + confirmPendingAction so explicit confirmation precedes biometric unshielding.",
        replaceWith = ReplaceWith("requestProtectedAppToggle(appId)"),
    )
    fun toggleProtectedApp(appId: String) {
        val current = _uiState.value.snapshot?.protectedApps?.firstOrNull { it.id == appId } ?: return
        if (!current.isProtected) {
            shieldProtectedApp(current)
        } else {
            executeBiometricGatedUnshield(appId = current.id, appName = current.name)
        }
    }

    private fun shieldProtectedApp(app: ProtectedAppItem) {
        runSerializedWrite {
            when (val res = service.setProtectedAppEnabled(app.id, true)) {
                is M4CResult.Failure -> _uiState.update { it.copy(actionErrorMessage = res.error.message) }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        loadState = SettingsLoadState.Loaded(res.value),
                        statusBannerMessage = "${app.name} added to protected apps.",
                    )
                }
            }
        }
    }

    private fun executeBiometricGatedUnshield(appId: String, appName: String) {
        if (!biometricGateInFlight.compareAndSet(false, true)) return
        runSerializedWrite {
            try {
                val reason = "Authenticate to remove agent protection for $appName."
                when (val outcome = biometricAuthorizer.authorize(reason)) {
                    M4CBiometricOutcome.Authorized -> {
                        when (val res = service.setProtectedAppEnabled(appId, false)) {
                            is M4CResult.Failure -> _uiState.update {
                                it.copy(actionErrorMessage = res.error.message)
                            }
                            is M4CResult.Success -> _uiState.update {
                                it.copy(
                                    loadState = SettingsLoadState.Loaded(res.value),
                                    statusBannerMessage = "$appName removed from protected apps. Toggle back on anytime to re-shield.",
                                )
                            }
                        }
                    }
                    M4CBiometricOutcome.Cancelled -> _uiState.update {
                        it.copy(actionErrorMessage = "Biometric verification cancelled; $appName remains protected.")
                    }
                    is M4CBiometricOutcome.Denied -> _uiState.update {
                        it.copy(actionErrorMessage = "Biometric verification denied; $appName remains protected (${outcome.detail}).")
                    }
                    is M4CBiometricOutcome.Unavailable -> _uiState.update {
                        it.copy(actionErrorMessage = "Unshielding $appName blocked: ${outcome.detail}")
                    }
                }
            } finally {
                biometricGateInFlight.set(false)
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

    fun confirmPendingAction() {
        when (_uiState.value.pendingConfirmation) {
            is PendingSettingsConfirmation.SignOut -> confirmSignOut()
            is PendingSettingsConfirmation.UnshieldProtectedApp -> confirmUnshieldProtectedApp()
            null -> Unit
        }
    }

    fun confirmSignOut() {
        if (tryConsumePendingSignOut() == null) return
        runSerializedWrite {
            when (val res = service.signOut()) {
                is M4CResult.Failure -> _uiState.update { it.copy(actionErrorMessage = res.error.message) }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        loadState = SettingsLoadState.Loaded(res.value),
                        statusBannerMessage = "Signed out of this device.",
                    )
                }
            }
        }
    }

    fun signBackIn() {
        if (_uiState.value.isMutating) return
        runSerializedWrite {
            when (val res = service.signBackIn()) {
                is M4CResult.Failure -> _uiState.update { it.copy(actionErrorMessage = res.error.message) }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        loadState = SettingsLoadState.Loaded(res.value),
                        statusBannerMessage = "Signed back in.",
                    )
                }
            }
        }
    }
}
