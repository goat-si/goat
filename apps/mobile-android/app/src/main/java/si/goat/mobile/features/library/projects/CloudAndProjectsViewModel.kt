package si.goat.mobile.features.library.projects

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

data class ProjectAlert(
    val title: String,
    val message: String,
)

data class CloudProjectsUiState(
    val account: CloudAccountSnapshot = CloudAccountSnapshot(),
    val cloudRun: CloudRunCard? = null,
    val cloudThreadId: String? = null,
    val retryingCloudRun: Boolean = false,
    val cloudRetryError: String? = null,
    val projects: List<ProjectGroup> = emptyList(),
    val pendingRemoval: ProjectRemovalPlan? = null,
    val removing: Boolean = false,
    val alert: ProjectAlert? = null,
    val qr: QrApprovalUiState = QrApprovalUiState(),
    val shares: List<IncomingShareDraft> = emptyList(),
    val shareImportError: String? = null,
) {
    /** apps/mobile/src/features/sharing/incoming-share-inbox.ts:32-45 and IncomingShareProvider.tsx:155. */
    val pendingShare: IncomingShareDraft? get() = shares.firstOrNull()
    fun canRetryCloudRun(threadId: String): Boolean =
        threadId.isNotBlank() && threadId == cloudThreadId && !retryingCloudRun && cloudRun?.canRetry == true
}

/**
 * Account, cloud-run status, project removal, QR approval and the incoming share inbox.
 * Removal stops at the first failure and always passes force = true
 * (SettingsProjectOverviewRouteScreen.tsx:259-284).
 * QR approval re-checks expiry immediately before signing and refuses any signer that is not
 * Android Keystore biometric AES (QrApprovalSheet.tsx:411-490, approvalSigning.ts:65-97).
 */
