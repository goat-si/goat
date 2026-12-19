package si.goat.mobile

import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.CloneProjectRequest
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.CreateNewProjectRequest
import si.goat.mobile.core.ForceStopOutcome
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.ProjectMetadataUpdate
import si.goat.mobile.core.UnboundGoatCoreClient
import si.goat.mobile.features.agentawareness.CoreAgentAwarenessRepository
import si.goat.mobile.features.agentawareness.MentionQuery
import si.goat.mobile.features.cloudprojects.ApproveQrPayload
import si.goat.mobile.features.cloudprojects.BindApprovalKeyRequest
import si.goat.mobile.features.cloudprojects.CheckoutKey
import si.goat.mobile.features.cloudprojects.CoreCloudProjectsRepository
import si.goat.mobile.features.cloudprojects.MeshApprovalRequest
import si.goat.mobile.features.cloudprojects.TempWebApprovalRequest
import si.goat.mobile.features.cloudprojects.TempWebGrant
import si.goat.mobile.features.reviewdecisions.CoreReviewDecisionsRepository
import si.goat.mobile.features.reviewdecisions.DecisionHistoryQuery
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.ui.features.thread.ThreadDraftStore
import si.goat.mobile.ui.workspace.registerWorkspaceDestinations

/**
 * Red-first N4-01 binding, destination registration, fail-closed default, and preview flow tests.
 */
class Wave12GN4BindingTest {
    private val sampleMeshPayload = ApproveQrPayload.MeshJoin(
        joinChallenge = "challenge-1",
        pubKeyHash = "10EoZztkvF3xo8nKwSIaTXZ9Uqhkf8_olLh7-Q7SA6c",
        meshId = "mesh-1",
        approverNodeId = "node-mbp",
        requestId = "req-1",
        expSec = 1_700_000_120L,
    )

    private val sampleWebPayload = ApproveQrPayload.TempWeb(
        session = "sess-1",
        nonce = "nonce-1",
        pubKeyHash = "10EoZztkvF3xo8nKwSIaTXZ9Uqhkf8_olLh7-Q7SA6c",
        origin = "https://web.trygoat.ai",
        expSec = 1_700_000_060L,
    )

    private val sampleTempWebRequest = TempWebApprovalRequest(
        qrSessionId = "sess-1",
        nonce = "nonce-1",
        numberMatch = "42",
        grant = TempWebGrant(
            grantId = "grant-1",
            accountId = "acct-1",
            meshId = "mesh-1",
            targetNodeId = "node-mbp",
            sessionId = "sess-1",
            nonce = "nonce-1",
            origin = "https://web.trygoat.ai",
            webSignPub = "web-sign-pub",
            webNoisePub = "web-noise-pub",
            issuedAtMs = 1_700_000_000_000L,
            expiresAtMs = 1_700_000_060_000L,
            idleTimeoutMs = 300_000L,
            approverPhoneId = "phone-1",
            approverSignPub = "phone-sign-pub",
            browserLabel = "Chrome",
            ipRegion = null,
            sig = "sig-1",
        ),
    )

