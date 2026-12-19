package si.goat.mobile.features.cloudprojects

import si.goat.mobile.core.ProjectMetadataUpdate

/**
 * Cloud account, cloud-run status, project removal, QR approval and the incoming share inbox.
 *
 * React Native is the source of truth. Apple sign-in is omitted because the Android card returns null
 * for it (apps/mobile/src/features/connection/MobileAccountSignInCard.tsx).
 * The pure rules live in the sibling files in this package. This file is the repository seam.
 */

data class ApprovalKeyBindResult(
    val alreadyBoundSameKey: Boolean,
)

interface CloudProjectsRepository {
    suspend fun refreshAccount(): Result<CloudAccountSnapshot>
    suspend fun signIn(): Result<CloudAccountSnapshot>

    /**
     * Ends the browser sign-in and returns the session to signed out.
     * MobileAccountSignInCard.tsx:298-303. handleCancelSignIn bumps the flow generation,
     * ends the browser flow, stops polling, and clears the error.
     * There is no live browser session in this default, so the result is signed out with no error.
     */
    suspend fun cancelSignIn(): Result<CloudAccountSnapshot> = Result.success(
        CloudAccountSnapshot(
            status = CloudAccountStatus.SIGNED_OUT,
            account = null,
            roomState = CloudRoomState.IDLE,
            pendingApproval = null,
            error = null,
            browserFlow = null,
            busyMachineId = null,
        ),
    )

    /**
     * Reopens the browser for the attempt the person left unfinished.
     * MobileAccountSignInCard.tsx handleContinueSignIn. This does not claim the account signed in.
     */
    suspend fun continueSignIn(): Result<CloudAccountSnapshot> = Result.success(
        CloudAccountSnapshot(
            status = CloudAccountStatus.SIGNING_IN,
            browserFlow = BrowserFlowState.WAITING,
            error = null,
        ),
    )

    suspend fun signOut(): Result<Unit>
    suspend fun requestMachineApproval(nodeId: String): Result<CloudAccountSnapshot>
    suspend fun latestCloudRun(threadId: String): Result<CloudRunCard?>
    /** Resend the original run's message, attachments and model. ThreadRouteScreen.tsx:1076-1093. */
    suspend fun retryCloudRun(threadId: String): Result<Unit>
    suspend fun projects(): Result<List<ProjectGroup>>
    /** Selected members scope the unloaded count too. SettingsProjectOverviewRouteScreen.tsx:254-256. */
    suspend fun projectThreads(groupId: String, members: Set<CheckoutKey>): Result<Pair<List<ProjectThreadRef>, Int?>>
    suspend fun deleteProject(environmentId: String, projectId: String, force: Boolean): Result<Unit>
    /** Rename, pin, or archive a project checkout. SettingsProjectOverviewRouteScreen.tsx:169-220,307-322. */
    suspend fun updateProject(
        environmentId: String,
        projectId: String,
        update: ProjectMetadataUpdate,
    ): Result<Unit> = Result.failure(IllegalStateException("Project updates are not available."))
    /** Toggle repository/inherited setup actions for a checkout. ProjectActionsSettings.tsx:166-185. */
    suspend fun setProjectActionsEnabled(
        environmentId: String,
        projectId: String,
        enabled: Boolean,
    ): Result<Unit> = Result.failure(IllegalStateException("Project action overrides are not available."))
    suspend fun inspectMeshJoin(payload: ApproveQrPayload.MeshJoin): Result<MeshInspect>
    suspend fun inspectTempWeb(payload: ApproveQrPayload.TempWeb): Result<WebInspect>
    suspend fun resolvePhoneApprovalContext(nodeId: String): Result<PhoneApprovalContext>
    suspend fun approveMeshJoin(nodeId: String, body: MeshApprovalRequest): Result<Unit>
    suspend fun approveTempWeb(body: TempWebApprovalRequest): Result<Unit>
    suspend fun requestApprovalKeyBinding(nodeId: String, body: BindApprovalKeyRequest): Result<ApprovalKeyBindResult>