class CloudAndProjectsViewModel(
    private val repository: CloudProjectsRepository,
    private val signer: ApprovalSigner = UnavailableApprovalSigner,
    nowSec: (() -> Long)? = null,
    private val nowMs: () -> Long = { nowSec?.invoke()?.times(1000L) ?: System.currentTimeMillis() },
    generateGrantId: () -> String = ::generateWebGrantId,
) : ViewModel() {
    private val _uiState = MutableStateFlow(CloudProjectsUiState())
    val uiState: StateFlow<CloudProjectsUiState> = _uiState.asStateFlow()
    private var qrClock: Job? = null
    private fun isCurrent(qr: QrApprovalUiState) = _uiState.value.qr.payload === qr.payload
    private val signing = QrApprovalSigning(repository, signer, nowMs, generateGrantId, ::isCurrent)
    private var signInGeneration = 0L

    /** apps/mobile/src/features/connection/MobileAccountSignInCard.tsx:388-411,498-506.
     * A read may publish only while the same account flow is current.
     */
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

    fun signOut() = mutateAccount {
        repository.signOut().map { CloudAccountSnapshot() }
    }

    fun requestMachineApproval(nodeId: String) = mutateAccount(
        start = { copy(busyMachineId = nodeId, error = null) },
    ) {
        repository.requestMachineApproval(nodeId).map { it.copy(busyMachineId = null) }
    }

    /** apps/mobile/src/features/connection/MobileAccountSignInCard.tsx:298-303,498-506,539-573.
     * Sign-out and machine approval supersede the browser flow, including late failures.
     */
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

    /**
     * apps/mobile/src/features/threads/ThreadRouteScreen.tsx:1066-1095, state/threads.ts:275-285.
     * Preserve the command error, using apps/mobile/src/state/redirectSettings.ts:60-61 for a missing message.
     */
    fun retryCloudRun(threadId: String) {
        viewModelScope.launch {
            if (!uiState.value.canRetryCloudRun(threadId)) return@launch
            val generation = ++cloudGeneration
            update { copy(retryingCloudRun = true, cloudRetryError = null) }
            try {
                repository.retryCloudRun(threadId).getOrThrow()
                if (generation != cloudGeneration) return@launch
                // A successful send consumes this retry even if the subsequent status refresh fails.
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

    fun loadProjects() {
        viewModelScope.launch {
            repository.projects().onSuccess { groups -> update { copy(projects = groups) } }
        }
    }

    private var removalGeneration = 0L

    /** apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:242-284.
     * Android also suspends to look up threads before presenting the confirmation.
     */
    fun requestRemoval(groupId: String, checkout: CheckoutKey? = null) {
        if (_uiState.value.removing) return
        val generation = ++removalGeneration
        viewModelScope.launch {
            if (generation != removalGeneration || _uiState.value.removing) return@launch
            val group = _uiState.value.projects.firstOrNull { it.id == groupId } ?: return@launch
            val members = if (checkout == null) {
                group.members
            } else {
                group.members.filter { it.key == checkout }
            }
            if (members.isEmpty()) return@launch
            if (refuseOperate(members)) return@launch
            update { copy(pendingRemoval = null) }
            val threads = repository.projectThreads(group.id, members.map { it.key }.toSet())
            if (generation != removalGeneration || _uiState.value.removing) return@launch
            val loaded = threads.getOrElse { error ->
                update {
                    copy(
                        pendingRemoval = null,
                        alert = ProjectAlert("Failed to remove project", messageOf(error)),
                    )
                }
                return@launch
            }
            val plan = ProjectRemovalPlanner.plan(group, members, loaded.first, loaded.second)
            update { copy(pendingRemoval = plan, alert = null) }
        }
    }

    fun confirmRemoval() {
        viewModelScope.launch {
            val plan = _uiState.value.pendingRemoval ?: return@launch
            if (_uiState.value.removing) return@launch
            update { copy(removing = true) }
            if (refuseOperate(plan.members)) return@launch
            for (member in plan.members) {
                if (refuseOperate(listOf(member))) return@launch
                val deleted = repository.deleteProject(member.environmentId, member.projectId, force = true)
                if (deleted.isFailure) {
                    update {
                        copy(
                            removing = false,
                            pendingRemoval = null,
                            alert = ProjectAlert(
                                "Failed to remove " + '"' + member.title + '"',
                                messageOf(deleted.exceptionOrNull() ?: IllegalStateException()),
                            ),
                        )
                    }
                    return@launch
                }
            }
            update { copy(removing = false, pendingRemoval = null) }
            repository.projects().onSuccess { groups -> update { copy(projects = groups) } }
        }
    }

    fun cancelRemoval() {
        if (_uiState.value.removing) return
        removalGeneration++
        update { copy(pendingRemoval = null) }
    }

    fun dismissAlert() {
        viewModelScope.launch { update { copy(alert = null) } }
    }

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
        viewModelScope.launch { updateQr { copy(code = code, error = null) } }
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

    /** apps/mobile/src/Stack.tsx:548-562 and features/sharing/incoming-share-presentation.ts:16-60.
     * The draft acknowledges with consumeShare only after saving, never on navigation.
     */
    fun handOffShare(draftOpen: Boolean, onNewTaskDraft: (IncomingShareDraft) -> Unit) {
        val pending = uiState.value.pendingShare ?: return
        if (draftOpen || presentedShareId == pending.id) return
        presentedShareId = pending.id
        onNewTaskDraft(pending)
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
        updateQr {
            QrApprovalUiState(phase = QrApprovalPhase.LOADING, payload = payload, nowMs = now)
        }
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
        updateQr {
            QrApprovalUiState(phase = QrApprovalPhase.LOADING, payload = payload, nowMs = now)
        }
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

    private fun refuseOperate(members: List<ProjectCheckout>): Boolean {
        val denied = members.firstOrNull { !it.canOperate } ?: return false
        val environment = denied.environmentLabel?.takeIf { it.isNotBlank() } ?: "this environment"
        update {
            copy(
                pendingRemoval = null,
                removing = false,
                alert = ProjectAlert(
                    "Failed to remove project",
                    "This connection cannot change projects in " + environment + ".",
                ),
            )
        }
        return true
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

    private fun signKeyRequired(error: Throwable): Boolean =
        (error as? ApprovalSigningException)?.code == "approval_sign_key_required" ||
            error.message == QrVerification.BIND_REQUIRED

    private fun approvalError(error: Throwable): String {
        val code = (error as? ApprovalSigningException)?.code
        return QrVerification.userMessage(code, error.message)
    }

    private fun messageOf(error: Throwable): String =
        error.message?.takeIf { it.isNotBlank() } ?: "An error occurred."

    private fun update(block: CloudProjectsUiState.() -> CloudProjectsUiState) {
        _uiState.update { it.block() }
    }

    private fun updateQr(block: QrApprovalUiState.() -> QrApprovalUiState) {
        update { copy(qr = qr.block()) }
    }
}
