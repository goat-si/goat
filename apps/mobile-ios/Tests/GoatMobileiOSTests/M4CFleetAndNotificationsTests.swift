import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class M4CFleetAndNotificationsTests: XCTestCase {
    @MainActor
    func testFleetControlSupportsOnlyMyAgentsFilterPauseResumeAndRoutineTriggerGuards() async {
        let service = PreviewFleetControlService()
        let vm = FleetControlViewModel(service: service)

        await vm.load()
        XCTAssertEqual(vm.filteredAgents.count, 4)
        XCTAssertEqual(vm.filteredRoutines.count, 3)

        // "Only my agents" filter narrows both bots and scheduled routines
        vm.toggleOnlyMyAgents()
        XCTAssertTrue(vm.onlyMyAgents)
        XCTAssertEqual(vm.filteredAgents.map(\.id), ["bot-goat-lead", "bot-ci-sweeper"])
        XCTAssertEqual(vm.filteredRoutines.map(\.id), ["rtn-ci-digest", "rtn-stale-pr"])

        // Pause -> Resume reverse toggle on bot
        await vm.toggleAgentPaused(agentID: "bot-goat-lead")
        XCTAssertEqual(
            vm.snapshot?.agents.first(where: { $0.id == "bot-goat-lead" })?.status,
            .paused
        )
        await vm.toggleAgentPaused(agentID: "bot-goat-lead")
        XCTAssertEqual(
            vm.snapshot?.agents.first(where: { $0.id == "bot-goat-lead" })?.status,
            .running
        )

        // Pause routine -> manual trigger blocked fail-closed -> Resume -> manual trigger succeeds
        await vm.toggleRoutinePaused(routineID: "rtn-ci-digest")
        XCTAssertEqual(
            vm.snapshot?.routines.first(where: { $0.id == "rtn-ci-digest" })?.status,
            .paused
        )
        await vm.triggerRoutineNow(routineID: "rtn-ci-digest")
        XCTAssertNotNil(vm.actionErrorMessage)
        XCTAssertTrue(vm.actionErrorMessage?.contains("Resume") == true)

        await vm.toggleRoutinePaused(routineID: "rtn-ci-digest")
        XCTAssertEqual(
            vm.snapshot?.routines.first(where: { $0.id == "rtn-ci-digest" })?.status,
            .active
        )
        await vm.triggerRoutineNow(routineID: "rtn-ci-digest")
        XCTAssertNil(vm.actionErrorMessage)
        XCTAssertEqual(
            vm.snapshot?.routines.first(where: { $0.id == "rtn-ci-digest" })?.lastOutcomeLabel,
            "Triggered manually · Running"
        )

        vm.resetFilters()
        XCTAssertFalse(vm.onlyMyAgents)
        XCTAssertEqual(vm.filteredAgents.count, 4)
    }

    @MainActor
    func testNotificationsSupportsReadUnreadMuteUnmuteAndDeepLinkResolution() async {
        let service = PreviewNotificationsService()
        let vm = NotificationsViewModel(service: service)

        await vm.load()
        XCTAssertEqual(vm.snapshot?.unreadCount, 2)
        XCTAssertEqual(vm.snapshot?.mutedCount, 1)
        XCTAssertEqual(vm.filteredItems.count, 3)

        // Mark read <-> Mark unread reverse state
        await vm.toggleRead(id: "notif-mention-1")
        XCTAssertEqual(vm.snapshot?.unreadCount, 1)
        await vm.toggleRead(id: "notif-mention-1")
        XCTAssertEqual(vm.snapshot?.unreadCount, 2)

        // Mute <-> Unmute reverse state
        await vm.toggleMuted(id: "notif-mention-1")
        XCTAssertEqual(vm.snapshot?.mutedCount, 2)
        XCTAssertFalse(vm.filteredItems.contains(where: { $0.id == "notif-mention-1" }))

        vm.filter = .muted
        XCTAssertTrue(vm.filteredItems.contains(where: { $0.id == "notif-mention-1" }))
        await vm.toggleMuted(id: "notif-mention-1")
        XCTAssertEqual(vm.snapshot?.mutedCount, 1)

        // Opening an unread notification resolves deep link and marks read
        vm.filter = .all
        let target = await vm.openNotification(id: "notif-approval-1")
        XCTAssertEqual(
            target,
            .approval(decisionID: "dec_6447", threadID: "thr_release_6447")
        )
        XCTAssertEqual(vm.lastResolvedTarget, target)
        XCTAssertEqual(
            vm.snapshot?.items.first(where: { $0.id == "notif-approval-1" })?.isRead,
            true
        )

        // Mark all read clears remaining unread count
        await vm.markAllRead()
        XCTAssertEqual(vm.snapshot?.unreadCount, 0)
    }

    func testNotificationDeepLinkResolverRejectsUnsafeOrMalformedURIsFailClosed() {
        XCTAssertEqual(
            try? NotificationDeepLinkResolver.resolve("goat2://thread/thr_123"),
            .thread(threadID: "thr_123")
        )
        XCTAssertEqual(
            try? NotificationDeepLinkResolver.resolve("goat2-native://pr/pr-6447"),
            .pullRequest(prID: "pr-6447")
        )
        XCTAssertEqual(
            try? NotificationDeepLinkResolver.resolve("goat2-native-dev://fleet/bot_1"),
            .fleetBot(botID: "bot_1")
        )

        let maliciousURIs = [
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
            "goat2://approval/dec_1", // missing thread query param
            "goat2://unknown/abc",
            "goat2://thread/",
        ]
        for uri in maliciousURIs {
            XCTAssertThrowsError(
                try NotificationDeepLinkResolver.resolve(uri),
                "Expected unsafe URI '\(uri)' to be rejected fail-closed"
            )
        }
    }

    @MainActor
    func testOpenNotificationFailsClosedWhenMarkReadFails() async {
        let service = PreviewNotificationsService()
        let vm = NotificationsViewModel(service: service)
        await vm.load()

        service.forcedError = .cutoverBlocked(reason: "Keychain cutover pending")
        let target = await vm.openNotification(id: "notif-approval-1")
        XCTAssertNil(target)
        XCTAssertNil(vm.lastResolvedTarget)
        XCTAssertNotNil(vm.actionErrorMessage)
    }

    func testM4CRouteRegistryResolvesAllFiveSurfacesAndRejectsUnknownOrSmuggledRoutes() {
        XCTAssertEqual(M4CRouteRegistry.allRoutes.count, 5)
        XCTAssertEqual(M4CRouteRegistry.resolve(uriOrPath: "goat2://settings"), .settings)
        XCTAssertEqual(M4CRouteRegistry.resolve(uriOrPath: "goat2-native://machines"), .machines)
        XCTAssertEqual(M4CRouteRegistry.resolve(uriOrPath: "goat2://fleet"), .fleetControl)
        XCTAssertEqual(M4CRouteRegistry.resolve(uriOrPath: "goat2://notifications"), .notifications)
        XCTAssertEqual(M4CRouteRegistry.resolve(uriOrPath: "goat2://diagnostics"), .diagnostics)
        XCTAssertEqual(M4CRouteRegistry.resolve(uriOrPath: "/m4c/fleet"), .fleetControl)
        XCTAssertNil(M4CRouteRegistry.resolve(uriOrPath: "https://goat.si/settings"))
        XCTAssertNil(M4CRouteRegistry.resolve(uriOrPath: "goat2://gitwrite"))
        XCTAssertNil(M4CRouteRegistry.resolve(uriOrPath: "goat2://user:pass@settings/../../../etc/passwd"))
        XCTAssertNil(M4CRouteRegistry.resolve(uriOrPath: "goat2://settings:8080?x=1#frag"))
        XCTAssertNil(M4CRouteRegistry.resolve(uriOrPath: "/m4c/settings/extra"))
    }
}
