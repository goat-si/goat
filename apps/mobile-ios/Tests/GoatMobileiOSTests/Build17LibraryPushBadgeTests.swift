import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 17 Wave-1 Lane D+E red-first verification suite covering:
/// 1. P0 S5-02 Foreground Push Suppression (`ForegroundNotificationPolicy` / `GoatAppDelegate`)
/// 2. P0 S3-02 Multi-Host OS Badge Guard (`MultiHostBadgeCoordinator` / `GoatAppDelegate`)
/// 3. P0 S1-01 `onScreen` Presence Tracking (`OnScreenPresenceResolver` / `GoatAppRootView`)
/// 4. P1 Library Parity (Online-machine fallback for Library & PullRequests, real Bot Notes footer
///    + Notes reachability, Bot Files access, and Archived thread delete in Library).
@MainActor
final class Build17LibraryPushBadgeTests: XCTestCase {
    // MARK: - 1. P0 S5-02 Foreground Push Suppression

    func testForegroundPushSuppressionBlocksActiveThreadAndBotAndGeneralForegroundAlerts() {
        let activePresence = ForegroundPresenceSnapshot(
            isAppActive: true,
            isVisible: true,
            mode: "threads",
            activeThreadIDs: [HostScopedThreadID.format(environmentID: "env-a", threadID: "thr-42")],
            activeBotID: nil,
            activeEnvironmentID: "env-a"
        )

        // Active thread alert while in foreground must be suppressed (RN foregroundNotificationBehavior.ts:70).
        let threadPush: [AnyHashable: Any] = [
            "kind": "turn_completed",
            "environmentId": "env-a",
            "threadId": "thr-42",
        ]
        XCTAssertEqual(
            ForegroundNotificationPolicy.evaluate(
                identifier: "apns-1",
                userInfo: threadPush,
                isRemotePush: true,
                presence: activePresence
            ),
            .suppress
        )

        // Different thread while app is active in foreground must ALSO stay suppressed like RN.
        let otherThreadPush: [AnyHashable: Any] = [
            "kind": "needs_you",
            "environmentId": "env-b",
            "threadId": "thr-99",
            "requestId": "req-9",
        ]
        XCTAssertEqual(
            ForegroundNotificationPolicy.evaluate(
                identifier: "apns-2",
                userInfo: otherThreadPush,
                isRemotePush: true,
                presence: activePresence
            ),
            .suppress
        )

        // Bot reply while viewing that bot in foreground/inactive must be suppressed.
        let botPresence = ForegroundPresenceSnapshot(
            isAppActive: false,
            isVisible: true,
            mode: "bots",
            activeThreadIDs: [HostScopedThreadID.format(environmentID: "env-a", threadID: "bot-thr-1")],
            activeBotID: "main",
            activeEnvironmentID: "env-a"
        )
        let botPush: [AnyHashable: Any] = [
            "kind": "bot_reply",
            "environmentId": "env-a",
            "botId": "main",
            "threadId": "bot-thr-1",
        ]
        XCTAssertEqual(
            ForegroundNotificationPolicy.evaluate(
                identifier: "apns-3",
                userInfo: botPush,
                isRemotePush: true,
                presence: botPresence
            ),
            .suppress
        )

        // Background alert for a non-visible conversation shows banner & sound.
        let backgroundPresence = ForegroundPresenceSnapshot(
            isAppActive: false,
            isVisible: false,
            mode: "threads",
            activeThreadIDs: [],
            activeBotID: nil,
            activeEnvironmentID: nil
        )
        XCTAssertEqual(
            ForegroundNotificationPolicy.evaluate(
                identifier: "apns-4",
                userInfo: threadPush,
                isRemotePush: true,
                presence: backgroundPresence
            ),
            .showBannerAndSound
        )

        // Genuine local Settings test notification ALWAYS shows in foreground; spoofed remote push does not.
        let testUserInfo: [AnyHashable: Any] = ["kind": SettingsTestNotification.kind]
        XCTAssertEqual(
            ForegroundNotificationPolicy.evaluate(
                identifier: SettingsTestNotification.identifier,
                userInfo: testUserInfo,
                isRemotePush: false,
                presence: activePresence
            ),
            .showBannerAndSound
        )
        XCTAssertEqual(
            ForegroundNotificationPolicy.evaluate(
                identifier: SettingsTestNotification.identifier,
                userInfo: testUserInfo,
                isRemotePush: true,
                presence: activePresence
            ),
            .suppress,
            "Spoofed remote push mimicking the Settings test notification must stay suppressed in foreground"
        )

        // Silent dismiss is always suppressed regardless of app state.
        let silentDismiss: [AnyHashable: Any] = ["type": "dismiss", "threadId": "thr-42", "badgeCount": 0]
        XCTAssertEqual(
            ForegroundNotificationPolicy.evaluate(
                identifier: "apns-5",
                userInfo: silentDismiss,
                isRemotePush: true,
                presence: backgroundPresence
            ),
            .suppress
        )
    }

    // MARK: - 2. P0 S3-02 Multi-Host OS Badge Guard

