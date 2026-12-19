package si.goat.mobile.core

import si.goat.mobile.features.cloudprojects.ApprovalKeyBindResult
import si.goat.mobile.features.cloudprojects.ApproveQrPayload
import si.goat.mobile.features.cloudprojects.BindApprovalKeyRequest
import si.goat.mobile.features.cloudprojects.CheckoutKey
import si.goat.mobile.features.cloudprojects.CloudAccountSnapshot
import si.goat.mobile.features.cloudprojects.CloudRunCard
import si.goat.mobile.features.cloudprojects.IncomingShareDestination
import si.goat.mobile.features.cloudprojects.IncomingShareDraft
import si.goat.mobile.features.cloudprojects.MeshApprovalRequest
import si.goat.mobile.features.cloudprojects.MeshInspect
import si.goat.mobile.features.cloudprojects.PhoneApprovalContext
import si.goat.mobile.features.cloudprojects.ProjectGroup
import si.goat.mobile.features.cloudprojects.ProjectThreadRef
import si.goat.mobile.features.cloudprojects.TempWebApprovalRequest
import si.goat.mobile.features.cloudprojects.WebInspect

/**
 * Loaded threads and optional unloaded thread count for a set of project checkouts.
 * RN truth: apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:254-256.
 */
data class ProjectThreadsSummary(
    val threads: List<ProjectThreadRef>,
    val unloadedCount: Int?,
)

/**
 * Partial metadata update for `projectEnvironment.update` (rename, pin, archive).
 * RN truth: apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:169-220,307-322.
 */
data class ProjectMetadataUpdate(
    val title: String? = null,
    val pinned: Boolean? = null,
    val archived: Boolean? = null,
)

/**
 * Wave 12G cloud account, cloud-run status, project management, QR approval, and incoming share
 * host calls. Defaults fail closed as not attached until the live client (`M3-INT`) overrides them.
 */
interface Wave12GCloudCoreCalls {
    // Cloud account session (apps/mobile/src/features/connection/MobileAccountSignInCard.tsx)

    suspend fun refreshCloudAccount(): CoreValueResult<CloudAccountSnapshot> = cloudNotAttached()

    suspend fun signInCloudAccount(): CoreValueResult<CloudAccountSnapshot> = cloudNotAttached()

    suspend fun cancelCloudSignIn(): CoreValueResult<CloudAccountSnapshot> = cloudNotAttached()

    suspend fun continueCloudSignIn(): CoreValueResult<CloudAccountSnapshot> = cloudNotAttached()

    suspend fun signOutCloudAccount(): CoreActionResult = cloudActionNotAttached()

    suspend fun requestCloudMachineApproval(nodeId: String): CoreValueResult<CloudAccountSnapshot> =
        cloudNotAttached()

    // Cloud run status & retry (apps/mobile/src/features/threads/CloudTaskStatus.tsx, ThreadRouteScreen.tsx:1066-1095)

    suspend fun loadLatestCloudRun(threadId: String): CoreValueResult<CloudRunCard?> = cloudNotAttached()

    suspend fun retryCloudRun(threadId: String): CoreActionResult = cloudActionNotAttached()

    // Project overview & management (apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx)

    suspend fun loadManagedProjects(): CoreValueResult<List<ProjectGroup>> = cloudNotAttached()

    suspend fun loadManagedProjectThreads(
        groupId: String,
        members: Set<CheckoutKey>,
    ): CoreValueResult<ProjectThreadsSummary> = cloudNotAttached()

    suspend fun deleteManagedProject(
        environmentId: String,
        projectId: String,
        force: Boolean,
    ): CoreActionResult = cloudActionNotAttached()

    suspend fun updateManagedProject(
        environmentId: String,
        projectId: String,
        update: ProjectMetadataUpdate,
    ): CoreActionResult = cloudActionNotAttached()

    /** Turn off or restore inherited setup actions for a project checkout (ProjectActionsSettings.tsx:166-185). */
    suspend fun setManagedProjectActionsEnabled(
        environmentId: String,
        projectId: String,
        enabled: Boolean,
    ): CoreActionResult = cloudActionNotAttached()

    // QR approval & key binding (apps/mobile/src/features/qr-approval/qrApprovalClient.ts)

    suspend fun inspectMeshJoinQr(payload: ApproveQrPayload.MeshJoin): CoreValueResult<MeshInspect> =
        cloudNotAttached()

    suspend fun inspectTempWebQr(payload: ApproveQrPayload.TempWeb): CoreValueResult<WebInspect> =
        cloudNotAttached()

    suspend fun resolvePhoneApprovalContext(nodeId: String): CoreValueResult<PhoneApprovalContext> =
        cloudNotAttached()

    suspend fun approveMeshJoinQr(nodeId: String, body: MeshApprovalRequest): CoreActionResult =
        cloudActionNotAttached()

    suspend fun approveTempWebQr(body: TempWebApprovalRequest): CoreActionResult =
        cloudActionNotAttached()

    suspend fun requestApprovalKeyBinding(
        nodeId: String,
        body: BindApprovalKeyRequest,
    ): CoreValueResult<ApprovalKeyBindResult> = cloudNotAttached()

    // Incoming share inbox (apps/mobile/src/features/sharing/IncomingShareProvider.tsx:57-73)

    suspend fun loadPendingIncomingShares(ingestNative: Boolean): CoreValueResult<List<IncomingShareDraft>> =
        cloudNotAttached()

    suspend fun consumeIncomingShare(id: String): CoreActionResult = cloudActionNotAttached()

    /** IncomingShareProvider.tsx:127-147, incoming-share-inbox.ts:133-187. */
    suspend fun reserveIncomingShare(
        id: String,
        destination: IncomingShareDestination,
    ): CoreValueResult<List<IncomingShareDraft>> = cloudNotAttached()

    suspend fun releaseIncomingShareReservation(
        id: String,
        expectedDestination: IncomingShareDestination,
    ): CoreValueResult<List<IncomingShareDraft>> = cloudNotAttached()
}

private fun cloudNotAttached(): CoreValueResult<Nothing> =
    CoreValueResult.Failure(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON, isUnavailable = true)

private fun cloudActionNotAttached(): CoreActionResult =
    CoreActionResult.Unavailable(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON)
