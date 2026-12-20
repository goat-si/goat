package si.goat.mobile

import java.security.MessageDigest
import java.util.Base64
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.library.projects.ApprovalKeyBindResult
import si.goat.mobile.features.library.projects.ApprovalSigner
import si.goat.mobile.features.library.projects.ApprovalSignerStatus
import si.goat.mobile.features.library.projects.ApprovalSigningException
import si.goat.mobile.features.library.projects.ApproveQrClassification
import si.goat.mobile.features.library.projects.ApproveQrParser
import si.goat.mobile.features.library.projects.ApproveQrPayload
import si.goat.mobile.features.library.projects.BindApprovalKeyRequest
import si.goat.mobile.features.library.projects.BrowserFlowState
import si.goat.mobile.features.library.projects.CheckoutKey
import si.goat.mobile.features.library.projects.CloudAccount
import si.goat.mobile.features.library.projects.CloudAccountFormat
import si.goat.mobile.features.library.projects.CloudAccountSnapshot
import si.goat.mobile.features.library.projects.CloudAccountStatus
import si.goat.mobile.features.library.projects.CloudAndProjectsViewModel
import si.goat.mobile.features.library.projects.CloudMachine
import si.goat.mobile.features.library.projects.CloudProjectsRepository
import si.goat.mobile.features.library.projects.CloudRoomState
import si.goat.mobile.features.library.projects.CloudRunActionKind
import si.goat.mobile.features.library.projects.CloudRunCard
import si.goat.mobile.features.library.projects.CloudRunPhase
import si.goat.mobile.features.library.projects.CloudRunPresenter
import si.goat.mobile.features.library.projects.CloudRunStage
import si.goat.mobile.features.library.projects.CloudRunStageStatus
import si.goat.mobile.features.library.projects.IncomingShareDraft
import si.goat.mobile.features.library.projects.IncomingShareModel
import si.goat.mobile.features.library.projects.MeshApprovalRequest
import si.goat.mobile.features.library.projects.PreviewCloudProjectsRepository
import si.goat.mobile.features.library.projects.ProjectCheckout
import si.goat.mobile.features.library.projects.ProjectGroup
import si.goat.mobile.features.library.projects.ProjectRemovalPlanner
import si.goat.mobile.features.library.projects.ProjectRemovalTarget
import si.goat.mobile.features.library.projects.ProjectThreadRef
import si.goat.mobile.features.library.projects.QrApprovalPhase
import si.goat.mobile.features.library.projects.QrHostOption
import si.goat.mobile.features.library.projects.QrVerification
import si.goat.mobile.features.library.projects.SigningProtection
import si.goat.mobile.features.library.projects.TempWebApprovalRequest
import si.goat.mobile.features.library.projects.UnavailableApprovalSigner

@OptIn(ExperimentalCoroutinesApi::class)
class Wave12GCloudProjectsTest {

