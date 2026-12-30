package si.goat.mobile.ui.features.threads

import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import kotlinx.coroutines.ExperimentalCoroutinesApi
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.threads.ThreadsTerminalSummary
import si.goat.mobile.features.threads.list.OfflineHubBannerEnvironment
import si.goat.mobile.features.threads.list.OfflineHubRecoveryKind
import si.goat.mobile.features.threads.list.TerminalRosterStatus
import si.goat.mobile.features.threads.list.TerminalRowBadge
import si.goat.mobile.features.threads.list.TerminalStatusFilter
import si.goat.mobile.features.threads.list.countTerminalsByStatus
import si.goat.mobile.features.threads.list.evaluateOfflineHubRecovery
import si.goat.mobile.features.threads.list.filterTerminalsByStatus
import si.goat.mobile.features.threads.list.isSleepProneMachine
import si.goat.mobile.features.threads.list.machineTransportId
import si.goat.mobile.features.threads.list.remoteMachineKey
import si.goat.mobile.features.threads.list.terminalBasename
import si.goat.mobile.features.threads.list.terminalMatchesMachine
import si.goat.mobile.features.threads.list.terminalRowDetail
import si.goat.mobile.features.threads.list.terminalRowHeadline
import si.goat.mobile.features.threads.list.terminalRowStatusBadge

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [35])
class ThreadsTerminalRosterAndEmptyStateTest {
    @Test
    fun terminalClassificationCountsFilterBadgesAndBasenamesFollowRn() {
        val sessions = listOf(
            ThreadsTerminalSummary(
                sessionId = "t-run",
                environmentId = "host-mac-lan",
                threadId = "thread-m3b",
                title = "zsh",
                cwd = "/Users/jun/Developer/goat/",
                status = TerminalStatus.RUNNING,
                hasRunningSubprocess = true,
            ),
            ThreadsTerminalSummary(
                sessionId = "t-ready",
                environmentId = "host-mac-lan",
                threadId = "thread-m3b",
                title = "zsh",
                cwd = "C:\\work\\goat-win\\",
                status = TerminalStatus.RUNNING,
                hasRunningSubprocess = false,
            ),
            ThreadsTerminalSummary(
                sessionId = "t-needs",
                environmentId = "host-cc03-ts",
                threadId = "thread-pen-relay",
                title = "ssh",
                cwd = "/srv/goat/nightly",
                status = TerminalStatus.RUNNING,
                needsYou = true,
                programState = "blocked",
                programStateTitle = "Approve deploy",
                programStateMessage = "Waiting for confirmation",
            ),
            ThreadsTerminalSummary(
                sessionId = "t-exited",
                environmentId = "host-cloud-pen",
                threadId = "thread-fleet-sync",
                title = "release",
                cwd = "/opt/goat/docs",
                status = TerminalStatus.EXITED,
            ),
            ThreadsTerminalSummary(
                sessionId = "t-err",
                environmentId = "host-cc03-ts",
                threadId = "thread-pen-relay",
                title = "relay",
                cwd = "/tmp/foo\\bar",
                status = TerminalStatus.ERROR,
            ),
        )

        val counts = countTerminalsByStatus(sessions)
        assertEquals(5, counts.all)
        assertEquals(1, counts.needsYou)
        assertEquals(2, counts.running)
        assertEquals(2, counts.exited)

        assertEquals(5, filterTerminalsByStatus(sessions, TerminalStatusFilter.ALL).size)
        assertEquals(listOf("t-needs"), filterTerminalsByStatus(sessions, TerminalStatusFilter.NEEDS_YOU).map { it.sessionId })
        assertEquals(listOf("t-run", "t-ready"), filterTerminalsByStatus(sessions, TerminalStatusFilter.RUNNING).map { it.sessionId })
        assertEquals(listOf("t-exited", "t-err"), filterTerminalsByStatus(sessions, TerminalStatusFilter.EXITED).map { it.sessionId })

        assertEquals(TerminalRowBadge(TerminalRosterStatus.RUNNING, "Running"), terminalRowStatusBadge(sessions[0]))
        assertEquals(TerminalRowBadge(TerminalRosterStatus.RUNNING, "Ready"), terminalRowStatusBadge(sessions[1]))
        assertEquals(TerminalRowBadge(TerminalRosterStatus.NEEDS_YOU, "Needs you"), terminalRowStatusBadge(sessions[2]))
        assertEquals(TerminalRowBadge(TerminalRosterStatus.EXITED, "Exited"), terminalRowStatusBadge(sessions[3]))
        assertEquals(TerminalRowBadge(TerminalRosterStatus.EXITED, "Error"), terminalRowStatusBadge(sessions[4]))

        assertEquals("goat", terminalBasename("/Users/jun/Developer/goat/"))
        assertEquals("/", terminalBasename("/"))
        assertEquals("goat-win", terminalBasename("C:\\work\\goat-win\\"))
        assertEquals("dir", terminalBasename("\\\\server\\share\\dir"))
        assertEquals("foo\\bar", terminalBasename("/tmp/foo\\bar"))

        val threadTitles = mapOf("thread-m3b" to "M3-B Android MVP")
        assertEquals("Approve deploy", terminalRowHeadline(sessions[2], threadTitles))
        assertEquals("M3-B Android MVP", terminalRowHeadline(sessions[0], threadTitles))
        assertEquals("Thread", terminalRowHeadline(sessions[3], threadTitles))
        assertEquals("nightly · Waiting for confirmation", terminalRowDetail(sessions[2]))
        assertEquals("goat", terminalRowDetail(sessions[0]))
    }