    func testMultiHostBadgeGuardNeverClobbers20HostAggregateToZero() {
        let recorder = Build17BadgeRecorder()
        let coordinator = MultiHostBadgeCoordinator { count in
            recorder.record(count)
        }

        // Build 20 online hosts + 1 offline host with stale inbox items.
        var machines: [MachineSummary] = (1...20).map { idx in
            MachineSummary(
                id: "host-\(idx)",
                name: "Host \(idx)",
                transportLabel: "Direct LAN",
                status: .online,
                activeThreadCount: 1
            )
        }
        machines.append(
            MachineSummary(
                id: "host-offline",
                name: "Offline Mac",
                transportLabel: "Pen Relay",
                status: .offline,
                activeThreadCount: 1
            )
        )

        let inboxItems: [InboxDecisionItem] = [
            InboxDecisionItem(id: "ask-1", threadID: "t1", kind: .approval, title: "A1", summary: "", requiresBiometricApproval: false, machineID: "host-1"),
            InboxDecisionItem(id: "ask-2", threadID: "t2", kind: .approval, title: "A2", summary: "", requiresBiometricApproval: false, machineID: "host-2"),
            InboxDecisionItem(id: "ask-3", threadID: "t3", kind: .approval, title: "A3", summary: "", requiresBiometricApproval: false, machineID: "host-2"),
            InboxDecisionItem(id: "ask-4", threadID: "t4", kind: .approval, title: "A4", summary: "", requiresBiometricApproval: false, machineID: "host-7"),
            // Parent-routed item must not inflate badge.
            InboxDecisionItem(id: "ask-parent", threadID: "t5", kind: .approval, title: "Parent", summary: "", requiresBiometricApproval: false, machineID: "host-3", routedToParent: true),
            // Offline host item must never leak into OS badge.
            InboxDecisionItem(id: "ask-offline", threadID: "t6", kind: .approval, title: "Stale", summary: "", requiresBiometricApproval: false, machineID: "host-offline"),
        ]

        let initialTotal = coordinator.syncWorkspaceHosts(machines: machines, inboxItems: inboxItems)
        XCTAssertEqual(initialTotal, 4, "20 online hosts have 1 + 2 + 1 = 4 actionable asks; offline + parent-routed excluded")
        XCTAssertEqual(recorder.last, 4)

        // Host-1 dismisses its single notification and reports badgeCount=0.
        // Multi-host guard MUST keep aggregate at 3 (host-2: 2 + host-7: 1), NOT clobber to 0!
        let afterHost1Dismiss = coordinator.applyHostDismiss(environmentID: "host-1", reportedBadgeCount: 0)
        XCTAssertEqual(afterHost1Dismiss, 3)
        XCTAssertEqual(coordinator.currentAggregateBadgeCount, 3)
        XCTAssertEqual(recorder.last, 3)

        // Host-15 (which already had 0) sends dismiss badgeCount=0 -> aggregate stays 3.
        let afterHost15Dismiss = coordinator.applyHostDismiss(environmentID: "host-15", reportedBadgeCount: 0)
        XCTAssertEqual(afterHost15Dismiss, 3)

        // Anonymous silent dismiss with nil environmentID while 20 hosts are online MUST NOT clobber to 0.
        let anonymousResult = coordinator.applyHostDismiss(environmentID: nil, reportedBadgeCount: 0)
        XCTAssertNil(anonymousResult)
        XCTAssertEqual(coordinator.currentAggregateBadgeCount, 3)

        // Offline host dismiss reporting badgeCount=9 MUST NOT inject an offline count.
        let offlineDismiss = coordinator.applyHostDismiss(environmentID: "host-offline", reportedBadgeCount: 9)
        XCTAssertEqual(offlineDismiss, 3)

        // Remaining hosts dismiss to 0 -> aggregate cleanly drops to 0.
        XCTAssertEqual(coordinator.applyHostDismiss(environmentID: "host-2", reportedBadgeCount: 0), 1)
        XCTAssertEqual(coordinator.applyHostDismiss(environmentID: "host-7", reportedBadgeCount: 0), 0)
        XCTAssertEqual(recorder.last, 0)
    }

    func testNotificationEnvironmentIDExtractionFromUserInfoAndScopedThreadID() {
        XCTAssertEqual(
            MultiHostBadgeCoordinator.notificationEnvironmentID(from: ["environmentId": "env-mac-1"]),
            "env-mac-1"
        )
        XCTAssertEqual(
            MultiHostBadgeCoordinator.notificationEnvironmentID(from: ["data": ["machine_id": "env-linux-2"]]),
            "env-linux-2"
        )
        let scoped = HostScopedThreadID.format(environmentID: "env-mac-3", threadID: "thr-88")
        XCTAssertEqual(
            MultiHostBadgeCoordinator.notificationEnvironmentID(from: [:], fallbackThreadID: scoped),
            "env-mac-3"
        )
    }

    // MARK: - 3. P0 S1-01 onScreen Presence Tracking

