package si.goat.mobile.features.cloudprojects

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/**
 * Account, cloud-run status, project overview/removal, QR approval, and incoming share inbox.
 * Removal stops at the first failure, clears removed checkouts' drafts when the A9 hook
 * (`NewTaskFlowStore` must index drafts by environment and project and expose
 * `removeDraftsFor(environmentId, projectId)`) is wired, and refreshes remaining groups after
 * partial failures (SettingsProjectOverviewRouteScreen.tsx:259-299).
 * QR approval provisions when needed, re-checks expiry immediately before signing, and refuses any
 * signer that is not Android Keystore biometric AES (QrApprovalSheet.tsx:411-490, biometricGate.ts:122).
 */
class CloudAndProjectsViewModel(
    private val repository: CloudProjectsRepository,
    private val signer: ApprovalSigner = UnavailableApprovalSigner,
    nowSec: (() -> Long)? = null,
    private val nowMs: () -> Long = { nowSec?.invoke()?.times(1000L) ?: System.currentTimeMillis() },
    generateGrantId: () -> String = ::generateWebGrantId,
    draftCleaner: RemovedProjectDraftCleaner? = null,
) : ViewModel() {
    private val _uiState = MutableStateFlow(CloudProjectsUiState())
    val uiState: StateFlow<CloudProjectsUiState> = _uiState.asStateFlow()
    private var qrClock: Job? = null
    private fun isCurrent(qr: QrApprovalUiState) = _uiState.value.qr.payload === qr.payload
    private val signing = QrApprovalSigning(repository, signer, nowMs, generateGrantId, ::isCurrent)
    private val projects = ProjectOverviewController(
        repository = repository,
        projectOps = ProjectManagementCoordinator(repository, draftCleaner),
        readState = { _uiState.value },
        update = ::update,
    )
    private var signInGeneration = 0L

    /** apps/mobile/src/features/connection/MobileAccountSignInCard.tsx:388-411,498-506. */
    fun refreshAccount() {
        val generation = signInGeneration
        viewModelScope.launch {
            val result = repositoryResult { repository.refreshAccount() }
            if (generation != signInGeneration) return@launch
            update { copy(account = result.getOrElse { account.copy(error = sanitizeAccountError(it)) }) }
        }
    }

    fun signIn() = mutateAccount(
        start = { copy(status = CloudAccountStatus.SIGNING_IN, browserFlow = null, error = null, busyMachineId = null) },
        operation = repository::signIn,
    )

    fun cancelSignIn() = mutateAccount(operation = repository::cancelSignIn)

    fun continueSignIn() = mutateAccount(operation = repository::continueSignIn)

    fun signOut() = mutateAccount { repository.signOut().map { CloudAccountSnapshot() } }

    fun requestMachineApproval(nodeId: String) = mutateAccount(
        start = { copy(busyMachineId = nodeId, error = null) },
    ) { repository.requestMachineApproval(nodeId).map { it.copy(busyMachineId = null) } }

    private fun mutateAccount(
        start: CloudAccountSnapshot.() -> CloudAccountSnapshot = { this },
        operation: suspend () -> Result<CloudAccountSnapshot>,
    ) {
        val generation = ++signInGeneration
        update { copy(account = account.start()) }
        viewModelScope.launch {
            if (generation != signInGeneration) return@launch
            val result = try {
                repositoryResult(operation)
            } catch (cancelled: CancellationException) {
                if (generation == signInGeneration) update { copy(account = account.endAccountFlow()) }
                throw cancelled
            }
            if (generation != signInGeneration) return@launch
            update { copy(account = result.getOrElse { account.endAccountFlow(it) }) }
        }
    }

    private var cloudGeneration = 0L

    fun loadCloudRun(threadId: String) {
        viewModelScope.launch {
            if (uiState.value.retryingCloudRun && threadId == uiState.value.cloudThreadId) return@launch
            val generation = ++cloudGeneration
            if (threadId != uiState.value.cloudThreadId) {
                update { copy(cloudThreadId = threadId, cloudRun = null, cloudRetryError = null) }
            }
            val result = repository.latestCloudRun(threadId)
            if (generation == cloudGeneration) {
                result.onSuccess { card -> update { copy(cloudRun = card, cloudRetryError = null) } }
            }
        }
    }

    /** apps/mobile/src/features/threads/ThreadRouteScreen.tsx:1066-1095. */
    fun retryCloudRun(threadId: String) {
        viewModelScope.launch {
            if (!uiState.value.canRetryCloudRun(threadId)) return@launch
            val generation = ++cloudGeneration
            update { copy(retryingCloudRun = true, cloudRetryError = null) }
            try {
                repository.retryCloudRun(threadId).getOrThrow()
                if (generation != cloudGeneration) return@launch
                update { copy(cloudRun = cloudRun?.copy(hasRetryMetadata = false)) }
                val card = repository.latestCloudRun(threadId).getOrThrow()
                if (generation == cloudGeneration) update { copy(cloudRun = card) }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                if (generation == cloudGeneration) {
                    update { copy(cloudRetryError = error.message?.takeIf { it.isNotBlank() } ?: "Failed to send message.") }
                }
            } finally {
                update { copy(retryingCloudRun = false) }
            }
        }
    }

    fun loadProjects() { viewModelScope.launch { projects.loadProjects() } }

    /** Settings scope filter actions (SettingsEnvironmentFilterHeader.tsx:128-229). */
    fun setOverviewEnvironments(environments: List<OverviewEnvironment>) = projects.setEnvironments(environments)

    fun selectAllOverviewEnvironments() = projects.selectAllEnvironments()

    fun toggleOverviewEnvironment(environmentId: String) = projects.toggleEnvironment(environmentId)

    fun selectOverviewProject(projectKey: String?) = projects.selectProject(projectKey)

    /** apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:242-284. */
    fun requestRemoval(
        groupId: String,
        checkout: CheckoutKey? = null,
        scopedMembers: List<ProjectCheckout>? = null,
    ) {
        if (_uiState.value.removing) return
        val generation = projects.nextRemovalGeneration()
        viewModelScope.launch { projects.requestRemoval(generation, groupId, checkout, scopedMembers) }
    }

    fun confirmRemoval() { viewModelScope.launch { projects.confirmRemoval() } }

    fun cancelRemoval() = projects.cancelRemoval()

    fun renameProject(groupId: String, newName: String) {
        viewModelScope.launch { projects.renameProject(groupId, newName) }
    }

    fun organizeProject(groupId: String, pinned: Boolean? = null, archived: Boolean? = null) {
        viewModelScope.launch { projects.organizeProject(groupId, pinned, archived) }
    }

    fun setProjectActionsEnabled(environmentId: String, projectId: String, enabled: Boolean) {
        viewModelScope.launch { projects.setActionsEnabled(environmentId, projectId, enabled) }
    }

    fun dismissAlert() = update { copy(alert = null) }

    fun scanQr(raw: String) {
        viewModelScope.launch {
            val now = nowMs()
            val classified = ApproveQrParser.classify(raw, now / 1000L) ?: return@launch
            qrClock?.cancel()
            when (classified) {
                is ApproveQrClassification.Invalid -> failQr(classified.reason, now, null)
                is ApproveQrClassification.Expired -> failQr(classified.reason, now, null)
                is ApproveQrClassification.Valid -> when (val payload = classified.payload) {
                    is ApproveQrPayload.MeshJoin -> openMesh(payload, now)
                    is ApproveQrPayload.TempWeb -> openWeb(payload, now)
                }
            }
        }
    }

    fun updateCode(code: String) {
        viewModelScope.launch {
            updateQr {
                val clamped = when (payload) {
                    is ApproveQrPayload.MeshJoin -> QrVerification.limitCodeInput(code, isMesh = true)
                    is ApproveQrPayload.TempWeb -> QrVerification.limitCodeInput(code, isMesh = false)
                    null -> code
                }
                copy(code = clamped, error = null)
            }
        }
    }

    fun selectHost(id: String) {
        viewModelScope.launch {
            updateQr {
                if (phase != QrApprovalPhase.REVIEW || bindingKey || selectedHostId == id) this
                else copy(selectedHostId = id, needsSignKeyBind = false, bindPendingOnDesktop = false, error = null)
            }
        }
    }

    fun approveQr() {
        viewModelScope.launch {
            val qr = _uiState.value.qr
            val payload = qr.payload ?: return@launch
            if (qr.phase != QrApprovalPhase.REVIEW || qr.bindingKey) return@launch
            when (payload) {
                is ApproveQrPayload.MeshJoin -> approveMesh(qr, payload)
                is ApproveQrPayload.TempWeb -> approveWeb(qr, payload)
            }
        }
    }

    fun closeQr() {
        viewModelScope.launch {
            qrClock?.cancel()
            update { copy(qr = QrApprovalUiState()) }
        }
    }

    /** apps/mobile/src/features/qr-approval/QrApprovalSheet.tsx:331-334. One clock per open request. */
    private fun startQrClock(payload: ApproveQrPayload) {
        qrClock = viewModelScope.launch {
            while (true) {
                val qr = uiState.value.qr
                if (qr.payload !== payload || qr.remainingMs == 0L) break
                delay(minOf(1000L, qr.remainingMs))
                updateQr { if (this.payload === payload) copy(nowMs = nowMs()) else this }
            }
        }
    }

    /** apps/mobile/src/features/sharing/incoming-share-inbox.ts:47-55. Publish inside the same lock. */
    private val shareOperations = Mutex()
    private var presentedShareId: String? = null
    private var failedConsumption: String? = null

    private suspend fun <T> repositoryResult(operation: suspend () -> Result<T>): Result<T> = try {
        Result.success(operation().getOrThrow())
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        Result.failure(error)
    }

    /** apps/mobile/src/features/sharing/IncomingShareProvider.tsx:55-74,105-126. */
    fun loadShares() {
        viewModelScope.launch {
            shareOperations.withLock {
                val imported = repositoryResult { repository.pendingShares(ingestNative = true) }
                val drafts = imported.getOrNull()
                    ?: repositoryResult { repository.pendingShares(ingestNative = false) }.getOrNull()
                val error = imported.exceptionOrNull()
                failedConsumption = null
                update {
                    copy(
                        shares = drafts?.let(IncomingShareModel::sortAndDedupe) ?: shares,
                        shareImportError = error?.let { it.message ?: "Could not import shared content." },
                    )
                }
                if (presentedShareId != uiState.value.pendingShare?.id) presentedShareId = null
            }
        }
    }

    /** apps/mobile/src/features/sharing/IncomingShareProvider.tsx:148-151. */
    fun getShare(shareId: String): IncomingShareDraft? =
        uiState.value.shares.firstOrNull { it.id == shareId }

    /** apps/mobile/src/Stack.tsx:548-562 and features/sharing/incoming-share-presentation.ts:16-60. */
    fun handOffShare(draftOpen: Boolean, onNewTaskDraft: (IncomingShareDraft) -> Unit) {
        val pending = uiState.value.pendingShare ?: return
        if (draftOpen || presentedShareId == pending.id) return
        presentedShareId = pending.id
        onNewTaskDraft(pending)
    }

    /** apps/mobile/src/features/sharing/IncomingShareProvider.tsx:127-135. */
    fun reserveShare(shareId: String, destination: IncomingShareDestination) {
        viewModelScope.launch {
            shareOperations.withLock {
                repositoryResult { repository.reserveShare(shareId, destination) }.fold(
                    onSuccess = { drafts -> update { copy(shares = IncomingShareModel.sortAndDedupe(drafts)) } },
                    onFailure = { error ->
                        update { copy(shareImportError = error.message ?: "Could not import shared content.") }
                    },
                )
            }
        }
    }

    /** apps/mobile/src/features/sharing/IncomingShareProvider.tsx:136-147. */
    fun releaseShareReservation(shareId: String, expectedDestination: IncomingShareDestination) {
        viewModelScope.launch {
            shareOperations.withLock {
                repositoryResult { repository.releaseShareReservation(shareId, expectedDestination) }.fold(
                    onSuccess = { drafts -> update { copy(shares = IncomingShareModel.sortAndDedupe(drafts)) } },
                    onFailure = { error ->
                        update { copy(shareImportError = error.message ?: "Could not import shared content.") }
                    },
                )
            }
        }
    }

    fun consumeShare(id: String) {
        viewModelScope.launch {
            shareOperations.withLock {
                if (uiState.value.shares.none { it.id == id }) return@withLock
                repositoryResult { repository.consumeShare(id) }.fold(
                    onSuccess = {
                        if (presentedShareId == id) presentedShareId = null
                        update { copy(shares = shares.filterNot { it.id == id }) }
                    },
                    onFailure = { error ->
                        failedConsumption = id
                        update { copy(shareImportError = error.message ?: "The shared content could not be saved.") }
                    },
                )
            }
        }
    }

    /** NewTaskDraftScreen.tsx:516-525: notify when an open draft's share vanishes from the inbox. */
    fun reportShareUnavailable() {
        update { copy(shareUnavailableAlert = true) }
    }

    fun dismissShareUnavailable() {
        update { copy(shareUnavailableAlert = false) }
    }

    fun dismissShareError() {
        failedConsumption = null
        update { copy(shareImportError = null) }
    }

    fun retryShareImport() {
        val id = failedConsumption
        dismissShareError()
        if (id == null) loadShares() else consumeShare(id)
    }

    private suspend fun openMesh(payload: ApproveQrPayload.MeshJoin, now: Long) {
        updateQr { QrApprovalUiState(phase = QrApprovalPhase.LOADING, payload = payload, nowMs = now) }
        val inspection = repository.inspectMeshJoin(payload)
        if (_uiState.value.qr.payload !== payload) return
        inspection.fold(
            onSuccess = { mesh ->
                if (!mesh.matches(payload)) {
                    failQr(QrVerification.userMessage("pubkey_hash_mismatch", null), now, payload)
                    return
                }
                updateQr {
                    copy(
                        phase = QrApprovalPhase.REVIEW,
                        mesh = mesh,
                        web = null,
                        error = null,
                        nowMs = nowMs(),
                        selectedHostId = null,
                    )
                }
                startQrClock(payload)
            },
            onFailure = { error -> failQr(approvalError(error), now, payload) },
        )
    }

    private suspend fun openWeb(payload: ApproveQrPayload.TempWeb, now: Long) {
        updateQr { QrApprovalUiState(phase = QrApprovalPhase.LOADING, payload = payload, nowMs = now) }
        val inspection = repository.inspectTempWeb(payload)
        if (_uiState.value.qr.payload !== payload) return
        inspection.fold(
            onSuccess = { web ->
                if (web.origin != payload.origin) {
                    failQr(QrVerification.userMessage("origin_not_allowed", null), now, payload)
                    return
                }
                if (!web.matches(payload)) {
                    failQr(QrVerification.userMessage("pubkey_hash_mismatch", null), now, payload)
                    return
                }
                updateQr {
                    copy(
                        phase = QrApprovalPhase.REVIEW,
                        web = web,
                        mesh = null,
                        error = null,
                        nowMs = nowMs(),
                        selectedHostId = web.computers.firstOrNull()?.environmentId,
                    )
                }
                startQrClock(payload)
            },
            onFailure = { error -> failQr(approvalError(error), now, payload) },
        )
    }

    private suspend fun approveMesh(qr: QrApprovalUiState, payload: ApproveQrPayload.MeshJoin) {
        if (qr.mesh == null) {
            updateQr { copy(error = "QR details have not loaded yet.") }
            return
        }
        val normalized = QrVerification.normalizeMeshCode(qr.code)
        if (normalized == null) {
            updateQr { copy(error = "Enter all 6 verification digits shown on the new computer.") }
            return
        }
        submit(qr) { signing.approveMesh(qr, payload, normalized) }
    }

    private suspend fun approveWeb(qr: QrApprovalUiState, payload: ApproveQrPayload.TempWeb) {
        if (qr.web == null) {
            updateQr { copy(error = "Web login QR details have not loaded yet.") }
            return
        }
        if (!QrVerification.isValidWebMatch(qr.code)) {
            updateQr { copy(error = "Enter the 2-digit number shown on the browser.") }
            return
        }
        val host = qr.web.computers.firstOrNull { it.environmentId == qr.selectedHostId }
        if (host == null) {
            updateQr { copy(error = "Connect a paired GOAT 2 computer first.") }
            return
        }
        submit(qr) { signing.approveWeb(qr, payload, host) }
    }

    private suspend fun submit(qr: QrApprovalUiState, approve: suspend () -> Unit) {
        updateQr { copy(phase = QrApprovalPhase.SIGNING, error = null) }
        handleSigningErrors(qr) {
            approve()
            if (isCurrent(qr)) {
                qrClock?.cancel()
                updateQr { copy(phase = QrApprovalPhase.SUCCESS, error = null, nowMs = nowMs()) }
            }
        }
    }

    private suspend fun handleSigningErrors(qr: QrApprovalUiState, action: suspend () -> Unit) {
        try {
            action()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            if (!isCurrent(qr)) return
            updateQr {
                copy(
                    phase = QrApprovalPhase.REVIEW,
                    bindingKey = false,
                    error = approvalError(error),
                    nowMs = nowMs(),
                    needsSignKeyBind = needsSignKeyBind || signKeyRequired(error),
                )
            }
        }
    }

    fun requestApprovalKeyBinding() {
        viewModelScope.launch {
            val qr = _uiState.value.qr
            if (qr.phase != QrApprovalPhase.REVIEW || !qr.needsSignKeyBind || qr.bindingKey) return@launch
            val host = qrBindHost(qr)
            if (host == null) {
                updateQr { copy(error = "Connect a paired GOAT 2 computer first.") }
                return@launch
            }
            updateQr { copy(bindingKey = true, error = null) }
            handleSigningErrors(qr) {
                val result = signing.bind(qr, host)
                if (isCurrent(qr)) {
                    updateQr {
                        copy(
                            bindingKey = false,
                            needsSignKeyBind = !result.alreadyBoundSameKey,
                            bindPendingOnDesktop = !result.alreadyBoundSameKey,
                            error = null,
                        )
                    }
                }
            }
        }
    }

    private fun failQr(reason: String, now: Long, payload: ApproveQrPayload?) {
        update {
            copy(
                qr = QrApprovalUiState(
                    phase = QrApprovalPhase.FAILED,
                    payload = payload,
                    error = reason,
                    nowMs = now,
                ),
            )
        }
    }

    private fun signKeyRequired(error: Throwable): Boolean {
        val code = (error as? ApprovalSigningException)?.code
        return code == "approval_sign_key_required" ||
            code == "ERR_BIOMETRIC_INVALIDATED" ||
            error.message == QrVerification.BIND_REQUIRED
    }

    private fun approvalError(error: Throwable): String {
        val code = (error as? ApprovalSigningException)?.code
        return QrVerification.userMessage(code, error.message)
    }

    private fun update(block: CloudProjectsUiState.() -> CloudProjectsUiState) {
        _uiState.update { it.block() }
    }

    private fun updateQr(block: QrApprovalUiState.() -> QrApprovalUiState) {
        update { copy(qr = qr.block()) }
    }
}
