package si.goat.mobile.features.settings.machines

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.UnconfiguredSettingsSuiteService
import si.goat.mobile.features.settings.pages.providers

data class CheckedEnvironmentRelease(
    val fromVersion: String,
    val targetVersion: String?,
    val report: EnvironmentUpdateReport? = null,
)

data class SettingsEnvironmentDetailUiState(
    val environmentId: String,
    val loading: Boolean = false,
    val loaded: Boolean = false,
    val detail: EnvironmentDetailData? = null,
    val loadError: String? = null,
    val connectionExpanded: Boolean = false,
    val pendingAction: String? = null,
    val error: String? = null,
    val notice: String? = null,
    val checkedRelease: CheckedEnvironmentRelease? = null,
    val pendingHubConfirm: HubConfirmDialogCopy? = null,
    val pendingServerUpdateConfirm: ServerUpdateConfirmCopy? = null,
    val pendingRemoveConfirm: Boolean = false,
    val removed: Boolean = false,
) {
    /** RN SettingsEnvironmentDetailRouteScreen.tsx:270: environment label or "Environment". */
    val title: String get() = detail?.label?.takeIf { it.isNotBlank() } ?: "Environment"

    val isMissing: Boolean get() = !removed && loaded && loadError == null && detail == null

    val hubCandidate: MobileHubCandidateEvaluation?
        get() = detail?.takeIf { !it.isRelayManaged }?.let {
            evaluateMobileHubCandidate(it.toSummary(), it.currentHub)
        }

    val isConnected: Boolean get() = detail?.let { it.enabled && it.connected } == true

    val isAllowed: Boolean get() = isConnected && detail?.sessionAuthenticated == true &&
        detail.sessionFailed == false && detail.canMaintain

    val isRunningUpdate: Boolean get() = detail?.updateState?.status == "running"

    val isProviderBusy: Boolean
        get() = detail?.providers?.any {
            it.updateState?.status == "running" || it.updateState?.status == "queued"
        } == true

    val isBusy: Boolean get() = !isConnected || pendingAction != null || isRunningUpdate || isProviderBusy

    val isDisabled: Boolean get() = !isAllowed || isBusy

    val matchingCheckedRelease: CheckedEnvironmentRelease?
        get() = checkedRelease?.takeIf { it.fromVersion == detail?.serverVersion }
}

/**
 * ViewModel for SettingsEnvironmentDetail (RN SettingsEnvironmentDetailRouteScreen.tsx &
 * WorktreeCleanupSection.tsx).
 */