    /** apps/mobile/src/features/sharing/IncomingShareProvider.tsx:57-73. False reads persisted drafts only. */
    suspend fun pendingShares(ingestNative: Boolean): Result<List<IncomingShareDraft>>
    suspend fun consumeShare(id: String): Result<Unit>
    /** apps/mobile/src/features/sharing/IncomingShareProvider.tsx:127-147. */
    suspend fun reserveShare(
        id: String,
        destination: IncomingShareDestination,
    ): Result<List<IncomingShareDraft>> = Result.failure(IllegalStateException("Share reservations are not available."))
    suspend fun releaseShareReservation(
        id: String,
        expectedDestination: IncomingShareDestination,
    ): Result<List<IncomingShareDraft>> = Result.failure(IllegalStateException("Share reservations are not available."))
}

/** In-memory sample used by previews. It does not talk to a live host. */
class PreviewCloudProjectsRepository(
    initialGroups: List<ProjectGroup> = listOf(
        ProjectGroup(
            id = "group-goat",
            name = "goat",
            members = listOf(
                ProjectCheckout(
                    projectId = "proj-mbp",
                    title = "goat",
                    environmentId = "env-mbp",
                    environmentLabel = "MacBook Pro",
                    workspaceRoot = "/src/goat",
                    displayUrl = "macbook-pro.local",
                    actions = ProjectCheckoutActions(
                        scripts = listOf(
                            ProjectActionScript("setup", "Setup worktree", "pnpm install"),
                        ),
                        source = ProjectActionSource.PROJECT_FILE,
                    ),
                ),
                ProjectCheckout(
                    projectId = "proj-mini",
                    title = "goat",
                    environmentId = "env-mini",
                    environmentLabel = "Mac mini",
                    workspaceRoot = "/src/goat-mini",
                    displayUrl = "mac-mini.local",
                    actions = ProjectCheckoutActions(noticeKind = ProjectActionNoticeKind.MISSING),
                ),
            ),
        ),
    ),
    private val threads: List<ProjectThreadRef> = listOf(
        ProjectThreadRef("thread-1", "proj-mbp", "env-mbp"),
        ProjectThreadRef("thread-2", "proj-mini", "env-mini"),
    ),
) : CloudProjectsRepository {
    private var account = CloudAccountSnapshot(
        status = CloudAccountStatus.SIGNED_IN,
        account = CloudAccount(
            accountId = "acct-preview",
            email = "jun@trygoat.ai",
            machines = listOf(
                CloudMachine(nodeId = "node-mbp", name = "MacBook Pro", online = true),
                CloudMachine(nodeId = "node-mini", name = "Mac mini", online = false),
            ),
        ),
        roomState = CloudRoomState.CONNECTED,
    )
    private var cloudRun: CloudRunCard? = CloudRunCard(
        provider = "Codex",
        phase = CloudRunPhase.RUNNING,
        title = CloudRunPresenter.headline("Codex", CloudRunPhase.RUNNING),
        message = null,
        stages = listOf(
            CloudRunStage("prepare", "Prepare launch", CloudRunStageStatus.DONE),
            CloudRunStage("run", "Run in the cloud", CloudRunStageStatus.RUNNING, detail = "Running tests"),
        ),
        startedAtMs = null,
        endedAtMs = null,
        taskUrl = "https://cloud.example/t/1",
        prUrl = null,
    )
    private val groups = initialGroups.toMutableList()
    private val shares = mutableListOf(
        IncomingShareDraft(
            id = "share-1",
            createdAtMs = 1_700_000_000_000L,
            text = "Notes from the desktop",
            attachments = listOf(
                IncomingShareAttachment(
                    uri = "file:///data/user/0/si.goat.mobile/cache/shared-0f8fad5b-d9cb-469f-a165-70867728950e/notes.txt",
                    name = "notes.txt",
                    mimeType = "text/plain",
                    sizeBytes = 128L,
                ),
            ),
            warnings = listOf("One shared file could not be read."),
        ),
    )
    private val hosts = listOf(QrHostOption("env-mbp", "MacBook Pro", "node-mbp"))

    override suspend fun refreshAccount(): Result<CloudAccountSnapshot> = Result.success(account)

    override suspend fun signIn(): Result<CloudAccountSnapshot> {
        val existing = account.account ?: CloudAccount("acct-preview", "jun@trygoat.ai", emptyList())
        account = account.copy(
            status = CloudAccountStatus.SIGNED_IN,
            account = existing,
            browserFlow = null,
            error = null,
        )
        return Result.success(account)
    }

    override suspend fun signOut(): Result<Unit> {
        account = CloudAccountSnapshot()
        return Result.success(Unit)
    }

    override suspend fun requestMachineApproval(nodeId: String): Result<CloudAccountSnapshot> {
        val machine = account.account?.machines?.firstOrNull { it.nodeId == nodeId }
            ?: return Result.failure(IllegalStateException())
        account = account.copy(
            status = CloudAccountStatus.AWAITING_APPROVAL,
            pendingApproval = PendingMachineApproval(machine.nodeId, machine.name, "123456"),
            busyMachineId = null,
            error = null,
        )
        return Result.success(account)
    }

    override suspend fun latestCloudRun(threadId: String): Result<CloudRunCard?> = Result.success(cloudRun)

    override suspend fun retryCloudRun(threadId: String): Result<Unit> {
        val current = cloudRun ?: return Result.success(Unit)
        cloudRun = current.copy(
            phase = CloudRunPhase.RUNNING,
            title = CloudRunPresenter.headline(current.provider, CloudRunPhase.RUNNING),
            message = null,
        )
        return Result.success(Unit)
    }

    override suspend fun projects(): Result<List<ProjectGroup>> = Result.success(groups.toList())

    override suspend fun projectThreads(groupId: String, members: Set<CheckoutKey>): Result<Pair<List<ProjectThreadRef>, Int?>> {
        val group = groups.firstOrNull { it.id == groupId }
            ?: return Result.success(emptyList<ProjectThreadRef>() to 0)
        val ids = group.members.map { it.key }.intersect(members)
        return Result.success(threads.filter { it.key in ids } to 0)
    }

    override suspend fun deleteProject(environmentId: String, projectId: String, force: Boolean): Result<Unit> {
        // RN shows the server error, or "An error occurred." (SettingsProjectOverviewRouteScreen.tsx:278).
        if (!force) return Result.failure(IllegalStateException())
        var removed = false
        val next = mutableListOf<ProjectGroup>()
        for (group in groups) {
            val members = group.members.filterNot { it.environmentId == environmentId && it.projectId == projectId }
            if (members.size != group.members.size) removed = true
            if (members.isNotEmpty()) next += group.copy(members = members)
        }
        if (!removed) return Result.failure(IllegalStateException())
        groups.clear()
        groups += next
        return Result.success(Unit)
    }

    override suspend fun updateProject(
        environmentId: String,
        projectId: String,
        update: ProjectMetadataUpdate,
    ): Result<Unit> {
        val key = CheckoutKey(environmentId, projectId)
        var matched = false
        val next = groups.map { group ->
            if (group.members.none { it.key == key }) {
                group
            } else {
                matched = true
                val trimmed = update.title?.trim()?.takeIf { it.isNotEmpty() }
                val updatedMembers = group.members.map { member ->
                    if (member.key == key && trimmed != null) member.copy(title = trimmed) else member
                }
                group.copy(
                    name = trimmed ?: group.name,
                    pinned = update.pinned ?: group.pinned,
                    archived = update.archived ?: group.archived,
                    members = updatedMembers,
                )
            }
        }
        if (!matched) return Result.failure(IllegalStateException("Project not found."))
        groups.clear()
        groups += next
        return Result.success(Unit)
    }

    override suspend fun setProjectActionsEnabled(
        environmentId: String,
        projectId: String,
        enabled: Boolean,
    ): Result<Unit> {
        val key = CheckoutKey(environmentId, projectId)
        var matched = false
        val next = groups.map { group ->
            val updatedMembers = group.members.map { member ->
                if (member.key == key) {
                    matched = true
                    val current = member.actions ?: ProjectCheckoutActions()
                    member.copy(actions = current.copy(optedOut = !enabled))
                } else {
                    member
                }
            }
            group.copy(members = updatedMembers)
        }
        if (!matched) return Result.failure(IllegalStateException("Project not found."))
        groups.clear()
        groups += next
        return Result.success(Unit)
    }

    // Public test vectors from biometricGate.test.ts. The preview never supplies a signing key.
    private val deviceSignPub = ApprovalCodec.encode(ByteArray(32) { 0x55 })
    private val deviceNoisePub = ApprovalCodec.encode(ByteArray(32) { 0x66 })
    private val deviceHash = "10EoZztkvF3xo8nKwSIaTXZ9Uqhkf8_olLh7-Q7SA6c"

    override suspend fun inspectMeshJoin(payload: ApproveQrPayload.MeshJoin): Result<MeshInspect> =
        Result.success(
            MeshInspect(
                deviceName = "Mac Studio",
                os = "macOS",
                observedIp = null,
                region = null,
                email = account.account?.email,
                hostFingerprint = "SHA256:ab",
                qrExpiresAtMs = payload.expSec * 1000L,
                requestId = payload.requestId,
                meshId = payload.meshId,
                accountId = "acct-preview",
                approverNodeId = payload.approverNodeId,
                devicePubKeyHash = deviceHash,
                newDeviceSignPub = deviceSignPub,
                newDeviceNoisePub = deviceNoisePub,
            ),
        )

    override suspend fun inspectTempWeb(payload: ApproveQrPayload.TempWeb): Result<WebInspect> =
        Result.success(
            WebInspect(
                origin = payload.origin,
                browserLabel = "Chrome",
                ipRegion = null,
                qrSessionId = payload.session,
                webSignPub = deviceSignPub,
                webNoisePub = deviceNoisePub,
                webPubKeyHash = deviceHash,
                computers = hosts,
                expiresAtMs = payload.expSec * 1000L,
            ),
        )

    override suspend fun resolvePhoneApprovalContext(nodeId: String): Result<PhoneApprovalContext> =
        Result.success(PhoneApprovalContext("acct-preview", "mesh-1", "phone-preview", ApprovalCodec.encode(ByteArray(32) { 0x44 })))

    override suspend fun approveMeshJoin(nodeId: String, body: MeshApprovalRequest) = Result.success(Unit)

    override suspend fun approveTempWeb(body: TempWebApprovalRequest) = Result.success(Unit)

    override suspend fun pendingShares(ingestNative: Boolean): Result<List<IncomingShareDraft>> =
        Result.success(IncomingShareModel.sortAndDedupe(shares.toList()))

    override suspend fun consumeShare(id: String): Result<Unit> {
        val before = shares.size
        shares.removeAll { it.id == id }
        return if (shares.size == before) {
            Result.failure(IllegalStateException("The shared content is no longer in the inbox."))
        } else {
            Result.success(Unit)
        }
    }

    override suspend fun reserveShare(
        id: String,
        destination: IncomingShareDestination,
    ): Result<List<IncomingShareDraft>> = IncomingShareModel.applyReserve(shares, id, destination).onSuccess { next ->
        shares.clear()
        shares += next
    }

    override suspend fun releaseShareReservation(
        id: String,
        expectedDestination: IncomingShareDestination,
    ): Result<List<IncomingShareDraft>> =
        IncomingShareModel.applyReleaseReservation(shares, id, expectedDestination).onSuccess { next ->
            shares.clear()
            shares += next
        }

    override suspend fun cancelSignIn(): Result<CloudAccountSnapshot> {
        account = CloudAccountSnapshot()
        return Result.success(account)
    }

    override suspend fun continueSignIn(): Result<CloudAccountSnapshot> {
        account = account.copy(
            status = CloudAccountStatus.SIGNING_IN,
            browserFlow = BrowserFlowState.WAITING,
            error = null,
            pendingApproval = null,
            busyMachineId = null,
        )
        return Result.success(account)
    }

    override suspend fun requestApprovalKeyBinding(
        nodeId: String,
        body: BindApprovalKeyRequest,
    ): Result<ApprovalKeyBindResult> {
        if (nodeId.isBlank() || body.proof.isBlank()) {
            return Result.failure(
                ApprovalSigningException(
                    code = "ERR_APPROVAL_SIGNING_UNAVAILABLE",
                    message = "Could not complete approval.",
                ),
            )
        }
        return Result.success(ApprovalKeyBindResult(alreadyBoundSameKey = false))
    }
}