    func testOnScreenPresenceTracksActiveThreadActiveBotAndSuppressesWhenHiddenOrInSettings() {
        let bots = [
            BotRosterItem(
                id: "main",
                name: "GOAT Bot",
                roleSummary: "Main",
                machineID: "env-studio",
                activityState: .idle,
                needsYou: false,
                unreadCount: 0,
                activeThreadID: "bot-session-1"
            ),
            BotRosterItem(
                id: "ops",
                name: "Ops Bot",
                roleSummary: "Ops",
                machineID: "env-linux",
                activityState: .working,
                needsYou: false,
                unreadCount: 0,
                activeThreadID: "ops-session-9"
            ),
        ]

        // 1. Viewing a specific thread -> host-scoped activeThreadIDs contains that thread.
        let threadRef = GoatThreadRef(environmentId: "env-studio", threadId: "thr-123")
        let threadResolved = OnScreenPresenceResolver.resolve(
            scenePhase: .active,
            selectedTab: .threads,
            isSettingsOpen: false,
            path: [.thread(.existing(threadRef))],
            presentations: [],
            bots: bots
        )
        XCTAssertTrue(threadResolved.presence.focused)
        XCTAssertTrue(threadResolved.presence.visible)
        XCTAssertEqual(
            threadResolved.presence.activeThreadIDs,
            [HostScopedThreadID.format(environmentID: "env-studio", threadID: "thr-123")]
        )
        XCTAssertNil(threadResolved.foregroundSnapshot.activeBotID)

        // 2. Viewing a GOAT Bot chat -> resolves bot's session thread into activeThreadIDs AND tracks activeBotID!
        let botResolved = OnScreenPresenceResolver.resolve(
            scenePhase: .active,
            selectedTab: .bots,
            isSettingsOpen: false,
            path: [.goatBot(botId: "ops", rosterEnvironmentId: "env-linux")],
            presentations: [],
            bots: bots
        )
        XCTAssertEqual(
            botResolved.presence.activeThreadIDs,
            [HostScopedThreadID.format(environmentID: "env-linux", threadID: "ops-session-9")]
        )
        XCTAssertEqual(botResolved.foregroundSnapshot.activeBotID, "ops")
        XCTAssertEqual(botResolved.foregroundSnapshot.activeEnvironmentID, "env-linux")

        // 3. Viewing main GOAT Bot (botId: nil) -> resolves first/main bot's session thread.
        let mainBotResolved = OnScreenPresenceResolver.resolve(
            scenePhase: .active,
            selectedTab: .bots,
            isSettingsOpen: false,
            path: [.goatBot(botId: nil, rosterEnvironmentId: nil)],
            presentations: [],
            bots: bots
        )
        XCTAssertEqual(
            mainBotResolved.presence.activeThreadIDs,
            [HostScopedThreadID.format(environmentID: "env-studio", threadID: "bot-session-1")]
        )
        XCTAssertEqual(mainBotResolved.foregroundSnapshot.activeBotID, "main")

        // 4. Opening Settings clears activeThreadIDs so pushes are not falsely suppressed as on-screen.
        let settingsResolved = OnScreenPresenceResolver.resolve(
            scenePhase: .active,
            selectedTab: .threads,
            isSettingsOpen: true,
            path: [.thread(.existing(threadRef))],
            presentations: [],
            bots: bots
        )
        XCTAssertEqual(settingsResolved.presence.mode, "settings")
        XCTAssertEqual(settingsResolved.presence.activeThreadIDs, [])

        // 5. Going to background clears activeThreadIDs and sets focused/visible = false.
        let bgResolved = OnScreenPresenceResolver.resolve(
            scenePhase: .background,
            selectedTab: .bots,
            isSettingsOpen: false,
            path: [.goatBot(botId: "ops", rosterEnvironmentId: "env-linux")],
            presentations: [],
            bots: bots
        )
        XCTAssertFalse(bgResolved.presence.focused)
        XCTAssertFalse(bgResolved.presence.visible)
        XCTAssertEqual(bgResolved.presence.activeThreadIDs, [])
    }

    // MARK: - 4A. P1 Online-Machine Fallback (Library & PullRequests)

    func testLibraryAndProjectsManagerOnlineMachineFallback() async {
        // LibraryTabModel: remote machine never overwrites lastMachineID, and onlineFallbackMachine picks online host.
        let store = InMemoryLibraryMachineStore()
        let model = LibraryTabModel(store: store)
        let offline = MachineSummary(id: "env-off", name: "Offline Mac", transportLabel: "Pen Relay", status: .offline, activeThreadCount: 0)
        let connecting = MachineSummary(id: "env-conn", name: "Connecting Mac", transportLabel: "Pen Relay", status: .connecting, activeThreadCount: 0)
        let online = MachineSummary(id: "env-on", name: "Online Studio", transportLabel: "Direct LAN", status: .online, activeThreadCount: 2)

        model.chooseMachine("goat2-remote:peer-1", sharedID: nil)
        XCTAssertNil(store.lastMachineID(), "Remote peer selection must never overwrite last browsable Library machine")

        XCTAssertEqual(
            model.onlineFallbackMachine(in: [offline, connecting, online], current: offline)?.id,
            "env-on"
        )
        XCTAssertEqual(
            LibraryTabModel.orderedMachines([offline, connecting, online]).map(\.id),
            ["env-on", "env-conn", "env-off"]
        )

        // ProjectsManagerViewModel: refresh must prefer online environment instead of defaulting to first offline host.
        let projectsClient = Build17StubProjectsManagerClient(environments: [
            AddProjectEnvironment(id: "env-off", label: "Offline Mac", isConnected: false, canOperate: false, canWriteSourceControl: false),
            AddProjectEnvironment(id: "env-on", label: "Online Studio", isConnected: true, canOperate: true, canWriteSourceControl: true),
        ])
        let projectsVM = ProjectsManagerViewModel(client: projectsClient)
        await projectsVM.refresh()
        XCTAssertEqual(projectsVM.selectedEnvironmentID, "env-on")
    }

