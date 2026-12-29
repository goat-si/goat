package si.goat.mobile

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.platform.ViewRootForTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.ffi.RustTurnThreadItemInput
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.SubagentCallPayload
import si.goat.mobile.features.threads.SubagentRunStatus
import si.goat.mobile.features.threads.ThreadChildKind
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.agents.SubagentStatus
import si.goat.mobile.features.threads.agents.ThreadAgentsSheetContent
import si.goat.mobile.features.threads.agents.deriveAgentsCapsulePill
import si.goat.mobile.features.threads.agents.projectThreadAgentsSheetSections
import si.goat.mobile.features.threads.detail.CrossThreadCall
import si.goat.mobile.features.threads.detail.TurnThreadCardTarget
import si.goat.mobile.features.threads.detail.TurnThreadCardVia
import si.goat.mobile.features.threads.detail.deriveThreadSubagentPill
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.navigation.GoatThreadRef

/** Which subagents a turn owns, across queued runs, pages and remote machines. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta20SubagentRnParityTest {

    // ---- 5. C-Gate R1 Regressions (P1-1, P1-2, P1-3, P2-1, P3-1) ----

    @Test
    fun cGateR1KeySwitchCoalescingQueuedRunsPaginatedOrderTitlePreservationAndUnplacedRemoteTargets() {
        val parentRef = GoatThreadRef("env-hub", "thr_root")
        val hosts = listOf(
            HostConnectionSummary("env-hub", "Hub Mac", ConnectionRouteKind.DIRECT_LAN, "local", isActive = true, isOnline = true),
            HostConnectionSummary("env-linux", "Linux Box", ConnectionRouteKind.PEN_RELAY, "pen", isActive = false, isOnline = true),
        )

        // P1-1 + P1-3 + P2-1:
        // (a) sa-switch arrives first as RUNNING with childThreadId=null, then COMPLETED with childThreadId="thr_sub_1"
        //     -> MUST coalesce into 1 entry ("1 done"), never duplicate or crash ThreadAgentsSheetContent LazyColumn!
        // (b) Workspace card for thr_sub_1 has blank title and later updatedEpochMs=9_000L
        //     -> MUST keep real turn title "Inspect the demo" (never clobber with "Subagent") and merge updatedAtMs=9_000L!
        // (c) Persisted unplaced remote task.create target (nodeId=null, host=null) in current run-2 matches remote card!
        val blankTitleCard = sampleThread(
            id = HostScopedThreadId.format("env-hub", "thr_sub_1"),
            envId = "env-hub",
            title = "   ",
            updated = 9_000L,
        )
        val finishedRemoteTaskCard = sampleThread(
            id = HostScopedThreadId.format("env-linux", "thr_remote_persisted"),
            envId = "env-linux",
            envName = "Linux Box",
            title = "Persisted Remote Audit",
            isRunning = false,
            updated = 8_500L,
        )
        val ws = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected("env-hub", "Hub Mac", "Direct LAN"),
            activeEnvironmentName = "Hub Mac",
            accountInitial = "J",
            needsYouCount = 0,
            bots = emptyList(),
            threads = listOf(blankTitleCard, finishedRemoteTaskCard),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = hosts,
        )
        val meta = mapOf(
            blankTitleCard.id to ThreadListItemMetadata(
                threadId = blankTitleCard.id,
                environmentId = "env-hub",
                isSubagent = true,
                directParentThreadId = "thr_root",
                status = ThreadListStatus.READY,
            ),
            finishedRemoteTaskCard.id to ThreadListItemMetadata(
                threadId = finishedRemoteTaskCard.id,
                environmentId = "env-linux",
                launchedByThreadId = "thr_root",
                launchedByEnvironmentId = "env-hub",
                launchedByKind = "launch",
                launchedByVia = "delegate_task",
                isRemoteDelegatedChild = true,
                remoteMachineName = "Linux Box",
                status = ThreadListStatus.READY,
            ),
        )
        // P1-2: Paginated items have older item-only run-1 (t=1000) + newer boundary run-2 (t=8000) +
        // queued unstarted boundary run-3 (startedAtEpochMs=null, no items)!
        val snapshot = ThreadDetailSnapshot(
            threadId = HostScopedThreadId.format("env-hub", "thr_root"),
            title = "Coordinator",
            environmentName = "Hub Mac",
            modelLabel = "gpt-6",
            isStreaming = false,
            runBoundaries = listOf(
                ThreadRunBoundary("run-2", startedAtEpochMs = 8_000L, finishedAtEpochMs = 9_000L),
                ThreadRunBoundary("run-3-queued", startedAtEpochMs = null, finishedAtEpochMs = null),
            ),
            items = listOf(
                // run-2: key-switched subagent + unplaced remote task.create card target
                ThreadFeedItem(
                    id = "task-unplaced", kind = ThreadMessageKind.TOOL, authorLabel = "task.create", body = "",
                    timestampLabel = "now", runId = "run-2", createdAtEpochMs = 8_300L,
                    crossThreadCall = CrossThreadCall(RustTurnThreadItemInput(itemId = "call", itemType = "dynamic_tool", outputOmitted = false), listOf(
                        TurnThreadCardTarget(
                            threadId = "thr_remote_persisted",
                            title = "Persisted Remote Audit",
                            via = TurnThreadCardVia.LAUNCH,
                            childKind = ThreadChildKind.SUBAGENT,
                            host = null,
                            nodeId = null,
                        ),
                    )),
                ),
                ThreadFeedItem(
                    id = "s2-done", kind = ThreadMessageKind.SUBAGENT, authorLabel = "Inspect the demo", body = "",
                    timestampLabel = "now", runId = "run-2", createdAtEpochMs = 8_600L,
                    subagent = SubagentCallPayload(
                        subagentId = "sa-switch",
                        title = "Inspect the demo",
                        status = SubagentRunStatus.COMPLETED,
                        startedAtEpochMs = 8_100L,
                        completedAtEpochMs = 8_600L,
                        childThreadId = "thr_sub_1",
                    ),
                ),
                ThreadFeedItem(
                    id = "s2-start", kind = ThreadMessageKind.SUBAGENT, authorLabel = "Inspect the demo", body = "",
                    timestampLabel = "now", runId = "run-2", createdAtEpochMs = 8_100L,
                    subagent = SubagentCallPayload(
                        subagentId = "sa-switch",
                        title = "Inspect the demo",
                        status = SubagentRunStatus.RUNNING,
                        startedAtEpochMs = 8_100L,
                        childThreadId = null,
                    ),
                ),
                // Older paginated item-only run-1 (no boundary in page) at t=1000
                ThreadFeedItem(
                    id = "s1-old", kind = ThreadMessageKind.SUBAGENT, authorLabel = "Old Paginated Agent", body = "",
                    timestampLabel = "5m", runId = "run-1", createdAtEpochMs = 1_000L,
                    subagent = SubagentCallPayload(
                        subagentId = "sa-old-page",
                        title = "Old Paginated Agent",
                        status = SubagentRunStatus.COMPLETED,
                        startedAtEpochMs = 1_000L,
                        completedAtEpochMs = 1_500L,
                    ),
                ),
            ),
        )

        val sections = projectThreadAgentsSheetSections(parentRef, snapshot, ws, meta)
        assertEquals("run-2 must have exactly 2 coalesced subagents (sa-switch + thr_remote_persisted)", 2, sections.subagents.size)
        val switched = sections.subagents.single { it.id == "sa-switch" }
        assertEquals(SubagentStatus.COMPLETED, switched.status)
        assertEquals("Inspect the demo", switched.label)
        assertEquals("thr_sub_1", switched.childThreadId)
        assertEquals(9_000L, switched.updatedAtMs)
        val remotePersisted = sections.subagents.single { it.childThreadId == "thr_remote_persisted" }
        assertEquals("run-2", remotePersisted.runId)
        assertEquals("Linux Box", remotePersisted.remoteHost)

        // Queued unstarted run-3 must NOT hide run-2's finished pill; paginated run-1 must NOT outrank run-2!
        val pill = deriveAgentsCapsulePill(sections)
        assertNotNull("Queued unstarted boundary must not hide finished run-2 pill", pill)
        assertEquals("2 done", pill!!.label)

        // Render through ThreadAgentsSheetContent (proves zero duplicate LazyColumn key crash!)
        val sheetController = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            sheetController.get().setContent {
                GoatNativeTheme(darkTheme = false) {
                    ThreadAgentsSheetContent(subagents = sections.allEntries, onClose = {})
                }
            }
            ShadowLooper.idleMainLooper()
            val root = findViewRoot(sheetController.get().window.decorView)
            assertNotNull(root)
        } finally {
            sheetController.pause().stop().destroy()
            ShadowLooper.idleMainLooper()
        }

        // P1-2 via deriveThreadSubagentPill: older item-only run-1 (t=1000) + newer agentless boundary run-2 (t=8000) -> null!
        val agentlessNewerBoundary = listOf(
            ThreadRunBoundary("run-2", startedAtEpochMs = 8_000L, finishedAtEpochMs = 9_000L),
        )
        val oldItemOnly = listOf(
            ThreadFeedItem(
                id = "s1-only", kind = ThreadMessageKind.SUBAGENT, authorLabel = "Old", body = "",
                timestampLabel = "5m", runId = "run-1", createdAtEpochMs = 1_000L,
                subagent = SubagentCallPayload("sa-old", "Old", SubagentRunStatus.COMPLETED, startedAtEpochMs = 1_000L, completedAtEpochMs = 1_500L),
            ),
        )
        assertNull(
            "Newer agentless boundary run-2 (t=8000) must supersede older item-only run-1 (t=1000)",
            deriveThreadSubagentPill(oldItemOnly, runBoundaries = agentlessNewerBoundary, isStreaming = false),
        )

        // P3-1: Organized/detached cross-machine task.create child remains listable in Threads List (RN threadListV2.ts:380)
        val organizedRemoteTask = sampleThread("thr_org_remote", envId = "peer-1", updated = 600)
        val orgMeta = mapOf(
            organizedRemoteTask.id to ThreadListItemMetadata(
                threadId = organizedRemoteTask.id,
                environmentId = "peer-1",
                launchedByKind = "launch",
                launchedByVia = "delegate_task",
                rawLaunchedByThreadId = "thr_root",
                rawLaunchedByEnvironmentId = "env-hub",
                launchedByDetached = true,
                isRemoteDelegatedChild = false,
            ),
        )
        val orgPartition = buildThreadListV2Partition(
            ThreadListV2Input(threads = listOf(organizedRemoteTask), metadataByThreadId = orgMeta),
        )
        assertTrue(
            "Organized/detached remote task.create child must stay visible matching RN",
            orgPartition.visibleThreads.any { it.id == organizedRemoteTask.id },
        )
    }

    private fun findViewRoot(view: android.view.View): ViewRootForTest? {
        if (view is ViewRootForTest) return view
        if (view is android.view.ViewGroup) {
            for (i in 0 until view.childCount) {
                findViewRoot(view.getChildAt(i))?.let { return it }
            }
        }
        return null
    }

    private fun sampleThread(
        id: String,
        envId: String = "env-local",
        envName: String = "Local Mac",
        title: String = "Thread $id",
        isRunning: Boolean = false,
        updated: Long = 1_000L,
    ): ThreadSummary = ThreadSummary(
        id = id,
        title = title,
        projectName = "goat",
        environmentName = envName,
        updatedRelativeLabel = "1m",
        environmentId = envId,
        isRunning = isRunning,
        updatedEpochMs = updated,
    )
}
