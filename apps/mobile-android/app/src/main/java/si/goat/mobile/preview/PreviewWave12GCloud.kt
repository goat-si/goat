package si.goat.mobile.preview

import si.goat.mobile.features.library.projects.ApprovalKeyBindResult
import si.goat.mobile.features.library.projects.ApproveQrPayload
import si.goat.mobile.features.library.projects.BindApprovalKeyRequest
import si.goat.mobile.features.library.projects.CheckoutKey
import si.goat.mobile.features.library.projects.CloudAccountSnapshot
import si.goat.mobile.features.library.projects.CloudRunCard
import si.goat.mobile.features.library.projects.IncomingShareDraft
import si.goat.mobile.features.library.projects.MeshApprovalRequest
import si.goat.mobile.features.library.projects.MeshInspect
import si.goat.mobile.features.library.projects.PhoneApprovalContext
import si.goat.mobile.features.library.projects.PreviewCloudProjectsRepository
import si.goat.mobile.features.library.projects.ProjectGroup
import si.goat.mobile.features.library.projects.TempWebApprovalRequest
import si.goat.mobile.features.library.projects.WebInspect
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.auth.ProjectThreadsSummary
import si.goat.mobile.core.auth.Wave12GCloudCoreCalls

/**
 * Preview/Demo implementation of [Wave12GCloudCoreCalls] reusing
 * [PreviewCloudProjectsRepository] sample data. Never used in live production builds.
 */
internal class PreviewWave12GCloud(
    private val previewRepository: PreviewCloudProjectsRepository = PreviewCloudProjectsRepository(),
) : Wave12GCloudCoreCalls {

    override suspend fun refreshCloudAccount(): CoreValueResult<CloudAccountSnapshot> =
        previewRepository.refreshAccount().toCoreValue()

    override suspend fun signInCloudAccount(): CoreValueResult<CloudAccountSnapshot> =
        previewRepository.signIn().toCoreValue()

    override suspend fun cancelCloudSignIn(): CoreValueResult<CloudAccountSnapshot> =
        previewRepository.cancelSignIn().toCoreValue()

    override suspend fun continueCloudSignIn(): CoreValueResult<CloudAccountSnapshot> =
        previewRepository.continueSignIn().toCoreValue()

    override suspend fun signOutCloudAccount(): CoreActionResult =
        previewRepository.signOut().toCoreAction()

    override suspend fun requestCloudMachineApproval(nodeId: String): CoreValueResult<CloudAccountSnapshot> =
        previewRepository.requestMachineApproval(nodeId).toCoreValue()

    override suspend fun loadLatestCloudRun(threadId: String): CoreValueResult<CloudRunCard?> =
        previewRepository.latestCloudRun(threadId).toCoreValue()

    override suspend fun retryCloudRun(threadId: String): CoreActionResult =
        previewRepository.retryCloudRun(threadId).toCoreAction()

    override suspend fun loadManagedProjects(): CoreValueResult<List<ProjectGroup>> =
        previewRepository.projects().toCoreValue()

    override suspend fun loadManagedProjectThreads(
        groupId: String,
        members: Set<CheckoutKey>,
    ): CoreValueResult<ProjectThreadsSummary> =
        previewRepository.projectThreads(groupId, members)
            .map { (threads, unloaded) -> ProjectThreadsSummary(threads = threads, unloadedCount = unloaded) }
            .toCoreValue()

    override suspend fun deleteManagedProject(
        environmentId: String,
        projectId: String,
        force: Boolean,
    ): CoreActionResult = previewRepository.deleteProject(environmentId, projectId, force).toCoreAction()

    override suspend fun inspectMeshJoinQr(payload: ApproveQrPayload.MeshJoin): CoreValueResult<MeshInspect> =
        previewRepository.inspectMeshJoin(payload).toCoreValue()

    override suspend fun inspectTempWebQr(payload: ApproveQrPayload.TempWeb): CoreValueResult<WebInspect> =
        previewRepository.inspectTempWeb(payload).toCoreValue()

    override suspend fun resolvePhoneApprovalContext(nodeId: String): CoreValueResult<PhoneApprovalContext> =
        previewRepository.resolvePhoneApprovalContext(nodeId).toCoreValue()

    override suspend fun approveMeshJoinQr(nodeId: String, body: MeshApprovalRequest): CoreActionResult =
        previewRepository.approveMeshJoin(nodeId, body).toCoreAction()

    override suspend fun approveTempWebQr(body: TempWebApprovalRequest): CoreActionResult =
        previewRepository.approveTempWeb(body).toCoreAction()

    override suspend fun requestApprovalKeyBinding(
        nodeId: String,
        body: BindApprovalKeyRequest,
    ): CoreValueResult<ApprovalKeyBindResult> =
        previewRepository.requestApprovalKeyBinding(nodeId, body).toCoreValue()

    override suspend fun loadPendingIncomingShares(ingestNative: Boolean): CoreValueResult<List<IncomingShareDraft>> =
        previewRepository.pendingShares(ingestNative).toCoreValue()

    override suspend fun consumeIncomingShare(id: String): CoreActionResult =
        previewRepository.consumeShare(id).toCoreAction()
}

private fun <T> Result<T>.toCoreValue(): CoreValueResult<T> = fold(
    onSuccess = { CoreValueResult.Success(it) },
    onFailure = { CoreValueResult.Failure(it.message ?: "An error occurred.") },
)

private fun Result<Unit>.toCoreAction(): CoreActionResult = fold(
    onSuccess = { CoreActionResult.Accepted },
    onFailure = { CoreActionResult.Rejected(it.message ?: "An error occurred.") },
)