    func testPullRequestOnlineEnvironmentFallbackForListAndDetail() {
        let environments = [
            PullRequestEnvironmentOption(id: "env-off", label: "Offline Mac", isConnected: false),
            PullRequestEnvironmentOption(id: "env-on", label: "Online Studio", isConnected: true),
            PullRequestEnvironmentOption(id: "env-gitlab", label: "GitLab Box", isConnected: true),
        ]
        let projects = [
            PullRequestProjectOption(
                environmentId: "env-off",
                projectId: "proj-off",
                name: "goat",
                repositoryCanonicalKey: "github.com/goat-si/goat"
            ),
            PullRequestProjectOption(
                environmentId: "env-gitlab",
                projectId: "proj-gl",
                name: "goat",
                repositoryCanonicalKey: "gitlab.com/goat-si/goat"
            ),
            PullRequestProjectOption(
                environmentId: "env-on",
                projectId: "proj-on",
                name: "goat-mirror",
                repositoryCanonicalKey: "github.com/goat-si/goat"
            ),
        ]

        // List fallback: stale offline preference falls back to online environment instead of dead-ending offline.
        XCTAssertEqual(
            PullRequestEnvironmentFallback.resolveListEnvironment(
                selectedEnvironmentId: "env-off",
                environments: environments
            ),
            "env-on"
        )

        // When ALL environments are offline, preserve the selected environment so .environmentOffline shows honestly.
        let allOffline = [
            PullRequestEnvironmentOption(id: "env-off", label: "Offline Mac", isConnected: false),
        ]
        XCTAssertEqual(
            PullRequestEnvironmentFallback.resolveListEnvironment(
                selectedEnvironmentId: "env-off",
                environments: allOffline
            ),
            "env-off"
        )

        // Detail fallback: strictly matches canonical host/owner/repo (skips gitlab.com/goat-si/goat, picks github.com/goat-si/goat!).
        let offlineTarget = GoatPullRequestTarget(
            environmentId: "env-off",
            projectId: "proj-off",
            repository: "goat-si/goat",
            number: 6941,
            host: "github.com"
        )
        let fallbackTarget = PullRequestEnvironmentFallback.resolveDetailFallback(
            target: offlineTarget,
            environments: environments,
            projects: projects
        )
        XCTAssertEqual(fallbackTarget?.environmentId, "env-on")
        XCTAssertEqual(fallbackTarget?.projectId, "proj-on")
        XCTAssertEqual(fallbackTarget?.repository, "goat-si/goat")
        XCTAssertEqual(fallbackTarget?.number, 6941)

        // Cross-owner / missing-canonical-key must fail closed (never leak PR across forges or owners).
        let otherOwnerTarget = GoatPullRequestTarget(
            environmentId: "env-off",
            projectId: "proj-off",
            repository: "other-org/goat",
            number: 12,
            host: "github.com"
        )
        XCTAssertNil(
            PullRequestEnvironmentFallback.resolveDetailFallback(
                target: otherOwnerTarget,
                environments: environments,
                projects: projects
            )
        )
        let noCanonicalProjects = [
            PullRequestProjectOption(environmentId: "env-on", projectId: "proj-on", name: "goat", repositoryCanonicalKey: nil),
        ]
        XCTAssertNil(
            PullRequestEnvironmentFallback.resolveDetailFallback(
                target: offlineTarget,
                environments: environments,
                projects: noCanonicalProjects
            ),
            "Missing canonical repository key must fail closed"
        )
    }

    // MARK: - 4B, 4C, 4D. Real Bot Notes Footer, Bot Files Access & Archived Thread Delete in Library

    func testLibraryBotNotesFooterLoadsRealNotesAndTracksCurrentVsReplaced() async {
        let client = Build17StubLibraryClient(
            botNotes: BotNotesSnapshot(
                revision: "rev-7",
                notes: [
                    BotNoteEntry(index: 0, date: "2026-12-20", text: "Old rule", replacedBy: 1),
                    BotNoteEntry(index: 1, date: "2026-12-21", text: "Reply in Korean for chat", replaces: "Old rule"),
                    BotNoteEntry(index: 2, date: "2026-12-21", text: "Keep PR diffs small"),
                ],
                truncated: true
            ),
            botFiles: [],
            archivedThreads: []
        )
        let model = LibraryBotNotesFooterModel(client: client, machineID: "env-studio")
        await model.load(connected: true)

        XCTAssertEqual(model.currentNotes.map(\.text), ["Reply in Korean for chat", "Keep PR diffs small"])
        XCTAssertEqual(model.replacedNotes.map(\.text), ["Old rule"])
        XCTAssertTrue(model.isTruncated)
    }

    func testLibraryBotFilesModelLoadsFiltersByKindAndQuery() async {
        let now = Date(timeIntervalSince1970: 1_766_300_000)
        let client = Build17StubLibraryClient(
            botNotes: BotNotesSnapshot(revision: nil, notes: []),
            botFiles: [
                LibraryBotFileEntry(relativePath: "charts/latency.png", sizeBytes: 42_000, updatedAt: now),
                LibraryBotFileEntry(relativePath: "reports/audit.md", sizeBytes: 8_192, updatedAt: now.addingTimeInterval(-86_400 * 10)),
            ],
            archivedThreads: []
        )
        let model = LibraryBotFilesModel(client: client, machineID: "env-studio")
        await model.load(connected: true)

        XCTAssertEqual(model.filteredFiles(searchQuery: "").count, 2)
        model.filter = .media
        XCTAssertEqual(model.filteredFiles(searchQuery: "").map(\.name), ["latency.png"])
        model.filter = .files
        XCTAssertEqual(model.filteredFiles(searchQuery: "").map(\.name), ["audit.md"])
        model.filter = .all
        XCTAssertEqual(model.filteredFiles(searchQuery: "latency").map(\.name), ["latency.png"])
    }

