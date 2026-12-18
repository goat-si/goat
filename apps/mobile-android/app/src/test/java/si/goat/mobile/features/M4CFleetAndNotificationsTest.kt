package si.goat.mobile.features

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.fleetcontrol.FleetAgentStatus
import si.goat.mobile.features.fleetcontrol.FleetControlViewModel
import si.goat.mobile.features.fleetcontrol.FleetRoutineStatus
import si.goat.mobile.features.fleetcontrol.PreviewFleetControlService
import si.goat.mobile.features.notifications.NotificationDeepLinkResolver
import si.goat.mobile.features.notifications.NotificationDeepLinkTarget
import si.goat.mobile.features.notifications.NotificationsFilterOption
import si.goat.mobile.features.notifications.NotificationsViewModel
import si.goat.mobile.features.notifications.PreviewNotificationsService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CRoute
import si.goat.mobile.features.settings.M4CRouteRegistry

@OptIn(ExperimentalCoroutinesApi::class)
class M4CFleetAndNotificationsTest {

    @Test
    fun fleetControlSupportsOnlyMyAgentsFilterPauseResumeAndRoutineTriggerGuards() =
        runTest(UnconfinedTestDispatcher()) {
            val service = PreviewFleetControlService()
            val vm = FleetControlViewModel(service = service, scope = backgroundScope)

            vm.load()
            assertEquals(4, vm.uiState.value.filteredAgents.size)
            assertEquals(3, vm.uiState.value.filteredRoutines.size)

            vm.toggleOnlyMyAgents()
            assertTrue(vm.uiState.value.onlyMyAgents)
            assertEquals(listOf("bot-goat-lead", "bot-ci-sweeper"), vm.uiState.value.filteredAgents.map { it.id })
            assertEquals(listOf("rtn-ci-digest", "rtn-stale-pr"), vm.uiState.value.filteredRoutines.map { it.id })

            vm.toggleAgentPaused("bot-goat-lead")
            assertEquals(
                FleetAgentStatus.PAUSED,
                vm.uiState.value.snapshot?.agents?.firstOrNull { it.id == "bot-goat-lead" }?.status,
            )
            vm.toggleAgentPaused("bot-goat-lead")
            assertEquals(
                FleetAgentStatus.RUNNING,
                vm.uiState.value.snapshot?.agents?.firstOrNull { it.id == "bot-goat-lead" }?.status,
            )

            vm.toggleRoutinePaused("rtn-ci-digest")
            assertEquals(
                FleetRoutineStatus.PAUSED,
                vm.uiState.value.snapshot?.routines?.firstOrNull { it.id == "rtn-ci-digest" }?.status,
            )
            vm.triggerRoutineNow("rtn-ci-digest")
            assertTrue(vm.uiState.value.actionErrorMessage?.contains("Resume") == true)

            vm.toggleRoutinePaused("rtn-ci-digest")
            assertEquals(
                FleetRoutineStatus.ACTIVE,
                vm.uiState.value.snapshot?.routines?.firstOrNull { it.id == "rtn-ci-digest" }?.status,
            )
            vm.triggerRoutineNow("rtn-ci-digest")
            assertNull(vm.uiState.value.actionErrorMessage)
            assertEquals(
                "Triggered manually · Running",
                vm.uiState.value.snapshot?.routines?.firstOrNull { it.id == "rtn-ci-digest" }?.lastOutcomeLabel,
            )

            vm.resetFilters()
            assertFalse(vm.uiState.value.onlyMyAgents)
            assertEquals(4, vm.uiState.value.filteredAgents.size)
        }

    @Test
    fun notificationsSupportsReadUnreadMuteUnmuteAndDeepLinkResolution() =
        runTest(UnconfinedTestDispatcher()) {
            val service = PreviewNotificationsService()
            val vm = NotificationsViewModel(service = service, scope = backgroundScope)

            vm.load()
            assertEquals(2, vm.uiState.value.snapshot?.unreadCount)
            assertEquals(1, vm.uiState.value.snapshot?.mutedCount)
            assertEquals(3, vm.uiState.value.filteredItems.size)

            vm.toggleRead("notif-mention-1")
            assertEquals(1, vm.uiState.value.snapshot?.unreadCount)
            vm.toggleRead("notif-mention-1")
            assertEquals(2, vm.uiState.value.snapshot?.unreadCount)

            vm.toggleMuted("notif-mention-1")
            assertEquals(2, vm.uiState.value.snapshot?.mutedCount)
            assertFalse(vm.uiState.value.filteredItems.any { it.id == "notif-mention-1" })

            vm.selectFilter(NotificationsFilterOption.MUTED)
            assertTrue(vm.uiState.value.filteredItems.any { it.id == "notif-mention-1" })
            vm.toggleMuted("notif-mention-1")
            assertEquals(1, vm.uiState.value.snapshot?.mutedCount)

            vm.selectFilter(NotificationsFilterOption.ALL)
            var callbackTarget: NotificationDeepLinkTarget? = null
            vm.openNotification("notif-approval-1") { callbackTarget = it }
            assertEquals(
                NotificationDeepLinkTarget.Approval(decisionId = "dec_6447", threadId = "thr_release_6447"),
                callbackTarget,
            )
            assertEquals(callbackTarget, vm.uiState.value.lastResolvedTarget)
            assertEquals(
                true,
                vm.uiState.value.snapshot?.items?.firstOrNull { it.id == "notif-approval-1" }?.isRead,
            )

            vm.markAllRead()
            assertEquals(0, vm.uiState.value.snapshot?.unreadCount)
        }