    private fun workspaceNavigator(coreClient: PreviewGoatCoreClient = PreviewGoatCoreClient()): GoatNavigator {
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(
                coreClient = coreClient,
                draftStore = ThreadDraftStore(),
                isPreviewDemoActive = true,
                lastOpenedThreadId = { null },
            )
        }
        return GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
    }

    @Test
    fun workspaceRegistryRegistersEveryWave12GRoute() {
        val navigator = workspaceNavigator()

        assertTrue(navigator.canOpen(GoatRouteName.SettingsDecisionInbox))
        assertTrue(navigator.canOpen(GoatRouteName.Decisions))
        assertTrue(navigator.canOpen(GoatRouteName.ThreadAgents))
        assertTrue(navigator.canOpen(GoatRouteName.ThreadBackgroundWork))
        assertTrue(navigator.canOpen(GoatRouteName.SettingsProjectOverview))

        // RN Stack.tsx:840-868: the whole Add Project flow is ported and registered (U7-25).
        val addProject = listOf(
            GoatRouteName.AddProject,
            GoatRouteName.AddProjectRepository,
            GoatRouteName.AddProjectDestination,
            GoatRouteName.AddProjectLocal,
            GoatRouteName.AddProjectNew,
        )
        addProject.forEach { name ->
            assertTrue("${name.rnName} must be registered", navigator.canOpen(name))
        }

        val decisionInbox = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsDecisionInbox))
        val projectOverview = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsProjectOverview))
        assertTrue(navigator.navigate(decisionInbox))
        assertEquals(decisionInbox, navigator.topRoute)
        assertTrue(navigator.navigate(projectOverview))
        assertEquals(projectOverview, navigator.topRoute)
        assertTrue(navigator.goBack())
        assertEquals(decisionInbox, navigator.topRoute)
        assertTrue(navigator.goBack())
        assertTrue(navigator.stack.isEmpty())
    }

    @Test
    fun notAttachedAgentCoreCallsFailClosed() = runTest {
        val unbound = UnboundGoatCoreClient()

        assertNotAttachedValue(unbound.loadAgentMentionCandidates(MentionQuery(null, "readme")))
        assertNotAttachedValue(unbound.loadAgentSkillCandidates("cxc"))
        assertNotAttachedValue(unbound.loadAgentPullRequestCandidates("42"))
        assertNotAttachedAction(unbound.interruptAgentThread("thread-1"))
        assertNotAttachedValue(unbound.forceStopAgentRun("thread-1", "run-1"))
        assertNotAttachedValue(unbound.loadThreadAgentAwareness("thread-1"))

        val repo = CoreAgentAwarenessRepository(unbound, parentThreadId = "thread-1")
        assertTrue(repo.mentionCandidates(MentionQuery(null, "readme")).isEmpty())
        assertTrue(repo.skillCandidates("cxc").isEmpty())
        assertTrue(repo.pullRequestCandidates("42").isEmpty())
        assertTrue(repo.interruptThread("thread-1").isFailure)
        assertTrue(repo.forceStop("run-1").isFailure)
        assertTrue(repo.forceStopWithOutcome("thread-1", "run-1").isFailure)
        assertTrue(repo.loadThreadAwareness("thread-1").isFailure)
    }

    @Test
    fun notAttachedReviewCoreCallsFailClosed() = runTest {
        val unbound = UnboundGoatCoreClient()

        assertNotAttachedValue(unbound.loadDecisionHistoryEnvironments())
        assertNotAttachedValue(unbound.loadDecisionHistoryProjects())
        assertNotAttachedValue(unbound.loadDecisionHistory(DecisionHistoryQuery.of("env-studio", includeClosed = false)))
        assertNotAttachedValue(unbound.loadLiveDecisionInbox())
        assertNotAttachedAction(unbound.answerLiveDecision("env-studio", "dec-1", "yes"))
        assertNotAttachedAction(unbound.respondLiveApproval("env-studio", "thread-1", "req-1", "allow"))
        assertNotAttachedAction(unbound.submitLiveUserInput("env-studio", "thread-1", "req-1", mapOf("q1" to "yes")))
        assertNotAttachedValue(unbound.loadThreadReviewSections("env-studio", "thread-1"))

        val repo = CoreReviewDecisionsRepository(unbound)
        assertTrue(repo.loadEnvironments().isFailure)
        assertTrue(repo.loadDecisions(DecisionHistoryQuery.of("env-studio", includeClosed = false)).isFailure)
        assertTrue(repo.loadLiveDecisionInbox().isFailure)
        assertTrue(repo.loadThreadReviewSections("env-studio", "thread-1").isFailure)
    }

    @Test
    fun notAttachedCloudAndAddProjectCoreCallsFailClosed() = runTest {
        val unbound = UnboundGoatCoreClient()

        assertNotAttachedValue(unbound.refreshCloudAccount())
        assertNotAttachedValue(unbound.signInCloudAccount())
        assertNotAttachedValue(unbound.cancelCloudSignIn())
        assertNotAttachedValue(unbound.continueCloudSignIn())
        assertNotAttachedAction(unbound.signOutCloudAccount())
        assertNotAttachedValue(unbound.requestCloudMachineApproval("node-mbp"))
        assertNotAttachedValue(unbound.loadLatestCloudRun("thread-1"))
        assertNotAttachedAction(unbound.retryCloudRun("thread-1"))
        assertNotAttachedValue(unbound.loadManagedProjects())
        assertNotAttachedValue(unbound.loadManagedProjectThreads("group-goat", setOf(CheckoutKey("env-mbp", "proj-mbp"))))
        assertNotAttachedAction(unbound.deleteManagedProject("env-mbp", "proj-mbp", force = true))
        assertNotAttachedAction(unbound.updateManagedProject("env-mbp", "proj-mbp", ProjectMetadataUpdate(title = "new")))
        assertNotAttachedValue(unbound.inspectMeshJoinQr(sampleMeshPayload))
        assertNotAttachedValue(unbound.inspectTempWebQr(sampleWebPayload))
        assertNotAttachedValue(unbound.resolvePhoneApprovalContext("node-mbp"))
        assertNotAttachedAction(
            unbound.approveMeshJoinQr(
                "node-mbp",
                MeshApprovalRequest("req-1", "ch", "123456", "hash", "sig", 1_700_000_000_000L),
            ),
        )
        assertNotAttachedAction(unbound.approveTempWebQr(sampleTempWebRequest))
        assertNotAttachedValue(
            unbound.requestApprovalKeyBinding("node-mbp", BindApprovalKeyRequest("mesh-1", 1L, "pub", "proof")),
        )
        assertNotAttachedValue(unbound.loadPendingIncomingShares(ingestNative = true))
        assertNotAttachedAction(unbound.consumeIncomingShare("share-1"))

        assertNotAttachedValue(unbound.loadAddProjectEnvironments())
        assertNotAttachedValue(unbound.loadAddProjectRemoteSources("env-mbp"))
        assertNotAttachedValue(unbound.lookupAddProjectRepository("env-mbp", "github", "goat-si/goat"))
        assertNotAttachedValue(unbound.browseAddProjectFolder("env-mbp", "/src"))
        assertNotAttachedValue(unbound.createAddProjectFolder("env-mbp", "/src", "demo"))
        assertNotAttachedValue(unbound.addLocalProject("env-mbp", "/src/goat"))
        assertNotAttachedValue(unbound.createNewProject(CreateNewProjectRequest("env-mbp", "demo")))
        assertNotAttachedValue(unbound.cloneProjectRepository(CloneProjectRequest("env-mbp", "https://example.com/a/b.git", "/src/b")))

        val repo = CoreCloudProjectsRepository(unbound)
        assertTrue(repo.refreshAccount().isFailure)
        assertTrue(repo.projects().isFailure)
        assertTrue(repo.latestCloudRun("thread-1").isFailure)
        assertTrue(repo.pendingShares(ingestNative = false).isFailure)
    }

    @Test
    fun previewDataFlowsThroughCoreAgentAwarenessRepository() = runTest {
        val preview = PreviewGoatCoreClient()
        val repo = CoreAgentAwarenessRepository(preview, parentThreadId = "thread-m3b")

        val mentions = repo.mentionCandidates(MentionQuery(null, "readme"))
        assertTrue(mentions.any { it.title == "README.md" })

        val skills = repo.skillCandidates("cxc")
        assertTrue(skills.any { it.title == "cxc-dev" })

        val prs = repo.pullRequestCandidates("42")
        assertEquals(listOf(42), prs.map { it.number })

        assertTrue(repo.interruptThread("thread-m3b").isSuccess)
        assertTrue(repo.forceStop("run-1").isSuccess)
        val outcome = repo.forceStopWithOutcome("thread-m3b", "run-1").getOrThrow()
        assertEquals(ForceStopOutcome.STOPPED, outcome.outcome)

        val awareness = repo.loadThreadAwareness("thread-m3b").getOrThrow()
        assertEquals("thread-m3b", awareness.threadId)
        assertTrue(awareness.subagents.isNotEmpty())
    }

    @Test
    fun previewDataFlowsThroughCoreReviewDecisionsRepository() = runTest {
        val preview = PreviewGoatCoreClient()
        val repo = CoreReviewDecisionsRepository(preview)

        val envs = repo.loadEnvironments().getOrThrow()
        assertTrue(envs.any { it.environmentId == "env-studio" && it.connected })

        val projects = repo.loadProjects().getOrThrow()
        assertTrue(projects.any { it.key == "proj-goat" })

        val page = repo.loadDecisions(DecisionHistoryQuery.of("env-studio", includeClosed = false)).getOrThrow()
        assertEquals(listOf("Ship the release?"), page.items.map { it.title })

        val live = repo.loadLiveDecisionInbox().getOrThrow()
        assertTrue(live.items.isNotEmpty())

        val reviewSections = repo.loadThreadReviewSections("env-studio", "thread-m3b").getOrThrow()
        assertTrue(reviewSections.isNotEmpty())
        assertTrue(reviewSections.first().files.isNotEmpty())
    }

    @Test
    fun previewDataFlowsThroughCoreCloudProjectsRepositoryAndAddProjectCalls() = runTest {
        val preview = PreviewGoatCoreClient()
        val repo = CoreCloudProjectsRepository(preview)

        val account = repo.refreshAccount().getOrThrow()
        assertEquals("jun@trygoat.ai", account.account?.email)

        val run = repo.latestCloudRun("thread-m3b").getOrThrow()
        assertNotNull(run)
        assertEquals("Codex", run?.provider)

        val initialProjects = repo.projects().getOrThrow()
        assertEquals(1, initialProjects.size)
        assertEquals(2, initialProjects.first().members.size)

        val threads = repo.projectThreads("group-goat", setOf(CheckoutKey("env-mbp", "proj-mbp"))).getOrThrow()
        assertEquals(listOf("thread-1"), threads.first.map { it.id })

        // Verify stateful delegation across calls on the same PreviewGoatCoreClient instance.
        assertTrue(repo.deleteProject("env-mbp", "proj-mbp", force = true).isSuccess)
        val afterDelete = repo.projects().getOrThrow()
        assertEquals(1, afterDelete.first().members.size)
        assertEquals("proj-mini", afterDelete.first().members.first().projectId)

        val shares = repo.pendingShares(ingestNative = true).getOrThrow()
        assertEquals(listOf("share-1"), shares.map { it.id })

        val meshInspect = repo.inspectMeshJoin(sampleMeshPayload).getOrThrow()
        assertEquals("Mac Studio", meshInspect.deviceName)

        val addEnvs = (preview.loadAddProjectEnvironments() as CoreValueResult.Success).value
        assertTrue(addEnvs.isNotEmpty())
        val envId = addEnvs.first().environmentId
        val sources = (preview.loadAddProjectRemoteSources(envId) as CoreValueResult.Success).value
        assertTrue(sources.any { it.source == "url" })
        val browse = (preview.browseAddProjectFolder(envId, "/src") as CoreValueResult.Success).value
        assertEquals("/src", browse.directoryPath)
        val createdDir = (preview.createAddProjectFolder(envId, "/src", "sandbox") as CoreValueResult.Success).value
        assertEquals("sandbox", createdDir.name)
        val repoInfo = (preview.lookupAddProjectRepository(envId, "github", "goat-si/goat") as CoreValueResult.Success).value
        assertEquals("goat-si/goat", repoInfo.nameWithOwner)
        val local = (preview.addLocalProject(envId, "/src/sandbox") as CoreValueResult.Success).value
        assertEquals("sandbox", local.title)
        val created = (preview.createNewProject(CreateNewProjectRequest(envId, "fresh-app")) as CoreValueResult.Success).value
        assertEquals("fresh-app", created.title)
        val cloned = (preview.cloneProjectRepository(
            CloneProjectRequest(envId, "https://github.com/goat-si/demo.git", "/src/demo"),
        ) as CoreValueResult.Success).value
        assertEquals("demo", cloned.title)
    }

    private fun <T> assertNotAttachedValue(result: CoreValueResult<T>) {
        assertTrue("Expected CoreValueResult.Failure, got $result", result is CoreValueResult.Failure)
        val failure = result as CoreValueResult.Failure
        assertTrue("Expected isUnavailable = true", failure.isUnavailable)
        assertEquals(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON, failure.message)
    }

    private fun assertNotAttachedAction(result: CoreActionResult) {
        assertTrue("Expected CoreActionResult.Unavailable, got $result", result is CoreActionResult.Unavailable)
        val unavailable = result as CoreActionResult.Unavailable
        assertEquals(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON, unavailable.reason)
    }
}