    func testLibraryArchivedThreadsDeleteRemovesConfirmedThreadAndPreservesOnFailure() async {
        let t1 = ThreadSummary(
            id: "env-studio::thr-arch-1",
            title: "Old migration",
            projectName: "goat2",
            machineName: "Mac Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: true,
            machineID: "env-studio"
        )
        let t2 = ThreadSummary(
            id: "env-studio::thr-arch-2",
            title: "Release notes",
            projectName: "goat2",
            machineName: "Mac Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: true,
            machineID: "env-studio"
        )
        let client = Build17StubLibraryClient(
            botNotes: BotNotesSnapshot(revision: nil, notes: []),
            botFiles: [],
            archivedThreads: [t1, t2]
        )
        let model = LibraryArchivedThreadsModel(client: client, machineID: "env-studio")
        await model.load()
        XCTAssertEqual(model.threads.map(\.id), [t1.id, t2.id])

        model.requestDelete(t1)
        XCTAssertEqual(model.pendingDelete?.id, t1.id)
        await model.confirmDelete(connected: true)
        XCTAssertNil(model.pendingDelete)
        XCTAssertEqual(model.threads.map(\.id), [t2.id])
        let deleted = await client.deletedThreadIDs
        XCTAssertEqual(deleted, [t1.id])

        // Error path must retain the row and expose an error message.
        await client.setDeleteError(GoatCoreError.rpcFailure(message: "permission denied"))
        model.requestDelete(t2)
        await model.confirmDelete(connected: true)
        XCTAssertEqual(model.threads.map(\.id), [t2.id])
        XCTAssertNotNil(model.errorMessage)
    }

    // MARK: - R1 C-Gate Regression Tests (P0-1, P0-2, P1-1)

    func testMultiHostBadgeFailsClosedOnColdStartAllOfflinePreSyncAndClearsWhenLastMachineUnpaired() {
        let recorder = Build17BadgeRecorder()
        let coordinator = MultiHostBadgeCoordinator { count in
            recorder.record(count)
        }

        // 1. Pre-sync cold background silent APNs dismiss (badgeCount=0) with unknown paired count
        //    must fail closed and NEVER call applyBadgeCount(0).
        XCTAssertNil(coordinator.applyHostDismiss(environmentID: "host-1", reportedBadgeCount: 0))
        XCTAssertNil(recorder.last)

        // 2. Cold hot-shell hydration (isLiveWorkspaceLoaded=false) must NEVER wipe OS badge to 0.
        let connectingHost = MachineSummary(
            id: "host-1",
            name: "Host 1",
            transportLabel: "Pen Relay",
            status: .connecting,
            activeThreadCount: 1
        )
        _ = coordinator.syncWorkspaceHosts(machines: [connectingHost], inboxItems: [], isLiveWorkspaceLoaded: false)
        XCTAssertNil(recorder.last)

        // 3. Live workspace with paired hosts all offline/connecting must fail closed (no 0 wipe).
        _ = coordinator.syncWorkspaceHosts(machines: [connectingHost], inboxItems: [], isLiveWorkspaceLoaded: true)
        XCTAssertNil(recorder.last)

        // 4. Online sync applies real count (2), then all hosts go offline -> fail closed (badge stays 2).
        let onlineHost = MachineSummary(
            id: "host-1",
            name: "Host 1",
            transportLabel: "Direct LAN",
            status: .online,
            activeThreadCount: 2
        )
        let asks = [
            InboxDecisionItem(id: "a1", threadID: "t1", kind: .approval, title: "A1", summary: "", requiresBiometricApproval: false, machineID: "host-1"),
            InboxDecisionItem(id: "a2", threadID: "t2", kind: .approval, title: "A2", summary: "", requiresBiometricApproval: false, machineID: "host-1"),
        ]
        XCTAssertEqual(coordinator.syncWorkspaceHosts(machines: [onlineHost], inboxItems: asks, isLiveWorkspaceLoaded: true), 2)
        XCTAssertEqual(recorder.last, 2)

        _ = coordinator.syncWorkspaceHosts(machines: [connectingHost], inboxItems: [], isLiveWorkspaceLoaded: true)
        XCTAssertEqual(recorder.last, 2, "Going offline must not clobber existing OS badge to 0")

        // 5. Unpairing the last machine (live workspace confirms machines == []) cleanly clears badge to 0.
        XCTAssertEqual(coordinator.syncWorkspaceHosts(machines: [], inboxItems: [], isLiveWorkspaceLoaded: true), 0)
        XCTAssertEqual(recorder.last, 0)

        // 6. Single-host cold start explicitly knowing pairedHostCount == 1 may apply 0.
        let singleHostRecorder = Build17BadgeRecorder()
        let singleCoordinator = MultiHostBadgeCoordinator { singleHostRecorder.record($0) }
        singleCoordinator.setKnownPairedHostCount(1)
        XCTAssertEqual(singleCoordinator.applyHostDismiss(environmentID: "host-only", reportedBadgeCount: 0), 0)
        XCTAssertEqual(singleHostRecorder.last, 0)
    }