    @Test
    fun terminalMachineMatchingMatchesRnRemoteKeysStrictly() {
        val envId = "host-mac-lan"
        val nodeKey = remoteMachineKey(envId, "node-linux-01")
        val otherNodeKey = remoteMachineKey(envId, "node-linux-02")
        val remoteThread = "goat2-remote:node-linux-01:thr-42"

        assertEquals(envId, machineTransportId(envId))
        assertEquals(envId, machineTransportId(nodeKey))

        // Null selection matches both local and relayed terminals.
        assertTrue(terminalMatchesMachine(null, envId, "thread-m3b"))
        assertTrue(terminalMatchesMachine(null, envId, remoteThread))

        // Local machine selection matches local terminals only, never relayed terminals.
        assertTrue(terminalMatchesMachine(envId, envId, "thread-m3b"))
        assertFalse(terminalMatchesMachine(envId, envId, remoteThread))

        // Remote machine selection matches only that exact environmentId + nodeId.
        assertTrue(terminalMatchesMachine(nodeKey, envId, remoteThread))
        assertFalse(terminalMatchesMachine(otherNodeKey, envId, remoteThread))
        assertFalse(terminalMatchesMachine(nodeKey, envId, "thread-m3b"))
        assertFalse(terminalMatchesMachine(nodeKey, "other-env", remoteThread))
    }

    @Test
    fun offlineHubRecoveryBannerEvaluatesStandbyPromotionAndPhoneOfflineRules() {
        val offlineHub = OfflineHubBannerEnvironment(
            environmentId = "hub-1",
            label = "Mac Studio",
            isOnline = false,
            isEnabled = true,
            connectionState = "error",
        )
        val laptopStandby = OfflineHubBannerEnvironment(
            environmentId = "lap-1",
            label = "MacBook Pro",
            isOnline = true,
            isEnabled = true,
            connectionState = "connected",
        )
        val serverStandby = OfflineHubBannerEnvironment(
            environmentId = "srv-1",
            label = "cc-03 Linux Server",
            isOnline = true,
            isEnabled = true,
            connectionState = "connected",
        )

        // Not ready -> none.
        assertEquals(
            OfflineHubRecoveryKind.NONE,
            evaluateOfflineHubRecovery(
                catalogReady = false,
                environments = listOf(offlineHub, laptopStandby),
                preferredHubId = "hub-1",
            ).kind,
        )

        // Phone offline (all connections report offline) -> none.
        assertEquals(
            OfflineHubRecoveryKind.NONE,
            evaluateOfflineHubRecovery(
                catalogReady = true,
                environments = listOf(
                    offlineHub.copy(connectionState = "offline"),
                    laptopStandby.copy(isOnline = false, connectionState = "offline"),
                ),
                preferredHubId = "hub-1",
            ).kind,
        )

        // Hub offline with laptop + server online -> recommends server over sleep-prone laptop.
        val withStandby = evaluateOfflineHubRecovery(
            catalogReady = true,
            environments = listOf(offlineHub, laptopStandby, serverStandby),
            preferredHubId = "hub-1",
        )
        assertEquals(OfflineHubRecoveryKind.HUB_OFFLINE_STANDBY_AVAILABLE, withStandby.kind)
        assertEquals("srv-1", withStandby.recommendedStandby?.environmentId)
        assertTrue(isSleepProneMachine("MacBook Pro"))
        assertFalse(isSleepProneMachine("Mac Studio"))

        // Hub offline with no online alternatives -> HUB_OFFLINE_NO_STANDBY.
        val noStandby = evaluateOfflineHubRecovery(
            catalogReady = true,
            environments = listOf(offlineHub),
            preferredHubId = "hub-1",
        )
        assertEquals(OfflineHubRecoveryKind.HUB_OFFLINE_NO_STANDBY, noStandby.kind)
        assertNull(noStandby.recommendedStandby)

        // Active failover -> FAILED_OVER_TO_STANDBY.
        val failover = evaluateOfflineHubRecovery(
            catalogReady = true,
            environments = listOf(offlineHub, serverStandby),
            preferredHubId = "hub-1",
            activeHubId = "srv-1",
            failedOver = true,
        )
        assertEquals(OfflineHubRecoveryKind.FAILED_OVER_TO_STANDBY, failover.kind)
        assertEquals("srv-1", failover.activeStandby?.environmentId)
    }
}