class SettingsEnvironmentDetailViewModel(
    private val environmentId: String,
    private val service: SettingsSuiteService = UnconfiguredSettingsSuiteService(),
) : ViewModel() {
    private val state = MutableStateFlow(SettingsEnvironmentDetailUiState(environmentId = environmentId))
    val uiState: StateFlow<SettingsEnvironmentDetailUiState> = state.asStateFlow()

    fun load() {
        state.update { it.copy(loading = true, loadError = null) }
        viewModelScope.launch {
            when (val result = service.loadEnvironmentDetail(environmentId)) {
                is M4CResult.Success -> {
                    val data = result.value
                    state.update { it.copy(loading = false, loaded = true, detail = data, loadError = null) }
                    val preview = data?.worktreePreview
                    if (preview != null && preview.seenAt == null) {
                        markPreviewSeen(preview.id)
                    }
                }
                is M4CResult.Failure -> state.update {
                    it.copy(loading = false, loaded = true, loadError = result.error.message)
                }
            }
        }
    }

    private fun markPreviewSeen(previewId: String) {
        viewModelScope.launch {
            val result = service.respondWorktreeCleanupPreview(environmentId, previewId, "seen")
            if (result is M4CResult.Success) {
                state.update { it.copy(detail = result.value) }
            }
        }
    }

    fun toggleConnectionExpanded() = state.update { it.copy(connectionExpanded = !it.connectionExpanded) }

    fun requestSetAsHub() {
        val current = state.value
        val detail = current.detail ?: return
        val candidate = current.hubCandidate ?: return
        if (!candidate.canSetAsHub || current.pendingAction != null) return
        val copy = hubConfirmDialogCopy(detail.label, detail.currentHub?.label, candidate)
        state.update { it.copy(pendingHubConfirm = copy) }
    }

    fun dismissHubConfirm() = state.update { it.copy(pendingHubConfirm = null) }

    fun confirmSetAsHub() {
        val detail = state.value.detail ?: return
        state.update { it.copy(pendingHubConfirm = null) }
        runAction("hub") {
            when (val result = service.setEnvironmentAsHub(environmentId)) {
                is M4CResult.Success -> state.update {
                    it.copy(detail = result.value, notice = "${detail.label} is now your main computer.")
                }
                is M4CResult.Failure -> state.update { it.copy(error = result.error.message) }
            }
        }
    }

    fun reconnect() {
        runAction("reconnect") {
            when (val result = service.reconnectEnvironment(environmentId)) {
                is M4CResult.Success -> state.update { it.copy(detail = result.value) }
                is M4CResult.Failure -> state.update { it.copy(error = result.error.message) }
            }
        }
    }

    fun setEnabled(enabled: Boolean) {
        runAction("enable") {
            when (val result = service.setEnvironmentEnabled(environmentId, enabled)) {
                is M4CResult.Success -> state.update { it.copy(detail = result.value) }
                is M4CResult.Failure -> state.update { it.copy(error = result.error.message) }
            }
        }
    }

    fun updateConnectionDetails(label: String, displayUrl: String?) {
        if (state.value.detail == null) return
        val cleanLabel = label.trim()
        if (cleanLabel.isEmpty()) {
            state.update { it.copy(error = "Enter a machine label.") }
            return
        }
        val cleanUrl = displayUrl?.trim()?.takeIf { it.isNotEmpty() }
        runAction("connection-edit") {
            when (val result = service.updateEnvironmentConnectionDetails(environmentId, cleanLabel, cleanUrl)) {
                is M4CResult.Success -> state.update {
                    it.copy(
                        detail = result.value,
                        error = null,
                        notice = "Connection settings saved.",
                    )
                }
                is M4CResult.Failure -> state.update { it.copy(error = result.error.message, notice = null) }
            }
        }
    }

    fun tryDirectConnection() {
        val current = state.value.detail ?: return
        runAction("direct-probe") {
            when (val result = service.probeEnvironmentDirectConnection(environmentId)) {
                is M4CResult.Success -> {
                    val isDirect = result.value.directConnection.activePath.equals("Direct", ignoreCase = true)
                    state.update {
                        it.copy(
                            detail = result.value,
                            error = null,
                            notice = if (isDirect) {
                                "Direct connection verified."
                            } else {
                                "Could not reach ${current.label} directly; staying on relay."
                            },
                        )
                    }
                }
                is M4CResult.Failure -> state.update { it.copy(error = result.error.message, notice = null) }
            }
        }
    }

    fun addDirectAddress(rawAddress: String): String? {
        val trimmed = rawAddress.trim()
        if (trimmed.isEmpty()) return "Enter an IP address or hostname."
        if (trimmed.any { it.isWhitespace() } || trimmed.contains("://")) {
            return "Enter an IP address or hostname without a scheme (for example 100.64.0.10 or studio.ts.net:47022)."
        }
        val current = state.value.detail ?: return null
        if (current.directConnection.savedAddresses.any { it.address.equals(trimmed, ignoreCase = true) }) {
            return "That address is already saved."
        }
        runAction("direct-add") {
            when (val result = service.addEnvironmentDirectAddress(environmentId, trimmed)) {
                is M4CResult.Success -> state.update { it.copy(detail = result.value, error = null) }
                is M4CResult.Failure -> state.update { it.copy(error = result.error.message, notice = null) }
            }
        }
        return null
    }

    fun removeDirectAddress(address: String) {
        if (state.value.detail == null) return
        runAction("direct-remove") {
            when (val result = service.removeEnvironmentDirectAddress(environmentId, address)) {
                is M4CResult.Success -> state.update { it.copy(detail = result.value, error = null) }
                is M4CResult.Failure -> state.update { it.copy(error = result.error.message, notice = null) }
            }
        }
    }

    fun requestRemove() = state.update { it.copy(pendingRemoveConfirm = true) }

    fun dismissRemoveConfirm() = state.update { it.copy(pendingRemoveConfirm = false) }

    fun confirmRemove() {
        state.update { it.copy(pendingRemoveConfirm = false) }
        runAction("remove") {
            when (val result = service.removeEnvironment(environmentId)) {
                is M4CResult.Success -> state.update { it.copy(detail = null, removed = true) }
                is M4CResult.Failure -> state.update { it.copy(error = result.error.message) }
            }
        }
    }

    fun updateWorktreeKeepRecent(raw: String): Boolean {
        val parsed = parseWorktreeCleanupNumber(raw, 1000)
        if (parsed.isFailure) return false
        val value = parsed.getOrNull()
        if (value == state.value.detail?.worktreeCleanup?.worktreeKeepRecent) return true
        writeWorktreeCleanup(WorktreeCleanupPatch(hasWorktreeKeepRecent = true, worktreeKeepRecent = value))
        return true
    }

    fun updateWorktreeAfterDays(raw: String): Boolean {
        val parsed = parseWorktreeCleanupNumber(raw, 3650)
        if (parsed.isFailure) return false
        val value = parsed.getOrNull()
        if (value == state.value.detail?.worktreeCleanup?.worktreeAfterDays) return true
        writeWorktreeCleanup(WorktreeCleanupPatch(hasWorktreeAfterDays = true, worktreeAfterDays = value))
        return true
    }

    fun updateWorktreeSnapshotDays(raw: String): Boolean {
        val parsed = parseWorktreeCleanupNumber(raw, 3650)
        if (parsed.isFailure) return false
        val value = parsed.getOrNull()
        if (value == state.value.detail?.worktreeCleanup?.worktreeSnapshotDays) return true
        writeWorktreeCleanup(WorktreeCleanupPatch(hasWorktreeSnapshotDays = true, worktreeSnapshotDays = value))
        return true
    }

    fun setWorktreeOnArchive(enabled: Boolean) =
        writeWorktreeCleanup(WorktreeCleanupPatch(worktreeOnArchive = enabled))

    fun setWorktreeSnapshotChanges(enabled: Boolean) =
        writeWorktreeCleanup(WorktreeCleanupPatch(worktreeSnapshotChanges = enabled))

    fun setWorktreeCleanupPreview(enabled: Boolean) =
        writeWorktreeCleanup(WorktreeCleanupPatch(worktreeCleanupPreview = enabled))

    fun turnOffWorktreeCleanup() = writeWorktreeCleanup(WORKTREE_CLEANUP_OFF)

    fun confirmWorktreeCleanupNow() {
        val previewId = state.value.detail?.worktreePreview?.id ?: return
        if (state.value.detail?.canUpdateSettings != true) return
        runAction("cleanup-confirm") {
            when (val result = service.respondWorktreeCleanupPreview(environmentId, previewId, "confirm")) {
                is M4CResult.Success -> state.update { it.copy(detail = result.value) }
                is M4CResult.Failure -> state.update {
                    it.copy(error = "Could not clean up worktrees: ${result.error.message}")
                }
            }
        }
    }

    private fun writeWorktreeCleanup(patch: WorktreeCleanupPatch) {
        if (state.value.detail?.canUpdateSettings != true) return
        runAction("cleanup") {
            when (val result = service.updateWorktreeCleanup(environmentId, patch)) {
                is M4CResult.Success -> state.update { it.copy(detail = result.value) }
                is M4CResult.Failure -> state.update {
                    it.copy(error = "Could not save settings: ${result.error.message}")
                }
            }
        }
    }

    fun checkForUpdates() {
        val current = state.value
        val detail = current.detail ?: return
        if (current.isDisabled) return
        runAction("check") {
            val fromVersion = detail.serverVersion
            when (val result = service.checkEnvironmentUpdate(environmentId)) {
                is M4CResult.Success -> {
                    // The reload carries what the check said about runtimes and failures. An older version's answer is dropped.
                    val reloaded = (service.loadEnvironmentDetail(environmentId) as? M4CResult.Success)?.value
                    state.update {
                        it.copy(
                            detail = reloaded ?: it.detail,
                            checkedRelease = CheckedEnvironmentRelease(reloaded?.serverVersion ?: fromVersion, result.value, reloaded?.updateReport),
                        )
                    }
                }
                is M4CResult.Failure -> state.update { it.copy(checkedRelease = null, error = result.error.message) }
            }
        }
    }

    fun requestServerUpdate() {
        val current = state.value
        val detail = current.detail ?: return
        val targetVersion = current.matchingCheckedRelease?.targetVersion ?: return
        if (current.isDisabled || !supportsEnvironmentUpdate(detail.capabilities)) return
        val body = if (detail.capabilities.serverSelfUpdate == "desktop-managed") {
            "Install GOAT $targetVersion. The desktop app will close and relaunch. Running threads may be interrupted."
        } else {
            "Install GOAT $targetVersion. The server will restart and reconnect. Running threads may be interrupted."
        }
        state.update {
            it.copy(
                pendingServerUpdateConfirm = ServerUpdateConfirmCopy(
                    targetVersion = targetVersion,
                    title = "Update ${detail.label}?",
                    message = body,
                ),
            )
        }
    }

    fun dismissServerUpdateConfirm() = state.update { it.copy(pendingServerUpdateConfirm = null) }

    fun confirmServerUpdate() {
        val confirm = state.value.pendingServerUpdateConfirm ?: return
        state.update { it.copy(pendingServerUpdateConfirm = null) }
        runAction("server") {
            when (val result = service.updateEnvironmentServer(environmentId, confirm.targetVersion)) {
                is M4CResult.Success -> state.update {
                    it.copy(
                        detail = result.value,
                        checkedRelease = null,
                        notice = "Updated to ${confirm.targetVersion}.",
                    )
                }
                is M4CResult.Failure -> state.update { it.copy(error = result.error.message) }
            }
        }
    }

    fun refreshProviders() {
        val current = state.value
        val detail = current.detail ?: return
        if (current.isBusy || !detail.canRead) return
        runAction("refresh") {
            when (val result = service.refreshEnvironmentProviders(environmentId)) {
                is M4CResult.Success -> state.update {
                    it.copy(detail = result.value, notice = "Provider status refreshed.")
                }
                is M4CResult.Failure -> state.update { it.copy(error = result.error.message) }
            }
        }
    }

    fun updateProvider(provider: EnvironmentProviderInfo) {
        val current = state.value
        val detail = current.detail ?: return
        if (current.isBusy || !detail.canManageProviders || !canUpdateEnvironmentProvider(provider)) return
        runAction(provider.instanceId) {
            when (val result = service.updateEnvironmentProvider(environmentId, provider.driver, provider.instanceId)) {
                is M4CResult.Success -> state.update { it.copy(detail = result.value) }
                is M4CResult.Failure -> state.update { it.copy(error = result.error.message) }
            }
        }
    }

    private fun runAction(label: String, block: suspend () -> Unit) {
        if (state.value.pendingAction != null) return
        state.update { it.copy(pendingAction = label, error = null, notice = null) }
        viewModelScope.launch {
            try {
                block()
            } finally {
                state.update { it.copy(pendingAction = null) }
            }
        }
    }
}