    func testForegroundPresenceStorePreservesActiveConversationAcrossResignAndBecomeActive() {
        let store = ForegroundPresenceStore()
        let scopedThread = HostScopedThreadID.format(environmentID: "env-studio", threadID: "bot-session-1")
        store.update(
            ForegroundPresenceSnapshot(
                isAppActive: true,
                isVisible: true,
                mode: "bots",
                activeThreadIDs: [scopedThread],
                activeBotID: "goat",
                activeEnvironmentID: "env-studio"
            )
        )

        // Resign active (Notification Center / Control Center / Face ID): inactive but still visible.
        let inactive = store.setAppLifecycle(active: false, visible: true)
        XCTAssertFalse(inactive.isAppActive)
        XCTAssertTrue(inactive.isVisible)
        XCTAssertEqual(inactive.activeThreadIDs, [scopedThread])
        XCTAssertEqual(inactive.toClientPresenceState().activeThreadIDs, [], "Inactive presence must not claim focused activeThreadIDs")

        // Background: not visible, yet retains route until root view clears or returns foreground.
        let background = store.setAppLifecycle(active: false, visible: false)
        XCTAssertFalse(background.isVisible)
        XCTAssertEqual(background.toClientPresenceState().activeThreadIDs, [])

        // Returning active immediately restores the open conversation's activeThreadIDs!
        let restored = store.setAppLifecycle(active: true, visible: true)
        XCTAssertEqual(restored.activeThreadIDs, [scopedThread])
        XCTAssertEqual(restored.activeBotID, "goat")
        XCTAssertEqual(restored.toClientPresenceState().activeThreadIDs, [scopedThread])
    }

    func testLibraryBotNotesFooterDefaultsToEmptyBotIDForHostMainBotResolution() async {
        let client = Build17StubLibraryClient(
            botNotes: BotNotesSnapshot(revision: "r1", notes: [BotNoteEntry(index: 0, text: "Use Korean")]),
            botFiles: [],
            archivedThreads: []
        )
        let model = LibraryBotNotesFooterModel(client: client, machineID: "env-studio")
        XCTAssertEqual(model.botID, "", "Empty botID lets live client resolve the host's real main bot ID (e.g. 'goat') instead of hardcoding 'main'")
        await model.load(connected: true)
        let requested = await client.lastRequestedBotNotesBotID
        XCTAssertEqual(requested, "")
    }

    // MARK: - R2 C-Gate Regression Tests (P1-4, P1-6, P1-7, P2-1, P2-2, P2-4)

    func testOnScreenPresencePreventsCrossHostBotCollisionAndPrefersMainBot() {
        let bots = [
            BotRosterItem(
                id: "ops",
                name: "Ops Bot",
                roleSummary: "Ops",
                machineID: "env-a",
                activityState: .idle,
                needsYou: false,
                unreadCount: 0,
                activeThreadID: "ops-thread-a"
            ),
            BotRosterItem(
                id: "goat",
                name: "GOAT Bot",
                roleSummary: "Main",
                machineID: "env-a",
                activityState: .idle,
                needsYou: false,
                unreadCount: 0,
                activeThreadID: "goat-main-thread-a"
            ),
        ]

        // Asking for ("ops", "env-b") must NOT collide with ("ops", "env-a")!
        let crossHost = OnScreenPresenceResolver.resolve(
            scenePhase: .active,
            selectedTab: .bots,
            isSettingsOpen: false,
            path: [.goatBot(botId: "ops", rosterEnvironmentId: "env-b")],
            presentations: [],
            bots: bots
        )
        XCTAssertEqual(crossHost.presence.activeThreadIDs, [], "Cross-host botId lookup must never leak another host's thread")
        XCTAssertEqual(crossHost.foregroundSnapshot.activeBotID, "ops")
        XCTAssertEqual(crossHost.foregroundSnapshot.activeEnvironmentID, "env-b")

        // Asking for nil botId prefers main bot ("goat") rather than arbitrary first ("ops").
        let mainResolved = OnScreenPresenceResolver.resolve(
            scenePhase: .active,
            selectedTab: .bots,
            isSettingsOpen: false,
            path: [.goatBot(botId: nil, rosterEnvironmentId: "env-a")],
            presentations: [],
            bots: bots
        )
        XCTAssertEqual(mainResolved.foregroundSnapshot.activeBotID, "goat")
        XCTAssertEqual(
            mainResolved.presence.activeThreadIDs,
            [HostScopedThreadID.format(environmentID: "env-a", threadID: "goat-main-thread-a")]
        )
    }

    func testSilentDismissDeduplicationAndBotFileIdentityAndOfflineErrorClassification() {
        // P2-2: Silent dismiss dedup by eventId and (env, seq).
        let coordinator = MultiHostBadgeCoordinator { _ in }
        let pushWithEvent: [AnyHashable: Any] = ["type": "dismiss", "eventId": "ev-99", "environmentId": "env-a", "badgeCount": 0]
        XCTAssertTrue(coordinator.shouldProcessSilentDismiss(userInfo: pushWithEvent))
        XCTAssertFalse(coordinator.shouldProcessSilentDismiss(userInfo: pushWithEvent))

        let pushWithSeq: [AnyHashable: Any] = ["type": "dismiss", "environmentId": "env-a", "sequence": 42]
        XCTAssertTrue(coordinator.shouldProcessSilentDismiss(userInfo: pushWithSeq))
        XCTAssertFalse(coordinator.shouldProcessSilentDismiss(userInfo: pushWithSeq))

        // P2-1: LibraryBotFileEntry.id prefers artifactID over relativePath to avoid duplicate-filename collisions.
        let fileA = LibraryBotFileEntry(relativePath: "markdown/Report.md", artifactID: "art-1")
        let fileB = LibraryBotFileEntry(relativePath: "markdown/Report.md", artifactID: "art-2")
        XCTAssertNotEqual(fileA.id, fileB.id)
        XCTAssertEqual(fileA.id, "art-1")

        // P1-7: Offline error classifier rejects 404/auth errors and accepts .environmentOffline.
        XCTAssertTrue(PullRequestEnvironmentFallback.isOfflineError(GoatCoreError.environmentOffline(environmentID: "env-off")))
        XCTAssertFalse(PullRequestEnvironmentFallback.isOfflineError(GoatCoreError.authExpired(environmentID: "env-a")))
        XCTAssertFalse(PullRequestEnvironmentFallback.isOfflineError(GoatCoreError.rpcFailure(message: "404 Not Found")))
    }

