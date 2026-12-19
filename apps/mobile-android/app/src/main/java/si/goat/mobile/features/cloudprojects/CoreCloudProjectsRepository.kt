package si.goat.mobile.features.cloudprojects

import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.ProjectMetadataUpdate
import si.goat.mobile.core.Wave12GCloudCoreCalls

/**
 * Adapter implementing [CloudProjectsRepository] over [Wave12GCloudCoreCalls].
 * Fails closed when the underlying core client is not attached.
 */
class CoreCloudProjectsRepository(
    private val coreClient: Wave12GCloudCoreCalls,
) : CloudProjectsRepository {
    override suspend fun refreshAccount(): Result<CloudAccountSnapshot> =
        coreClient.refreshCloudAccount().toResult()

    override suspend fun signIn(): Result<CloudAccountSnapshot> =
        coreClient.signInCloudAccount().toResult()

    override suspend fun cancelSignIn(): Result<CloudAccountSnapshot> =
        coreClient.cancelCloudSignIn().toResult()

    override suspend fun continueSignIn(): Result<CloudAccountSnapshot> =
        coreClient.continueCloudSignIn().toResult()

    override suspend fun signOut(): Result<Unit> =
        coreClient.signOutCloudAccount().toResult()

    override suspend fun requestMachineApproval(nodeId: String): Result<CloudAccountSnapshot> =
        coreClient.requestCloudMachineApproval(nodeId).toResult()

    override suspend fun latestCloudRun(threadId: String): Result<CloudRunCard?> =
        coreClient.loadLatestCloudRun(threadId).toResult()

    override suspend fun retryCloudRun(threadId: String): Result<Unit> =
        coreClient.retryCloudRun(threadId).toResult()

    override suspend fun projects(): Result<List<ProjectGroup>> =
        coreClient.loadManagedProjects().toResult()

    override suspend fun projectThreads(
        groupId: String,
        members: Set<CheckoutKey>,
    ): Result<Pair<List<ProjectThreadRef>, Int?>> =
        coreClient.loadManagedProjectThreads(groupId, members).toResult().map { it.threads to it.unloadedCount }

    override suspend fun deleteProject(
        environmentId: String,
        projectId: String,
        force: Boolean,
    ): Result<Unit> = coreClient.deleteManagedProject(environmentId, projectId, force).toResult()

    /** Rename, pin, or archive a project checkout. SettingsProjectOverviewRouteScreen.tsx:169-220,307-322. */
    override suspend fun updateProject(
        environmentId: String,
        projectId: String,
        update: ProjectMetadataUpdate,
    ): Result<Unit> = coreClient.updateManagedProject(environmentId, projectId, update).toResult()

    override suspend fun setProjectActionsEnabled(
        environmentId: String,
        projectId: String,
        enabled: Boolean,
    ): Result<Unit> = coreClient.setManagedProjectActionsEnabled(environmentId, projectId, enabled).toResult()

    override suspend fun inspectMeshJoin(payload: ApproveQrPayload.MeshJoin): Result<MeshInspect> =
        coreClient.inspectMeshJoinQr(payload).toResult()

    override suspend fun inspectTempWeb(payload: ApproveQrPayload.TempWeb): Result<WebInspect> =
        coreClient.inspectTempWebQr(payload).toResult()

    override suspend fun resolvePhoneApprovalContext(nodeId: String): Result<PhoneApprovalContext> =
        coreClient.resolvePhoneApprovalContext(nodeId).toResult()

    override suspend fun approveMeshJoin(nodeId: String, body: MeshApprovalRequest): Result<Unit> =
        coreClient.approveMeshJoinQr(nodeId, body).toResult()

    override suspend fun approveTempWeb(body: TempWebApprovalRequest): Result<Unit> =
        coreClient.approveTempWebQr(body).toResult()

    override suspend fun requestApprovalKeyBinding(
        nodeId: String,
        body: BindApprovalKeyRequest,
    ): Result<ApprovalKeyBindResult> = coreClient.requestApprovalKeyBinding(nodeId, body).toResult()

    override suspend fun pendingShares(ingestNative: Boolean): Result<List<IncomingShareDraft>> =
        coreClient.loadPendingIncomingShares(ingestNative).toResult()

    override suspend fun consumeShare(id: String): Result<Unit> =
        coreClient.consumeIncomingShare(id).toResult()

    override suspend fun reserveShare(
        id: String,
        destination: IncomingShareDestination,
    ): Result<List<IncomingShareDraft>> = coreClient.reserveIncomingShare(id, destination).toResult()

    override suspend fun releaseShareReservation(
        id: String,
        expectedDestination: IncomingShareDestination,
    ): Result<List<IncomingShareDraft>> =
        coreClient.releaseIncomingShareReservation(id, expectedDestination).toResult()
}

private fun <T> CoreValueResult<T>.toResult(): Result<T> = when (this) {
    is CoreValueResult.Success -> Result.success(value)
    is CoreValueResult.Failure -> Result.failure(IllegalStateException(message))
}

private fun CoreActionResult.toResult(): Result<Unit> = when (this) {
    CoreActionResult.Accepted -> Result.success(Unit)
    is CoreActionResult.QueuedOffline -> Result.success(Unit)
    is CoreActionResult.Unavailable -> Result.failure(IllegalStateException(reason))
    is CoreActionResult.Rejected -> Result.failure(IllegalStateException(message))
}