    @Before
    fun setUpMain() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
    }

    @After
    fun tearDownMain() {
        Dispatchers.resetMain()
    }

    // ---------------------------------------------------------------------------------------------
    // 3. Cloud account + run card, projects, QR approval, incoming shares
    // ---------------------------------------------------------------------------------------------

    @Test
    fun cloudRunCardCopyDurationAndActionsMatchCloudTaskStatus() {
        assertEquals("Codex is working", CloudRunPresenter.headline("Codex", CloudRunPhase.RUNNING))
        assertEquals("Codex finished", CloudRunPresenter.headline("Codex", CloudRunPhase.SUCCEEDED))
        assertEquals("Codex stopped with an error", CloudRunPresenter.headline("Codex", CloudRunPhase.FAILED))
        assertEquals("Codex run cancelled", CloudRunPresenter.headline("Codex", CloudRunPhase.CANCELLED))
        assertEquals("Codex status unknown", CloudRunPresenter.headline("Codex", CloudRunPhase.UNKNOWN))
        assertEquals("Pull request ready", CloudRunPresenter.resultStageLabel(CloudRunPhase.SUCCEEDED, hasPullRequest = true))
        assertEquals("Finished", CloudRunPresenter.resultStageLabel(CloudRunPhase.SUCCEEDED, hasPullRequest = false))
        assertEquals("Return result", CloudRunPresenter.resultStageLabel(CloudRunPhase.RUNNING, hasPullRequest = false))
        assertEquals("450ms", CloudRunPresenter.formatDuration(450))
        assertEquals("2.5s", CloudRunPresenter.formatDuration(2_500))
        assertEquals("1m 5s", CloudRunPresenter.formatDuration(65_000))
        assertEquals("1h", CloudRunPresenter.formatDuration(3_600_000))
        assertEquals("1h 5s", CloudRunPresenter.formatDuration(3_605_000))
        assertEquals("1h 1m 0s", CloudRunPresenter.formatDuration(3_660_000))

        val running = CloudRunCard(
            provider = "Codex", phase = CloudRunPhase.RUNNING, title = "Codex is working", message = null,
            stages = listOf(
                CloudRunStage("prepare", "Prepare launch", CloudRunStageStatus.DONE),
                CloudRunStage("run", "Run in the cloud", CloudRunStageStatus.RUNNING, detail = "Running tests"),
            ),
            startedAtMs = null, endedAtMs = null, taskUrl = "https://cloud.example/t/1", prUrl = null,
        )
        assertEquals("Codex is working", CloudRunPresenter.titleLine(running))
        assertEquals("Run in the cloud · Running tests", CloudRunPresenter.currentStageLine(running))
        assertEquals(listOf(CloudRunActionKind.OPEN_TASK), CloudRunPresenter.actions(running, canRetry = false).map { it.kind })
        val done = running.copy(
            phase = CloudRunPhase.SUCCEEDED, title = "Codex finished", startedAtMs = 0, endedAtMs = 65_000, prUrl = "https://github.com/a/b/pull/1",
            stages = running.stages.map { it.copy(status = CloudRunStageStatus.DONE, detail = null) },
        )
        assertEquals("Codex finished · 1m 5s", CloudRunPresenter.titleLine(done))
        assertNull(CloudRunPresenter.currentStageLine(done))
        assertEquals(listOf("Retry", "Open pull request", "Open in Codex"), CloudRunPresenter.actions(done, canRetry = true).map { it.label })
    }

    @Test
    fun accountCardStatesMatchMobileAccountSignInCard() {
        assertEquals("Live", CloudAccountFormat.roomLabel(CloudRoomState.CONNECTED))
        assertEquals("Connecting", CloudAccountFormat.roomLabel(CloudRoomState.CONNECTING))
        assertEquals("Paused", CloudAccountFormat.roomLabel(CloudRoomState.PAUSED))
        assertEquals("Pen 2 E2EE", CloudAccountFormat.roomLabel(CloudRoomState.IDLE))
        val signedOut = CloudAccountSnapshot()
        assertEquals("Connect with Google", CloudAccountFormat.title(signedOut))
        assertEquals("Find your signed-in machines automatically", CloudAccountFormat.subtitle(signedOut))
        val signedIn = CloudAccountSnapshot(status = CloudAccountStatus.SIGNED_IN, account = CloudAccount("acc-1", null, emptyList()))
        assertEquals("GOAT Account", CloudAccountFormat.title(signedIn))
        assertEquals("acc-1", CloudAccountFormat.subtitle(signedIn))
        assertEquals("j@x.ai", CloudAccountFormat.subtitle(signedIn.copy(account = CloudAccount("acc-1", "j@x.ai", emptyList()))))
        assertEquals("Online on your account", CloudAccountFormat.machineStatus(CloudMachine("n1", "mbp", online = true)))
        assertEquals("Offline", CloudAccountFormat.machineStatus(CloudMachine("n1", "mbp", online = false)))
        assertEquals("Removed from machine", CloudAccountFormat.machineStatus(CloudMachine("n1", "mbp", online = true, revoked = true)))
        assertEquals("123 456", CloudAccountFormat.formatSasCode("123456"))
        assertEquals("12345", CloudAccountFormat.formatSasCode("12345"))
        assertEquals("Approve on mbp", CloudAccountFormat.approvalTitle("mbp"))
        assertEquals("Continue with Google", CloudAccountFormat.googleButtonLabel(signingIn = false))
        assertEquals("Opening browser…", CloudAccountFormat.googleButtonLabel(signingIn = true))
        assertEquals("Finish sign-in in your browser", CloudAccountFormat.browserFlowTitle(BrowserFlowState.WAITING))
        assertEquals("Sign-in isn't finished", CloudAccountFormat.browserFlowTitle(BrowserFlowState.PAUSED))
        assertEquals("Connect", CloudAccountFormat.machineButtonLabel(busy = false))
        assertEquals("Requesting…", CloudAccountFormat.machineButtonLabel(busy = true))
        assertTrue(CloudAccountFormat.EMPTY_MACHINES.startsWith("No online machines found on this account yet."))
    }

    private fun checkout(id: String, title: String = "goat", env: String = "mbp", root: String = "/src/$id", canOperate: Boolean = true) =
        ProjectCheckout(projectId = id, title = title, environmentId = "env-$env", environmentLabel = env, workspaceRoot = root, canOperate = canOperate)

    @Test
    fun projectRemovalPlannerEnglishLinesAndDangerRowsMatchRn() {
        val single = ProjectGroup(id = "g1", name = "goat", members = listOf(checkout("p1")))
        val threads = listOf(
            ProjectThreadRef("t1", "p1", "env-mbp"), ProjectThreadRef("t2", "p1", "env-mbp"),
            ProjectThreadRef("t3", "p1", "env-mbp", isSubagent = true), ProjectThreadRef("t4", "p1", "env-mbp", sideChatOf = "t1"),
            ProjectThreadRef("t5", "other", "env-mbp"),
        )
        val plan = ProjectRemovalPlanner.plan(single, single.members, threads, unloadedThreadCount = 1)
        assertEquals(ProjectRemovalTarget.PROJECT, plan.target)
        assertEquals(3, plan.threadCount)
        assertEquals("Remove project", plan.title)
        assertEquals("Remove project", plan.confirmLabel)
        assertEquals(
            listOf(
                "Remove project \"goat\" and delete its 3 threads?",
                "Path: /src/p1",
                "Environment: mbp",
                "Those threads and any archived threads are deleted from GOAT. Provider sessions are kept.",
                "This removes only the project entries, not the files on disk.",
                "This action cannot be undone.",
            ).joinToString("\n"),
            plan.message,
        )
        assertNull(ProjectRemovalPlanner.plan(single, single.members, threads, unloadedThreadCount = null).threadCount)
        assertTrue(ProjectRemovalPlanner.plan(single, single.members, threads, null).message.startsWith("Remove project \"goat\" and delete its threads?"))
        assertTrue(ProjectRemovalPlanner.plan(single, single.members, listOf(threads[0]), 0).message.startsWith("Remove project \"goat\" and delete its 1 thread?"))
        val none = ProjectRemovalPlanner.plan(single, single.members, emptyList(), unloadedThreadCount = 0)
        assertTrue(none.message.startsWith("Remove project \"goat\"?\n"))
        assertTrue(none.message.contains("Any archived threads are deleted from GOAT. Provider sessions are kept."))

        val group = ProjectGroup(id = "g2", name = "goat", members = listOf(checkout("p1"), checkout("p2", env = "mini")))
        val partial = ProjectRemovalPlanner.plan(group, listOf(group.members[1]), emptyList(), unloadedThreadCount = 0)
        assertEquals(ProjectRemovalTarget.CHECKOUT, partial.target)
        assertEquals("Remove checkout", partial.confirmLabel)
        assertTrue(partial.message.contains("Other entries in this grouped project are unaffected."))
        val whole = ProjectRemovalPlanner.plan(group, group.members, emptyList(), unloadedThreadCount = 0)
        assertTrue(whole.message.contains("This removes 2 grouped project entries."))
        val withOthers = ProjectRemovalPlanner.plan(single.copy(hasOtherMembers = true), single.members, emptyList(), 0)
        assertEquals(ProjectRemovalTarget.CHECKOUT, withOthers.target)

        assertEquals("Remove this project everywhere", ProjectRemovalPlanner.dangerRow(group).label)
        assertEquals("Deletes all 2 checkout entries and their threads on every machine. Files on disk are not touched.", ProjectRemovalPlanner.dangerRow(group).description)
        assertEquals("Remove project", ProjectRemovalPlanner.dangerRow(single).label)
        assertEquals("Deletes the project entry and its threads. Files on disk are not touched.", ProjectRemovalPlanner.dangerRow(single).description)
        assertEquals("Remove checkout", ProjectRemovalPlanner.dangerRow(single.copy(hasOtherMembers = true)).label)
        assertFalse(ProjectRemovalPlanner.showsPerCheckoutRemove(single))
        assertTrue(ProjectRemovalPlanner.showsPerCheckoutRemove(single.copy(hasOtherMembers = true)))
        assertTrue(ProjectRemovalPlanner.showsPerCheckoutRemove(group))
    }

    private val c22 = "A".repeat(22)
    private val p43 = "10EoZztkvF3xo8nKwSIaTXZ9Uqhkf8_olLh7-Q7SA6c"
    private val r16 = "C".repeat(16)

    @Test
    fun approveQrParserStrictKeysLengthsTtlOriginAndExternalLinks() {
        val now = 1_000_000L
        val mesh = "goat2-approve:mesh/v1?c=$c22&p=$p43&m=mesh-1&a=node.a&r=$r16&e=${now + 90}"
        val valid = ApproveQrParser.classify(mesh, now) as ApproveQrClassification.Valid
        assertEquals("mesh-1", (valid.payload as ApproveQrPayload.MeshJoin).meshId)
        assertEquals("Mesh-join QR code has expired", (ApproveQrParser.classify(mesh.replace("e=${now + 90}", "e=$now"), now) as ApproveQrClassification.Expired).reason)
        assertTrue(ApproveQrParser.classify(mesh.replace("e=${now + 90}", "e=${now + 125}"), now) is ApproveQrClassification.Valid)
        assertTrue(ApproveQrParser.classify(mesh.replace("e=${now + 90}", "e=${now + 126}"), now) is ApproveQrClassification.Invalid)
        assertTrue(ApproveQrParser.classify("$mesh&x=1", now) is ApproveQrClassification.Invalid)
        assertTrue(ApproveQrParser.classify("$mesh&m=dup", now) is ApproveQrClassification.Invalid)
        assertTrue(ApproveQrParser.classify(mesh.replace("&r=$r16", ""), now) is ApproveQrClassification.Invalid)
        assertTrue(ApproveQrParser.classify(mesh.replace("c=$c22", "c=${c22}A"), now) is ApproveQrClassification.Invalid)
        assertTrue(ApproveQrParser.classify("$mesh&token=abc", now) is ApproveQrClassification.Invalid)
        assertTrue(ApproveQrParser.classify(mesh.replace("m=mesh-1", "m=mesh+1"), now) is ApproveQrClassification.Invalid)

        val web = "goat2-approve:web/v1?s=$r16&n=$c22&p=$p43&o=https%3A%2F%2Fapp.trygoat.ai&e=${now + 60}"
        assertTrue(ApproveQrParser.classify(web, now) is ApproveQrClassification.Valid)
        assertTrue(ApproveQrParser.classify(web.replace("e=${now + 60}", "e=${now + 66}"), now) is ApproveQrClassification.Invalid)
        assertEquals("Temporary web QR code has expired", (ApproveQrParser.classify(web.replace("e=${now + 60}", "e=${now - 1}"), now) as ApproveQrClassification.Expired).reason)
        assertTrue(ApproveQrParser.classify(web.replace("app.trygoat.ai", "app.trygoat.ai.evil.com"), now) is ApproveQrClassification.Invalid)
        assertTrue(ApproveQrParser.validateTempWebOrigin("https://nightly.app.trygoat.ai"))
        assertFalse(ApproveQrParser.validateTempWebOrigin("http://app.trygoat.ai"))
        assertFalse(ApproveQrParser.validateTempWebOrigin("https://app.trygoat.ai/"))
        assertFalse(ApproveQrParser.validateTempWebOrigin("https://user@app.trygoat.ai"))
        assertFalse(ApproveQrParser.validateTempWebOrigin("http://127.0.0.1:8080"))
        assertTrue(ApproveQrParser.validateTempWebOrigin("http://127.0.0.1:8080", allowLoopbackForTests = true))

        assertNull(ApproveQrParser.classify("hello world", now))
        assertNull(ApproveQrParser.classify("goat2://pair?x=1", now))
        val external = ApproveQrParser.classify("goat2://approve?x=1", now) as ApproveQrClassification.Invalid
        assertEquals("External deep-link approval URLs are not allowed; scan the in-app QR code", external.reason)
        assertTrue(ApproveQrParser.isBlockedExternalApprovalDeepLink("goat2-dev://mesh-join/abc"))
        assertTrue(ApproveQrParser.isBlockedExternalApprovalDeepLink("GOAT2-APPROVE:mesh/v1"))
        assertFalse(ApproveQrParser.isBlockedExternalApprovalDeepLink("goat2://new?prompt=x"))
    }

    @Test
    fun verificationCodesKeyHashAndErrorCopyFailClosed() {
        assertEquals("123 456", QrVerification.normalizeMeshCode("12-34 56"))
        assertNull(QrVerification.normalizeMeshCode("12345"))
        assertNull(QrVerification.normalizeMeshCode("1234567"))
        assertTrue(QrVerification.isValidWebMatch("07"))
        assertTrue(QrVerification.isValidWebMatch("0 7"))
        assertFalse(QrVerification.isValidWebMatch("7"))
        assertFalse(QrVerification.isValidWebMatch("0a"))
        assertFalse(QrVerification.isValidWebMatch("123"))

        val sign = ByteArray(32) { it.toByte() }
        val noise = ByteArray(32) { (it + 100).toByte() }
        val b64 = Base64.getUrlEncoder().withoutPadding()
        val hash = b64.encodeToString(MessageDigest.getInstance("SHA-256").digest(sign + byteArrayOf(0) + noise))
        assertTrue(QrVerification.pubKeyHashMatches(b64.encodeToString(sign), b64.encodeToString(noise), hash))
        assertFalse(QrVerification.pubKeyHashMatches(b64.encodeToString(noise), b64.encodeToString(sign), hash))
        assertFalse(QrVerification.pubKeyHashMatches("!!!", b64.encodeToString(noise), hash))

        assertEquals("This QR code expired. Show a fresh QR code and scan again.", QrVerification.userMessage("qr_challenge_expired", null))
        assertEquals("This QR code expired. Show a fresh QR code and scan again.", QrVerification.userMessage("challenge_expired", null))
        assertEquals("The 6-digit code did not match. Show a new QR code and try again.", QrVerification.userMessage("invalid_verify_code", null))
        assertEquals("This website origin is not allowed for temporary web login.", QrVerification.userMessage("origin_not_allowed", null))
        assertEquals("Biometric confirmation was canceled.", QrVerification.userMessage("ERR_BIOMETRIC_CANCELLED", null))
        assertEquals("Face ID or device biometrics must be enabled to approve.", QrVerification.userMessage("ERR_BIOMETRIC_UNAVAILABLE", null))
        assertEquals("server said no", QrVerification.userMessage("weird", "server said no"))
        assertEquals("Could not complete approval.", QrVerification.userMessage(null, null))

        val status = UnavailableApprovalSigner.status()
        assertFalse(status.provisioned)
        assertFalse(status.biometricAvailable)
        assertEquals(SigningProtection.UNAVAILABLE, status.protection)
    }

    @Test
    fun incomingShareAndroidDeletionRuleAndNewestFirstDedupe() {
        assertTrue(IncomingShareModel.isAcceptedFileUri("file:///data/user/0/si.goat/cache/shared-1/a.png"))
        assertFalse(IncomingShareModel.isAcceptedFileUri("content://media/external/1"))
        assertFalse(IncomingShareModel.isAcceptedFileUri("file:///data/x/../y"))
        assertFalse(IncomingShareModel.isAcceptedFileUri("file:///data/x/%2E%2E/y"))
        val cache = "file:///data/user/0/si.goat/cache"
        val uuid = "0f8fad5b-d9cb-469f-a165-70867728950e"
        assertTrue(IncomingShareModel.canDeleteSharedFile("file:///data/data/si.goat/cache/shared-$uuid/a.png", cache))
        assertTrue(IncomingShareModel.canDeleteSharedFile("file:///data/user/0/si.goat/cache/shared-$uuid/a.png", cache))
        assertFalse(IncomingShareModel.canDeleteSharedFile("file:///data/user/0/si.goat/cache/other/a.png", cache))
        assertFalse(IncomingShareModel.canDeleteSharedFile("file:///data/user/0/si.goat/cache/shared-$uuid/sub/a.png", cache))
        assertFalse(IncomingShareModel.canDeleteSharedFile("file:///sdcard/Download/a.png", cache))
        assertFalse(IncomingShareModel.canDeleteSharedFile("file:///data/user/0/si.goat/cache/shared-$uuid/../a.png", cache))
        val a = IncomingShareDraft("a", 1, "old", emptyList(), emptyList())
        val b = IncomingShareDraft("b", 3, "new", emptyList(), emptyList())
        val a2 = IncomingShareDraft("a", 2, "dup", emptyList(), emptyList())
        assertEquals(listOf("b", "a"), IncomingShareModel.sortAndDedupe(listOf(a, b, a2)).map { it.id })
        assertEquals("dup", IncomingShareModel.sortAndDedupe(listOf(a, b, a2)).last().text)
    }

    private class FakeCloudRepo : CloudProjectsRepository {
        var pendingSignIn: CompletableDeferred<Result<CloudAccountSnapshot>>? = null
        var pendingDelete: CompletableDeferred<Result<Unit>>? = null
        var groups = mutableListOf<ProjectGroup>()
        val deleted = mutableListOf<Pair<String, Boolean>>()
        var failDelete: String? = null
        val approvals = mutableListOf<String>()
        var computers = listOf(QrHostOption("env-mbp", "mbp", "node-mbp"))
        var approveError: Throwable? = null
        var bindResult: Result<ApprovalKeyBindResult>? = null
        var bindCalls = 0
        override suspend fun requestApprovalKeyBinding(nodeId: String, body: BindApprovalKeyRequest): Result<ApprovalKeyBindResult> {
            bindCalls++
            return bindResult ?: Result.failure(IllegalStateException("not configured"))
        }
        override suspend fun refreshAccount() = Result.success(CloudAccountSnapshot())
        override suspend fun signIn() = pendingSignIn?.await() ?: Result.success(CloudAccountSnapshot(status = CloudAccountStatus.SIGNED_IN, account = CloudAccount("acc", "j@x.ai", emptyList())))
        override suspend fun signOut() = Result.success(Unit)
        override suspend fun requestMachineApproval(nodeId: String) = Result.success(CloudAccountSnapshot())
        override suspend fun latestCloudRun(threadId: String) = Result.success<CloudRunCard?>(null)
        override suspend fun retryCloudRun(threadId: String) = Result.success(Unit)
        override suspend fun projects() = Result.success(groups.toList())
        override suspend fun projectThreads(groupId: String, members: Set<CheckoutKey>) = Result.success(emptyList<ProjectThreadRef>() to 0)
        override suspend fun deleteProject(environmentId: String, projectId: String, force: Boolean): Result<Unit> {
            deleted += projectId to force
            pendingDelete?.let { return it.await() }
            return if (projectId == failDelete) Result.failure(IllegalStateException("disk busy")) else Result.success(Unit)
        }
        private val preview = PreviewCloudProjectsRepository()
        override suspend fun resolvePhoneApprovalContext(nodeId: String) = preview.resolvePhoneApprovalContext(nodeId)
        override suspend fun inspectMeshJoin(payload: ApproveQrPayload.MeshJoin) =
            preview.inspectMeshJoin(payload).map { it.copy(deviceName = "Studio") }
        override suspend fun inspectTempWeb(payload: ApproveQrPayload.TempWeb) =
            preview.inspectTempWeb(payload).map { it.copy(computers = computers) }
        override suspend fun approveMeshJoin(nodeId: String, body: MeshApprovalRequest) =
            recordApproval(body.signature, body.verifyCode)
        override suspend fun approveTempWeb(body: TempWebApprovalRequest) =
            recordApproval(requireNotNull(body.grant.sig), body.numberMatch)
        private fun recordApproval(signature: String, code: String): Result<Unit> {
            approveError?.let { return Result.failure(it) }
            approvals += "$signature|$code"
            return Result.success(Unit)
        }
        override suspend fun pendingShares(ingestNative: Boolean) = Result.success(emptyList<IncomingShareDraft>())
        override suspend fun consumeShare(id: String) = Result.success(Unit)
    }

    @Test
    fun removingProjectCannotBeDismissedOrReplaced() {
        val repo = FakeCloudRepo()
        repo.groups += ProjectGroup("g1", "goat", listOf(checkout("p1", title = "goat")))
        repo.pendingDelete = CompletableDeferred()
        val vm = CloudAndProjectsViewModel(repo)
        vm.loadProjects()
        vm.requestRemoval("g1")
        val plan = vm.uiState.value.pendingRemoval
        vm.confirmRemoval()
        vm.cancelRemoval()
        vm.requestRemoval("g1")
        assertTrue(vm.uiState.value.removing)
        assertEquals(plan, vm.uiState.value.pendingRemoval)
        repo.pendingDelete!!.complete(Result.success(Unit))
    }

    @Test
    fun lateSignInSuccessDoesNotUndoCancellation() {
        val repo = FakeCloudRepo()
        val pending = CompletableDeferred<Result<CloudAccountSnapshot>>()
        repo.pendingSignIn = pending
        val vm = CloudAndProjectsViewModel(repo)
        vm.signIn()
        vm.cancelSignIn()
        pending.complete(Result.success(CloudAccountSnapshot(status = CloudAccountStatus.SIGNED_IN, account = CloudAccount("acc", "j@x.ai", emptyList()))))
        assertEquals(CloudAccountStatus.SIGNED_OUT, vm.uiState.value.account.status)
    }

    private class FakeSigner(
        private val biometricAvailable: Boolean,
        private val protection: SigningProtection = if (biometricAvailable) SigningProtection.ANDROID_KEYSTORE_BIOMETRIC_AES else SigningProtection.UNAVAILABLE,
    ) : ApprovalSigner {
        var signed = 0
        override fun status() = ApprovalSignerStatus(provisioned = biometricAvailable, biometricAvailable = biometricAvailable,
            protection = protection, signPub = "MzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzM")
        override suspend fun sign(transcriptBase64Url: String, reason: String): Result<String> {
            signed++
            assertTrue(reason.isNotBlank())
            assertTrue(Regex("^[A-Za-z0-9_-]+$").matches(transcriptBase64Url))
            return Result.success("sig")
        }
    }

    @Test
    fun projectsViewModelConfirmsRemovalDeletesWithForceAndStopsAtFirstFailure() {
        val repo = FakeCloudRepo()
        repo.groups += ProjectGroup("g1", "goat", listOf(checkout("p1", title = "goat"), checkout("p2", title = "goat", env = "mini")))
        repo.groups += ProjectGroup("g2", "locked", listOf(checkout("p9", title = "locked", canOperate = false)))
        val vm = CloudAndProjectsViewModel(repo, signer = FakeSigner(true), nowSec = { 1_000_000L })
        assertTrue(vm is androidx.lifecycle.ViewModel)
        vm.loadProjects()
        assertEquals(2, vm.uiState.value.projects.size)

        vm.requestRemoval("g2")
        assertNull(vm.uiState.value.pendingRemoval)
        assertEquals("Failed to remove project", vm.uiState.value.alert?.title)
        assertEquals("This connection cannot change projects in mbp.", vm.uiState.value.alert?.message)
        vm.dismissAlert()

        vm.requestRemoval("g1")
        assertEquals(ProjectRemovalTarget.PROJECT, vm.uiState.value.pendingRemoval?.target)
        vm.cancelRemoval()
        assertNull(vm.uiState.value.pendingRemoval)
        assertTrue(repo.deleted.isEmpty())

        repo.failDelete = "p1"
        vm.requestRemoval("g1")
        vm.confirmRemoval()
        assertEquals(listOf("p1" to true), repo.deleted)
        assertEquals("Failed to remove \"goat\"", vm.uiState.value.alert?.title)
        assertEquals("disk busy", vm.uiState.value.alert?.message)
        assertFalse(vm.uiState.value.removing)

        repo.failDelete = null
        vm.dismissAlert()
        vm.requestRemoval("g1", CheckoutKey("env-mini", "p2"))
        assertEquals(ProjectRemovalTarget.CHECKOUT, vm.uiState.value.pendingRemoval?.target)
        vm.confirmRemoval()
        assertEquals("p2" to true, repo.deleted.last())
        assertNull(vm.uiState.value.alert)
    }

    @Test
    fun qrApprovalViewModelFailsClosedWithoutKeystoreBiometricsAndEnforcesCodeExpiryAndHost() {
        var now = 1_000_000L
        val mesh = "goat2-approve:mesh/v1?c=$c22&p=$p43&m=mesh-1&a=node.a&r=$r16&e=${now + 90}"

        listOf(UnavailableApprovalSigner, FakeSigner(biometricAvailable = true, protection = SigningProtection.SIMULATOR_MEMORY)).forEach { signer ->
            val closedRepo = FakeCloudRepo()
            val closed = CloudAndProjectsViewModel(closedRepo, signer = signer, nowSec = { now })
            closed.scanQr(mesh)
            assertEquals(QrApprovalPhase.REVIEW, closed.uiState.value.qr.phase)
            assertEquals("Studio", closed.uiState.value.qr.mesh?.deviceName)
            closed.updateCode("123456")
            closed.approveQr()
            assertEquals("Face ID or device biometrics must be enabled to approve.", closed.uiState.value.qr.error)
            assertTrue(closedRepo.approvals.isEmpty())
        }

        val repo = FakeCloudRepo()
        val signer = FakeSigner(true)
        val vm = CloudAndProjectsViewModel(repo, signer = signer, nowSec = { now })
        vm.scanQr("not a qr payload")
        assertEquals(QrApprovalPhase.IDLE, vm.uiState.value.qr.phase)
        vm.scanQr(mesh)
        vm.updateCode("123")
        vm.approveQr()
        assertEquals("Enter all 6 verification digits shown on the new computer.", vm.uiState.value.qr.error)
        assertEquals(0, signer.signed)
        vm.updateCode("123 456")
        now += 91
        vm.approveQr()
        assertEquals("This QR code expired. Show a fresh QR code and scan again.", vm.uiState.value.qr.error)
        assertEquals(0, signer.signed)
        now -= 91
        vm.approveQr()
        assertEquals(QrApprovalPhase.SUCCESS, vm.uiState.value.qr.phase)
        assertEquals(listOf("sig|123 456"), repo.approvals)

        repo.computers = listOf(QrHostOption("env-mbp", "mbp", "node-mbp"), QrHostOption("env-mini", "mini", "node-mini"))
        val web = "goat2-approve:web/v1?s=$r16&n=$c22&p=$p43&o=https%3A%2F%2Fapp.trygoat.ai&e=${now + 60}"
        vm.closeQr()
        vm.scanQr(web)
        assertEquals("https://app.trygoat.ai", vm.uiState.value.qr.web?.origin)
        assertEquals(2, vm.uiState.value.qr.web?.computers?.size)
        vm.selectHost("env-mini")
        assertEquals("env-mini", vm.uiState.value.qr.selectedHostId)
        vm.updateCode("7")
        vm.approveQr()
        assertEquals("Enter the 2-digit number shown on the browser.", vm.uiState.value.qr.error)
        vm.updateCode("4 2")
        vm.approveQr()
        assertEquals(QrApprovalPhase.SUCCESS, vm.uiState.value.qr.phase)

        vm.closeQr()
        vm.scanQr("goat2-approve:mesh/v1?c=short")
        assertEquals(QrApprovalPhase.FAILED, vm.uiState.value.qr.phase)
        assertNotNull(vm.uiState.value.qr.error)
        vm.closeQr()
        vm.scanQr("goat2://approve?x=1")
        assertEquals(QrApprovalPhase.FAILED, vm.uiState.value.qr.phase)
        assertEquals("External deep-link approval URLs are not allowed; scan the in-app QR code", vm.uiState.value.qr.error)
    }

    // MobileAccountSignInCard.tsx:298-303 handleCancelSignIn; QrApprovalSheet.tsx:379-409 bind-key step
    @Test
    fun cancelSignInEndsBrowserFlowAndBindKeyStepFollowsServerRequirement() {
        var now = 1_000_000L
        val repo = FakeCloudRepo()
        val signer = FakeSigner(true)
        val vm = CloudAndProjectsViewModel(repo, signer = signer, nowSec = { now })
        vm.signIn()
        assertEquals(CloudAccountStatus.SIGNED_IN, vm.uiState.value.account.status)
        vm.cancelSignIn()
        assertEquals(CloudAccountStatus.SIGNED_OUT, vm.uiState.value.account.status)
        assertNull(vm.uiState.value.account.browserFlow)
        assertNull(vm.uiState.value.account.error)

        repo.approveError = ApprovalSigningException("approval_sign_key_required", "required")
        vm.scanQr("goat2-approve:mesh/v1?c=$c22&p=$p43&m=mesh-1&a=node.a&r=$r16&e=${now + 90}")
        vm.updateCode("123456")
        vm.approveQr()
        assertEquals(QrApprovalPhase.REVIEW, vm.uiState.value.qr.phase)
        assertTrue(vm.uiState.value.qr.needsSignKeyBind)
        assertEquals("Confirm this phone's biometric approval key on your computer first.", vm.uiState.value.qr.error)
        val signedBeforeBind = signer.signed
        repo.bindResult = Result.success(ApprovalKeyBindResult(alreadyBoundSameKey = false))
        vm.requestApprovalKeyBinding()
        assertEquals(1, repo.bindCalls)
        assertEquals(signedBeforeBind + 1, signer.signed)
        assertTrue(vm.uiState.value.qr.bindPendingOnDesktop)
        assertFalse(vm.uiState.value.qr.bindingKey)
    }
}