    func testPullRequestsViewModelOnlineFallbackPreservesPersistedPreference() async {
        let storage = MemoryPullRequestStorage()
        let prefs = PullRequestPreferencesStore(
            storage: storage,
            settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
        )
        prefs.selectEnvironment("env-off")
        let stubClient = Build17StubPRFallbackClient()
        let coordinator = PullRequestCoordinatorStore(client: stubClient, preferences: prefs)
        let vm = PullRequestsViewModel(coordinator: coordinator)

        await vm.load()
        XCTAssertEqual(vm.selectedEnvironmentId, "env-on", "Ephemeral online fallback serves the online host")
        XCTAssertEqual(prefs.selectedEnvironmentId, "env-off", "Persisted UserDefaults preference must remain intact across transient blips")
    }

    func testPullRequestDetailViewModelZeroFanOutOnlineFallbackAndIgnoresNonOfflineErrors() async {
        let stubClient = Build17StubPRFallbackClient()
        let coordinator = PullRequestCoordinatorStore(
            client: stubClient,
            preferences: PullRequestPreferencesStore(
                storage: MemoryPullRequestStorage(),
                settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
            )
        )

        // Offline target falls back via zero-RPC local catalog to env-on without calling loadPullRequestList.
        let offlineTarget = GoatPullRequestTarget(
            environmentId: "env-off",
            projectId: "proj-off",
            repository: "goat-si/goat",
            number: 6528,
            host: "github.com"
        )
        let vm = PullRequestDetailViewModel(target: offlineTarget, coordinator: coordinator)
        await vm.loadAll()
        XCTAssertEqual(vm.target.environmentId, "env-on")
        XCTAssertEqual(vm.target.projectId, "proj-on")
        XCTAssertEqual(stubClient.listCallCount, 0, "Offline detail fallback must not trigger 20-host PR list fan-out")

        // 404 error must NOT trigger online fallback.
        let notFoundTarget = GoatPullRequestTarget(
            environmentId: "env-404",
            projectId: "proj-404",
            repository: "goat-si/goat",
            number: 9999,
            host: "github.com"
        )
        let vm404 = PullRequestDetailViewModel(target: notFoundTarget, coordinator: coordinator)
        await vm404.loadAll()
        XCTAssertEqual(vm404.target.environmentId, "env-404")
        XCTAssertEqual(stubClient.listCallCount, 0)
    }
}

private final class Build17StubPRFallbackClient: GoatCoreClientProtocol, PullRequestEnvironmentCatalogProviding, @unchecked Sendable {
    private let base = PreviewGoatCoreClient()
    private let lock = NSLock()
    private var _listCallCount = 0

    var listCallCount: Int { lock.withLock { _listCallCount } }

    func cachedPullRequestEnvironmentsAndProjects() -> (
        environments: [PullRequestEnvironmentOption],
        projects: [PullRequestProjectOption]
    )? {
        (
            environments: [
                PullRequestEnvironmentOption(id: "env-off", label: "Offline Mac", isConnected: false),
                PullRequestEnvironmentOption(id: "env-on", label: "Online Studio", isConnected: true),
            ],
            projects: [
                PullRequestProjectOption(
                    environmentId: "env-off",
                    projectId: "proj-off",
                    name: "goat",
                    repositoryCanonicalKey: "github.com/goat-si/goat"
                ),
                PullRequestProjectOption(
                    environmentId: "env-on",
                    projectId: "proj-on",
                    name: "goat",
                    repositoryCanonicalKey: "github.com/goat-si/goat"
                ),
            ]
        )
    }

    func loadPullRequestList(request: PullRequestListRequest) async throws -> PullRequestListPage {
        lock.withLock { _listCallCount += 1 }
        return PullRequestListPage(
            items: [],
            nextCursor: nil,
            environments: [
                PullRequestEnvironmentOption(id: "env-off", label: "Offline Mac", isConnected: false),
                PullRequestEnvironmentOption(id: "env-on", label: "Online Studio", isConnected: true),
            ],
            projects: [],
            labelFacets: [],
            authorFacets: [],
            errors: [],
            hasProviders: true
        )
    }

    func loadPullRequestDetailV2(target: GoatPullRequestTarget) async throws -> PullRequestDetailRecord {
        if target.environmentId == "env-off" {
            throw GoatCoreError.environmentOffline(environmentID: "env-off")
        }
        if target.environmentId == "env-404" {
            throw GoatCoreError.rpcFailure(message: "404 Not Found")
        }
        return try await base.loadPullRequestDetailV2(
            target: GoatPullRequestTarget(
                environmentId: "mac-studio",
                projectId: "goat2",
                repository: "goat-si/goat",
                number: 6528,
                host: "github.com"
            )
        )
    }

