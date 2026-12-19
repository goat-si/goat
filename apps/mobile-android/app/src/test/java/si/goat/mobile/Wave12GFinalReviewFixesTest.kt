package si.goat.mobile

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import si.goat.mobile.core.ForceStopOutcome
import si.goat.mobile.core.ForceStopResult
import si.goat.mobile.features.agentawareness.*
import si.goat.mobile.features.cloudprojects.*

@OptIn(ExperimentalCoroutinesApi::class)
class Wave12GFinalReviewFixesTest {
    @Before fun setup() = Dispatchers.setMain(UnconfinedTestDispatcher())
    @After fun teardown() = Dispatchers.resetMain()

    /** apps/mobile/src/features/sharing/IncomingShareProvider.tsx:155 and incoming-share-inbox.ts:32-45. */
    @Test fun newShareBypassesDismissedDraftStillInInbox() {
        val a = IncomingShareDraft("a", 1, "first", emptyList(), emptyList())
        val b = a.copy(id = "b", createdAtMs = 2)
        var inbox = listOf(a)
        val vm = CloudAndProjectsViewModel(object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
            override suspend fun pendingShares(ingestNative: Boolean) = Result.success(inbox)
        })
        val routed = mutableListOf<IncomingShareDraft>()
        vm.loadShares()
        vm.handOffShare(false) { routed += it }
        inbox = listOf(a, b)
        vm.loadShares()
        vm.handOffShare(false) { routed += it }
        vm.handOffShare(false) { fail("Duplicate handoff") }
        assertEquals(listOf(a, b), routed)
        assertEquals(listOf(b, a), vm.uiState.value.shares)
    }

    private val signedIn = CloudAccountSnapshot(CloudAccountStatus.SIGNED_IN, CloudAccount("one", null, emptyList()))

    /** apps/mobile/src/features/connection/MobileAccountSignInCard.tsx:388-411,498-506,567-573. */
    @Test fun lateSignInCannotUndoSignOut() {
        val gate = CompletableDeferred<Result<CloudAccountSnapshot>>()
        val vm = CloudAndProjectsViewModel(object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
            override suspend fun signIn() = gate.await()
        })
        vm.signIn()
        vm.signOut()
        gate.complete(Result.success(signedIn))
        assertEquals(CloudAccountSnapshot(), vm.uiState.value.account)
    }

    @Test fun slowRefreshCannotOverrideOpeningBrowser() {
        val refresh = CompletableDeferred<Result<CloudAccountSnapshot>>()
        val browser = CompletableDeferred<Result<CloudAccountSnapshot>>()
        val vm = CloudAndProjectsViewModel(object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
            override suspend fun refreshAccount() = refresh.await()
            override suspend fun signIn() = browser.await()
        })
        vm.refreshAccount()
        vm.signIn()
        refresh.complete(Result.success(CloudAccountSnapshot()))
        assertEquals(CloudAccountStatus.SIGNING_IN, vm.uiState.value.account.status)
        browser.complete(Result.success(signedIn))
        assertEquals(signedIn, vm.uiState.value.account)
    }

    @Test fun approvalSupersedesSignInAndIsSupersededBySignOut() {
        val browser = CompletableDeferred<Result<CloudAccountSnapshot>>()
        val approval = CompletableDeferred<Result<CloudAccountSnapshot>>()
        val vm = CloudAndProjectsViewModel(object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
            override suspend fun signIn() = browser.await()
            override suspend fun requestMachineApproval(nodeId: String) = approval.await()
        })
        vm.signIn()
        vm.requestMachineApproval("desktop")
        browser.complete(Result.success(signedIn))
        assertEquals("desktop", vm.uiState.value.account.busyMachineId)
        vm.signOut()
        approval.complete(Result.success(signedIn))
        assertEquals(CloudAccountSnapshot(), vm.uiState.value.account)
    }

    @Test fun lateSignOutFailureCannotUndoApproval() {
        val gate = CompletableDeferred<Result<Unit>>()
        val vm = CloudAndProjectsViewModel(object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
            override suspend fun signOut() = gate.await()
            override suspend fun requestMachineApproval(nodeId: String) = Result.success(signedIn)
        })
        vm.signOut()
        vm.requestMachineApproval("desktop")
        gate.complete(Result.failure(IllegalStateException("late")))
        assertEquals(signedIn, vm.uiState.value.account)
    }

    @Test fun thrownBrowserExceptionEnablesRetry() {
        val vm = CloudAndProjectsViewModel(object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
            override suspend fun signIn(): Result<CloudAccountSnapshot> = throw IllegalStateException()
        })
        vm.signIn()
        assertEquals(CloudAccountStatus.SIGNED_OUT, vm.uiState.value.account.status)
        assertEquals("Sign-in could not be completed.", vm.uiState.value.account.error)
    }

    /** apps/mobile/src/features/connection/MobileAccountSignInCard.tsx:298-303,545-564. */
    @Test fun cancellationReleasesBusyAccountStateWithoutShowingAnError() {
        val vm = CloudAndProjectsViewModel(object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
            override suspend fun signIn(): Result<CloudAccountSnapshot> = throw CancellationException()
            override suspend fun requestMachineApproval(nodeId: String) =
                Result.failure<CloudAccountSnapshot>(CancellationException())
        })
        vm.signIn()
        assertEquals(CloudAccountSnapshot(), vm.uiState.value.account)
        vm.requestMachineApproval("desktop")
        assertEquals(CloudAccountSnapshot(), vm.uiState.value.account)
    }

    /** apps/mobile/src/features/cloud/mobileOAuth.ts:125-141 and connection/MobileAccountSignInCard.tsx:550-559. */
    @Test fun allAccountErrorsRedactBearerAndJwtAndUseAuthFallback() {
        var failure = IllegalStateException("Bearer example-token and eyJtest.payload.signature")
        val vm = CloudAndProjectsViewModel(object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
            override suspend fun refreshAccount() = Result.failure<CloudAccountSnapshot>(failure)
            override suspend fun signOut() = Result.failure<Unit>(failure)
            override suspend fun requestMachineApproval(nodeId: String) = Result.failure<CloudAccountSnapshot>(failure)
        })
        fun errors(): List<String?> {
            vm.refreshAccount()
            val refresh = vm.uiState.value.account.error
            vm.signOut()
            val signOut = vm.uiState.value.account.error
            vm.requestMachineApproval("desktop")
            assertNull(vm.uiState.value.account.busyMachineId)
            return listOf(refresh, signOut, vm.uiState.value.account.error)
        }
        assertEquals(List(3) { "Bearer [redacted] and [redacted-jwt]" }, errors())
        failure = IllegalStateException("  ")
        assertEquals(List(3) { "Sign-in could not be completed." }, errors())
    }

    private val tasks = listOf(BackgroundTask("cmd", "command", "command", null))
    private val stuck = RunStopState("run", true, true)

    private fun agent(stop: suspend () -> Result<Unit>) = AgentAwarenessViewModel(
        object : AgentAwarenessRepository by PreviewAgentAwarenessRepository() {
            override suspend fun interruptThread(threadId: String) = stop()
            override suspend fun forceStop(runId: String) =
                stop().map { ForceStopResult(ForceStopOutcome.STOPPED) }
        }, "parent",
    ).apply { updateRoster(emptyList(), emptyList(), tasks, null, false) }

    /** packages/client-runtime/src/state/threadSubagents.ts:36-42. */
    @Test fun rolledBackRunDoesNotHideBackgroundStop() {
        val vm = agent { Result.success(Unit) }
        vm.updateRoster(listOf(TurnRun("old", 1, 0, active = true, rolledBack = true)), emptyList(), tasks, null, false)
        assertEquals("Running a command", vm.uiState.value.statusLabel)
        assertEquals(CapsuleStopKind.BACKGROUND_STOP, vm.uiState.value.stopAction?.kind)
    }

    /** apps/mobile/src/features/threads/use-composer-command-menu.ts:230-287,668. */
    @Test fun whitespaceBeforeSlashExcludesStartOnlyCommands() {
        val vm = AgentAwarenessViewModel(PreviewAgentAwarenessRepository(), "parent", SlashCommandContext(true, offersFork = true))
        fun titles(text: String): List<String> {
            vm.onDraftChanged(text, text.length)
            return vm.uiState.value.sections.flatMap { it.rows }.map { it.title }
        }
        assertTrue("/fork" in titles("/"))
        val indented = titles(" /")
        assertTrue("/model" in indented)
        assertFalse("/fork" in indented)
    }

    /** apps/mobile/src/features/threads/ThreadDetailScreen.tsx:608-622,735-756. */
    @Test fun duplicateStopIsIgnoredAndCancellationIsSilent() {
        var calls = 0
        val gate = CompletableDeferred<Result<Unit>>()
        val vm = agent { calls++; gate.await() }
        vm.stopBackgroundWork()
        vm.stopBackgroundWork()
        gate.complete(Result.failure(CancellationException("interrupted")))
        assertEquals(1, calls)
        assertFalse(vm.uiState.value.stopping)
        assertNull(vm.uiState.value.stopMessage)
        assertTrue(vm.uiState.value.stopAction!!.enabled)
    }

    /** apps/mobile/src/features/threads/floating-working-status.ts:309-331. */
    @Test fun interruptedTargetsAreNeitherStoppedNorReportedAsFailures() {
        val vm = AgentAwarenessViewModel(object : AgentAwarenessRepository by PreviewAgentAwarenessRepository() {
            override suspend fun interruptThread(threadId: String) = when (threadId) {
                "a" -> Result.failure(CancellationException("interrupted"))
                "b" -> Result.failure(IllegalStateException("offline"))
                else -> Result.success(Unit)
            }
        }, "parent")
        val children = listOf("a", "b").map { BackgroundTask(it, it, "subagent", it) }
        vm.updateRoster(emptyList(), emptyList(), children, null, false)
        vm.stopBackgroundWork()
        assertEquals("Stopped 1 of 3; could not stop b: offline", vm.uiState.value.stopMessage)
    }

    @Test fun noStopCommandsWhenOperateIsDenied() {
        var calls = 0
        val vm = agent { calls++; Result.success(Unit) }
        vm.updateRoster(emptyList(), emptyList(), tasks, null, false, canOperate = false)
        vm.stopBackgroundWork()
        vm.updateRoster(emptyList(), emptyList(), tasks, stuck, false, canOperate = false)
        vm.requestForceStop()
        vm.confirmForceStop()
        assertEquals(0, calls)
        assertFalse(vm.uiState.value.stopAction!!.enabled)
    }

    @Test fun missingStopSummaryHasRetryCopy() {
        val vm = agent { Result.failure(IllegalStateException()) }
        vm.stopBackgroundWork()
        assertEquals(AgentAlert("Could not stop background work", "Try again."), vm.uiState.value.stopAlert)
        assertFalse(vm.uiState.value.stopping)
    }

    @Test fun thrownStopAndForceStopFailuresReleaseBothGuards() {
        val vm = agent { throw IllegalStateException("offline") }
        vm.stopBackgroundWork()
        assertFalse(vm.uiState.value.stopping)
        assertEquals("offline", vm.uiState.value.stopMessage)
        vm.updateRoster(emptyList(), emptyList(), tasks, stuck, false)
        vm.requestForceStop()
        vm.confirmForceStop()
        assertTrue(vm.uiState.value.stopAction!!.enabled)
        assertEquals("Could not force stop the agent", vm.uiState.value.stopMessage)
    }

    @Test fun thrownCancellationClearsBothStopsSilently() {
        val vm = agent { throw CancellationException("interrupted") }
        vm.stopBackgroundWork()
        assertFalse(vm.uiState.value.stopping)
        assertNull(vm.uiState.value.stopMessage)
        vm.updateRoster(emptyList(), emptyList(), tasks, stuck, false)
        vm.requestForceStop()
        vm.confirmForceStop()
        assertTrue(vm.uiState.value.stopAction!!.enabled)
        assertNull(vm.uiState.value.stopMessage)
    }
}