    @Test
    fun notificationDeepLinkResolverRejectsUnsafeOrMalformedUrisFailClosed() {
        assertEquals(
            M4CResult.Success(NotificationDeepLinkTarget.Thread("thr_123")),
            NotificationDeepLinkResolver.resolve("goat2://thread/thr_123"),
        )
        assertEquals(
            M4CResult.Success(NotificationDeepLinkTarget.PullRequest("pr-6447")),
            NotificationDeepLinkResolver.resolve("goat2-native://pr/pr-6447"),
        )
        assertEquals(
            M4CResult.Success(NotificationDeepLinkTarget.FleetBot("bot_1")),
            NotificationDeepLinkResolver.resolve("goat2-native-dev://fleet/bot_1"),
        )

        val maliciousUris = listOf(
            "https://evil.example/thread/thr_1",
            "javascript:alert(1)",
            "goat2://thread/../secrets",
            "goat2://thread/thr_123/%2e%2e/admin",
            "goat2://thread/thr_123/..%2fadmin",
            "goat2://thread/thr_123/%252e%252e/admin",
            "goat2://thread/thr_123/extra/arbitrary",
            "goat2://user:pass@approval/dec_1:8080?thread=thr_1&thread=evil#frag",
            "goat2://thread/thr_1?extra=1",
            "goat2://thread/thr_тест",
            "goat2://approval/dec_1",
            "goat2://unknown/abc",
            "goat2://thread/",
        )
        for (uri in maliciousUris) {
            val res = NotificationDeepLinkResolver.resolve(uri)
            assertTrue("Expected unsafe URI '$uri' to fail closed", res is M4CResult.Failure)
        }
    }

    @Test
    fun openNotificationFailsClosedWhenMarkReadFails() = runTest(UnconfinedTestDispatcher()) {
        val service = PreviewNotificationsService()
        val vm = NotificationsViewModel(service = service, scope = backgroundScope)
        vm.load()

        service.forcedError = si.goat.mobile.features.settings.M4CServiceError.CutoverBlocked("Keychain cutover pending")
        var callbackInvoked = false
        vm.openNotification("notif-approval-1") { callbackInvoked = true }
        assertFalse(callbackInvoked)
        assertNull(vm.uiState.value.lastResolvedTarget)
        assertNotNull(vm.uiState.value.actionErrorMessage)
    }

    @Test
    fun routeRegistryResolvesAllFiveSurfacesAndRejectsUnknownOrSmuggledRoutes() {
        assertEquals(5, M4CRouteRegistry.allRoutes.size)
        assertEquals(M4CRoute.SETTINGS, M4CRouteRegistry.resolve("goat2://settings"))
        assertEquals(M4CRoute.MACHINES, M4CRouteRegistry.resolve("goat2-native://machines"))
        assertEquals(M4CRoute.FLEET_CONTROL, M4CRouteRegistry.resolve("goat2://fleet"))
        assertEquals(M4CRoute.NOTIFICATIONS, M4CRouteRegistry.resolve("goat2://notifications"))
        assertEquals(M4CRoute.DIAGNOSTICS, M4CRouteRegistry.resolve("goat2://diagnostics"))
        assertEquals(M4CRoute.FLEET_CONTROL, M4CRouteRegistry.resolve("/m4c/fleet"))
        assertNull(M4CRouteRegistry.resolve("https://goat.si/settings"))
        assertNull(M4CRouteRegistry.resolve("goat2://gitwrite"))
        assertNull(M4CRouteRegistry.resolve("goat2://user:pass@settings/../../../etc/passwd"))
        assertNull(M4CRouteRegistry.resolve("goat2://settings:8080?x=1#frag"))
        assertNull(M4CRouteRegistry.resolve("/m4c/settings/extra"))
        assertNotNull(M4CRouteRegistry.resolve("goat2://diagnostics"))
    }
}