    private func unused() -> GoatCoreError { .coreBindingNotAttached(operation: "unused") }
    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { throw unused() }
    func selectMachine(id: String) async throws -> WorkspaceSnapshot { throw unused() }
    func reconnectMachine(id: String) async throws -> MachineSummary { throw unused() }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { throw unused() }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { throw unused() }
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { throw unused() }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { throw unused() }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { throw unused() }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { throw unused() }
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { throw unused() }
    func answerDecision(decisionID: String, answer: String) async throws { throw unused() }
    func snoozeInboxItem(itemID: String, durationLabel: String) async throws { throw unused() }
    func unsnoozeInboxItem(itemID: String) async throws { throw unused() }
    func markInboxItemRead(itemID: String) async throws { throw unused() }
    func markAllInboxRead() async throws { throw unused() }
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { throw unused() }
    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { throw unused() }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { throw unused() }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { throw unused() }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { throw unused() }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { throw unused() }
    func cancelOutboxMessage(entryID: String) async throws { throw unused() }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { throw unused() }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { throw unused() }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { throw unused() }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { throw unused() }
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { throw unused() }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { throw unused() }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { throw unused() }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { throw unused() }
    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { throw unused() }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { throw unused() }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { throw unused() }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { throw unused() }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { throw unused() }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { throw unused() }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { throw unused() }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { throw unused() }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { throw unused() }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { throw unused() }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { throw unused() }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { throw unused() }
    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { throw unused() }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { throw unused() }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { throw unused() }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { throw unused() }
}

// MARK: - Test Doubles

private final class Build17BadgeRecorder: @unchecked Sendable {
    private let lock = NSLock()
    private var values: [Int] = []
    func record(_ count: Int) { lock.withLock { values.append(count) } }
    var last: Int? { lock.withLock { values.last } }
}

private final class Build17StubProjectsManagerClient: ProjectsManagerClient, @unchecked Sendable {
    private let envs: [AddProjectEnvironment]
    init(environments: [AddProjectEnvironment]) { self.envs = environments }
    func loadProjects() async throws -> [ManagedProjectGroup] { [] }
    func loadEnvironments() async throws -> [AddProjectEnvironment] { envs }
    func setPinned(groupID: String, pinned: Bool) async throws {}
    func setArchived(groupID: String, archived: Bool) async throws {}
    func rename(groupID: String, title: String) async throws {}
    func remove(groupID: String) async throws {}
    func removeMembers(groupID: String, members: [ManagedProjectMember]) async throws {}
    func setThreadEnvMode(groupID: String, mode: ProjectThreadEnvMode) async throws {}
    func setSubmoduleMode(groupID: String, mode: ProjectWorktreeSubmoduleMode) async throws {}
    func addLocalProject(environmentID: String, path: String) async throws -> ManagedProjectGroup {
        throw GoatCoreError.rpcFailure(message: "unused")
    }
    func cloneRepository(environmentID: String, remoteURL: String, destinationPath: String) async throws -> ManagedProjectGroup {
        throw GoatCoreError.rpcFailure(message: "unused")
    }
    func startProjectClone(environmentID: String, projectID: String, title: String, remoteURL: String, destinationPath: String) async throws -> String { "" }
    func waitForProject(environmentID: String, projectID: String, timeoutMs: Int) async -> ManagedProjectGroup? { nil }
    func createNewProject(environmentID: String, name: String) async throws -> NewProjectCreation {
        throw GoatCoreError.rpcFailure(message: "unused")
    }
    func publishRepository(environmentID: String, cwd: String, providerID: String, repository: String) async throws {}
    func lookupRepository(environmentID: String, providerID: String, query: String) async throws -> AddProjectRepositoryRef {
        throw GoatCoreError.rpcFailure(message: "unused")
    }
}

private actor Build17StubLibraryClient: GoatLibraryClientProtocol {
    private let botNotes: BotNotesSnapshot
    private let botFiles: [LibraryBotFileEntry]
    private var archived: [ThreadSummary]
    private(set) var deletedThreadIDs: [String] = []
    private(set) var lastRequestedBotNotesBotID: String?
    private var deleteError: (any Error)?

    init(botNotes: BotNotesSnapshot, botFiles: [LibraryBotFileEntry], archivedThreads: [ThreadSummary]) {
        self.botNotes = botNotes
        self.botFiles = botFiles
        self.archived = archivedThreads
    }

    func setDeleteError(_ error: (any Error)?) { deleteError = error }

    func loadLibraryProjects(machineID: String) async -> [LibraryProject] { [] }
    func loadPhoneCapabilities(machineID: String) async throws -> [String]? { [] }
    func loadHostMemorySnapshot(machineID: String) async throws -> HostMemorySnapshot { .unavailable }
    func readHostMemoryFile(machineID: String, path: String) async throws -> HostMemoryFileDocument {
        throw HostMemoryLocalError.readUnavailable
    }
    func loadBotNotes(machineID: String, botID: String) async throws -> BotNotesSnapshot {
        lastRequestedBotNotesBotID = botID
        return botNotes
    }
    func loadBotFiles(machineID: String) async throws -> [LibraryBotFileEntry] { botFiles }
    func loadArchivedThreads(machineID: String) async -> [ThreadSummary] { archived }
    func deleteArchivedThread(machineID: String, threadID: String) async throws {
        if let deleteError { throw deleteError }
        deletedThreadIDs.append(threadID)
        archived.removeAll { $0.id == threadID }
    }
}
