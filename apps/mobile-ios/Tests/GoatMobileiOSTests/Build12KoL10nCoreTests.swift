import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Focused red-first regression suite for iOS Build 12 Ko L10n & Core P1/P2 fixes:
/// 1. Korean L10n wiring in Navigation/**, Features/Threads/**, Features/Inbox/**, and Features/Bots/**
///    against existing keys in Resources/Localizable.xcstrings (without breaking English parity).
/// 2. Eliminate duplicate 2x `.goatLiveThreadDidChange` delta dispatch in `GoatAppRootView.swift`.
/// 3. Register `.threadMcpApp` destination & matcher in Navigation so deep links and navigation open cleanly.
/// 4. Preserve WebSocket close codes (`1000`, `1006`, `4404`, `4401`, etc.) across `UniFFINativeClientBridge+Mapping`
///    and `Core/Transport/*` instead of dropping non-4401 codes to `nil`.
/// 5. Eliminate redundant `encodeJSON(root)` calls in `LiveGoatCoreClientFrames+BotSettings.swift` by
///    threading `rawJSON` from `Core/RPC/LiveGoatCoreClientFrames+Ingestion.swift`.
final class Build12KoL10nCoreTests: XCTestCase {
    private static var repoMobileIOSRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
    }

    // MARK: - Task 1: Korean L10n wiring in Navigation, Threads, Inbox, and Bots

    @MainActor
    func testTask1_NavigationAndDockStringsLocalizeToKoreanWhilePreservingEnglish() throws {
        let ko = Locale(identifier: "ko")
        let en = Locale(identifier: "en")

        // AccountMenuItem
        XCTAssertEqual(AccountMenuItem.account.localizedTitle(locale: ko), "계정")
        XCTAssertEqual(AccountMenuItem.pullRequests.localizedTitle(locale: ko), "풀 리퀘스트")
        XCTAssertEqual(AccountMenuItem.usage.localizedTitle(locale: ko), "사용량")
        XCTAssertEqual(AccountMenuItem.settings.localizedTitle(locale: ko), "설정")
        XCTAssertEqual(AccountMenuItem.pairMachine.localizedTitle(locale: ko), "컴퓨터 연결")
        XCTAssertEqual(AccountMenuItem.pairedHosts.localizedTitle(locale: ko), "기기")
        XCTAssertEqual(AccountMenuItem.mediaStudio.localizedTitle(locale: ko), "미디어 스튜디오")

        XCTAssertEqual(AccountMenuItem.account.localizedTitle(locale: en), "Account")
        XCTAssertEqual(AccountMenuItem.pairedHosts.localizedTitle(locale: en), "Paired hosts")
        XCTAssertEqual(AccountMenuItem.pullRequests.localizedTitle(locale: en), "Pull requests")
        XCTAssertEqual(AccountMenuItem.mediaStudio.localizedTitle(locale: en), "Media Studio")
        XCTAssertEqual(AccountMenuItem.usage.localizedTitle(locale: en), "Usage")
        XCTAssertEqual(AccountMenuItem.settings.localizedTitle(locale: en), "Settings")
        XCTAssertEqual(AccountMenuItem.pairMachine.localizedTitle(locale: en), "Pair a computer")

        // WorkspaceTab & Route table titles
        XCTAssertEqual(WorkspaceTab.bots.localizedTitle(locale: ko), "봇")
        XCTAssertEqual(WorkspaceTab.threads.localizedTitle(locale: ko), "스레드")
        XCTAssertEqual(WorkspaceTab.inbox.localizedTitle(locale: ko), "받은함")
        XCTAssertEqual(WorkspaceTab.library.localizedTitle(locale: ko), "라이브러리")

        XCTAssertEqual(GoatRouteName.settings.localizedTitle(locale: ko), "설정")
        XCTAssertEqual(GoatRouteName.decisions.localizedTitle(locale: ko), "결정")
        XCTAssertEqual(GoatRouteName.pullRequests.localizedTitle(locale: ko), "풀 리퀘스트")
        XCTAssertEqual(GoatRouteName.notes.localizedTitle(locale: ko), "노트")
        XCTAssertEqual(GoatRouteName.threadFiles.localizedTitle(locale: ko), "파일")
        XCTAssertEqual(GoatRouteName.settingsUsage.localizedTitle(locale: ko), "사용량")
        XCTAssertEqual(GoatRouteName.settingsMemory.localizedTitle(locale: ko), "메모리")
        XCTAssertEqual(GoatRouteName.settingsDiagnostics.localizedTitle(locale: ko), "진단")

        XCTAssertEqual(GoatRouteName.settings.localizedTitle(locale: en), "Settings")
        XCTAssertEqual(GoatRouteName.decisions.localizedTitle(locale: en), "Decisions")
        XCTAssertEqual(GoatRouteName.pullRequests.localizedTitle(locale: en), "Pull requests")

        // WorkspaceMachinePill localized display label
        let emptyPill = WorkspaceMachinePill(machine: nil, machines: [], onTap: {})
        XCTAssertEqual(emptyPill.displayLabel(locale: ko), "기기 연결")
        XCTAssertEqual(emptyPill.displayLabel(locale: en), "Pair machine")

        let machines = [
            MachineSummary(id: "m1", name: "Mac 1", transportLabel: "LAN", status: .online, activeThreadCount: 1),
            MachineSummary(id: "m2", name: "Mac 2", transportLabel: "LAN", status: .offline, activeThreadCount: 0),
        ]
        let allPill = WorkspaceMachinePill(machine: nil, machines: machines, onTap: {})
        XCTAssertEqual(allPill.displayLabel(locale: ko), "전체 기기 · 1/2")
        XCTAssertEqual(allPill.displayLabel(locale: en), "All machines · 1/2")

        // Dock composer placeholder
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), hotShellStore: NativeHotShellSnapshotStore.inMemory())
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        workspace.selectedTab = .bots
        XCTAssertEqual(workspace.localizedDockComposerPlaceholder(locale: ko), "GOAT에게 메시지 보내기")
        XCTAssertEqual(workspace.localizedDockComposerPlaceholder(locale: en), "Message GOAT")
        workspace.selectedTab = .threads
        XCTAssertEqual(workspace.localizedDockComposerPlaceholder(locale: ko), "새 스레드")
        XCTAssertEqual(workspace.localizedDockComposerPlaceholder(locale: en), "New thread")
    }

    func testTask1_ThreadsInboxAndBotsStringsLocalizeToKoreanWhilePreservingEnglish() {
        let ko = Locale(identifier: "ko")
        let en = Locale(identifier: "en")

        // ThreadsEmptyState
        let emptySnap = WorkspaceSnapshot(
            accountInitials: "G",
            activeMachine: nil,
            machines: [],
            bots: [],
            threads: [],
            inboxItems: [],
            librarySections: []
        )
        let hubEmptyKo = ThreadsEmptyState.derive(loadState: .loaded(emptySnap), locale: ko)
        XCTAssertEqual(hubEmptyKo.title, "컴퓨터 연결")
        XCTAssertEqual(hubEmptyKo.detail, "GOAT2는 내 Mac, Windows, Linux 컴퓨터의 코딩 에이전트를 조작해요. 컴퓨터의 GOAT에 표시된 QR 코드를 스캔하세요.")
        XCTAssertEqual(hubEmptyKo.localizedActionTitle(locale: ko), "QR 코드 스캔")

        let hubEmptyEn = ThreadsEmptyState.derive(loadState: .loaded(emptySnap), locale: en)
        XCTAssertEqual(hubEmptyEn.title, "Pair your computer")
        XCTAssertEqual(hubEmptyEn.localizedActionTitle(locale: en), "Scan QR code")

        let readySnap = WorkspaceSnapshot(
            accountInitials: "G",
            activeMachine: MachineSummary(id: "m1", name: "Studio", transportLabel: "LAN", status: .online, activeThreadCount: 0),
            machines: [MachineSummary(id: "m1", name: "Studio", transportLabel: "LAN", status: .online, activeThreadCount: 0)],
            bots: [],
            threads: [],
            inboxItems: [],
            librarySections: []
        )
        let noThreadsKo = ThreadsEmptyState.derive(loadState: .loaded(readySnap), locale: ko)
        XCTAssertEqual(noThreadsKo.title, "아직 스레드가 없습니다")
        XCTAssertEqual(noThreadsKo.localizedActionTitle(locale: ko), "새 스레드")

        let failedKo = ThreadsEmptyState.derive(loadState: .failed("offline"), locale: ko)
        XCTAssertEqual(failedKo.localizedActionTitle(locale: ko), "다시 시도")

        // Inbox strings
        let approvalItem = InboxDecisionItem(
            id: "req-1",
            threadID: "thr-1",
            kind: .approval,
            title: "Approval",
            summary: "Approve command",
            requiresBiometricApproval: false,
            machineID: "m1",
            approval: InboxApprovalRequest()
        )
        XCTAssertEqual(inboxItemTitle(approvalItem, locale: ko), "승인 필요")
        XCTAssertEqual(inboxItemTitle(approvalItem, locale: en), "Approval needed")
        XCTAssertEqual(InboxKindFilter.all.localizedLabel(locale: ko), "전체")
        XCTAssertEqual(InboxKindFilter.decision.localizedLabel(locale: ko), "결정")
        XCTAssertEqual(InboxKindFilter.all.localizedLabel(locale: en), "All")

        // Bots status line
        let needsYouBot = BotRosterItem(
            id: "bot-1",
            name: "GOAT",
            roleSummary: "Main",
            machineID: "m1",
            activityState: .needsAttention,
            needsYou: true,
            unreadCount: 1,
            activeThreadID: "thr-1",
            isOwnedAgent: true
        )
        let statusKo = BotStatusLine.resolve(needsYouBot, isMain: true, now: Date(), machineNamesByID: ["m1": "Studio"], locale: ko)
        XCTAssertEqual(statusKo.subtitle, "확인 필요 · Studio")
        let statusEn = BotStatusLine.resolve(needsYouBot, isMain: true, now: Date(), machineNamesByID: ["m1": "Studio"], locale: en)
        XCTAssertEqual(statusEn.subtitle, "Needs you · Studio")
    }

    func testTask1_CoreViewsObserveEnvironmentLocale() throws {
        let relativePaths = [
            "Sources/Navigation/WorkspaceRetainedSlots.swift",
            "Sources/Navigation/WorkspaceMuseDock.swift",
            "Sources/Navigation/AccountMenuPopover.swift",
            "Sources/Navigation/WorkspaceTabHeader.swift",
            "Sources/Navigation/WorkspacePadShell.swift",
            "Sources/Features/Threads/List/ThreadsTabView.swift",
            "Sources/Features/Threads/List/ThreadsFilterRow.swift",
            "Sources/Features/Inbox/InboxTabView.swift",
            "Sources/Features/Inbox/InboxFocusView.swift",
            "Sources/Features/Inbox/InboxRowBodies.swift",
            "Sources/Features/Inbox/DecisionsRouteScreen.swift",
            "Sources/Features/Bots/Tab/BotsTabView.swift",
            "Sources/Features/Bots/Tab/BotsComponents.swift",
            "Sources/Features/Bots/Tab/BotsStateCards.swift",
            "Sources/Features/Bots/Tab/NewBotSheet.swift",
        ]
        for rel in relativePaths {
            let source = try String(contentsOf: Self.repoMobileIOSRoot.appendingPathComponent(rel), encoding: .utf8)
            XCTAssertTrue(
                source.contains("@Environment(\\.locale)"),
                "\(rel) must observe @Environment(\\.locale) so in-app Korean language switches re-render immediately"
            )
        }
    }

    // MARK: - Task 2: Remove duplicate 2x `.goatLiveThreadDidChange` dispatch in `GoatAppRootView.swift`

    func testTask2_GoatAppRootViewDoesNotDuplicateLiveThreadDeltaDispatch() throws {
        let rootSource = try String(
            contentsOf: Self.repoMobileIOSRoot.appendingPathComponent("Sources/App/GoatAppRootView.swift"),
            encoding: .utf8
        )
        let rootCodeOnly = rootSource
            .split(separator: "\n", omittingEmptySubsequences: false)
            .filter { !$0.trimmingCharacters(in: .whitespaces).hasPrefix("//") }
            .joined(separator: "\n")
        XCTAssertFalse(
            rootCodeOnly.contains(".goatLiveThreadDidChange"),
            "GoatAppRootView must not subscribe to .goatLiveThreadDidChange because ThreadScreenFocusEffects already dispatches to ThreadDetailViewModel"
        )
        XCTAssertFalse(
            rootCodeOnly.contains("handleLiveThreadNotification"),
            "GoatAppRootView must not duplicate handleLiveThreadNotification dispatch"
        )

        // Verify ThreadScreenFocusEffects remains the single authoritative main-queue receiver.
        let focusSource = try String(
            contentsOf: Self.repoMobileIOSRoot.appendingPathComponent("Sources/Navigation/ThreadScreenFocusEffects.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(
            focusSource.contains(".goatLiveThreadDidChange")
                && focusSource.contains("viewModel.handleLiveThreadNotification(notification.userInfo)"),
            "ThreadScreenFocusEffects must remain the authoritative observer for .goatLiveThreadDidChange"
        )
    }

    // MARK: - Task 3: Register missing `.threadMcpApp` destination & matcher in Navigation

    @MainActor
    func testTask3_ThreadMcpAppRouteMatchesDeepLinksAndIsRegisteredInNavigator() throws {
        // Matcher & deep link parsing
        let url = try XCTUnwrap(URL(string: "goat2://threads/env-1/thr-42/apps/item-9"))
        let link = GoatDeepLink.parse(url)
        let expectedRef = GoatThreadRef(environmentId: "env-1", threadId: "thr-42")
        XCTAssertEqual(link, .route(.threadMcpApp(expectedRef, itemId: "item-9")))

        // Blank itemId or whitespace-only params must be rejected.
        XCTAssertNil(GoatDeepLink.parse(path: "threads/env-1/thr-42/apps/%20%20"))
        XCTAssertNil(GoatDeepLink.parse(path: "threads/%20/thr-42/apps/item-9"))

        // Destination registration in WorkspaceViewModel (and through GoatAppDestinations)
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), hotShellStore: NativeHotShellSnapshotStore.inMemory())
        XCTAssertTrue(
            workspace.navigator.canOpen(.threadMcpApp),
            ".threadMcpApp destination must be registered in WorkspaceRouteRegistrations"
        )
        let route = GoatRoute.threadMcpApp(expectedRef, itemId: "item-9")
        XCTAssertTrue(
            workspace.navigator.registry.canDraw(route),
            "registry must draw .threadMcpApp routes"
        )

        // Opening the deep link through the navigator presents `.threadMcpApp` as fullScreenModal without refusal.
        var refused: [GoatRoute] = []
        workspace.navigator.onUnregisteredRoute = { refused.append($0) }
        XCTAssertTrue(workspace.navigator.open(link!))
        XCTAssertTrue(refused.isEmpty, "Opening .threadMcpApp deep link must never hit onUnregisteredRoute")
        XCTAssertEqual(workspace.navigator.presentations.last?.root, route)
        XCTAssertEqual(route.presentation, .fullScreenModal)
        // Verify ThreadMcpAppRouteScreen attaches ThreadMcpAppAlertHost so iOS fullscreen confirmations work.
        let regSource = try String(
            contentsOf: Self.repoMobileIOSRoot.appendingPathComponent("Sources/Navigation/WorkspaceRouteRegistrations.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(
            regSource.contains(".modifier(ThreadMcpAppAlertHost())"),
            "ThreadMcpAppRouteScreen must attach ThreadMcpAppAlertHost() so fullscreen MCP app confirmations are not auto-declined on iOS"
        )
    }

    // MARK: - Task 4: Preserve WebSocket close codes across Mapping & Core/Transport

    func testTask4_ParseSocketCloseCodePreservesAllCodesAndAvoidsSubstringFalsePositives() {
        XCTAssertEqual(UniFFINativeClientBridge.formatCloseCodeDetail(1006), "closeCode=1006")
        XCTAssertEqual(UniFFINativeClientBridge.formatCloseCodeDetail(4401), "closeCode=4401")
        XCTAssertNil(UniFFINativeClientBridge.formatCloseCodeDetail(nil))

        XCTAssertEqual(UniFFINativeClientBridge.parseSocketCloseCode(from: "closeCode=1000"), 1000)
        XCTAssertEqual(UniFFINativeClientBridge.parseSocketCloseCode(from: "closeCode=1006"), 1006)
        XCTAssertEqual(UniFFINativeClientBridge.parseSocketCloseCode(from: "closeCode=4404"), 4404)
        XCTAssertEqual(UniFFINativeClientBridge.parseSocketCloseCode(from: "closeCode=4401"), 4401)
        XCTAssertEqual(UniFFINativeClientBridge.parseSocketCloseCode(from: "1001"), 1001)
        XCTAssertEqual(UniFFINativeClientBridge.parseSocketCloseCode(from: "closeCode=1011 reason=server"), 1011)
        XCTAssertNil(UniFFINativeClientBridge.parseSocketCloseCode(from: "network-drop"))
        XCTAssertNil(UniFFINativeClientBridge.parseSocketCloseCode(from: nil))
        // Must NOT false-positive on "14401" containing "4401"!
        XCTAssertNotEqual(UniFFINativeClientBridge.parseSocketCloseCode(from: "closeCode=14401"), 4401)
    }

    func testTask4_TransportPreservesNon4401WebSocketCloseCodeToRpcSessionCoordinator() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-cc-1",
                nodeID: "node-cc-1",
                displayName: "Close Code Mac",
                remoteNoisePubB64: Data(repeating: 7, count: 32).base64EncodedString(),
                relays: ["https://relay.example"],
                direct: [],
                hostAddress: "100.64.0.9",
                routeKindRaw: "pen_relay"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            reconnectBaseDelaySeconds: 30,
            reconnectMaxDelaySeconds: 60,
            enableNetworkMonitor: false,
            hotShellStore: NativeHotShellSnapshotStore.inMemory()
        )
        let sockID = "sock-cc-1"
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-cc-1", socketID: sockID, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        // Disconnect with RFC 6455 abnormal closure `closeCode=1006` (exact format emitted by UniFFINativeClientBridge+Mapping.swift:156).
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-cc-1", socketID: sockID, state: "disconnected", detail: "closeCode=1006")],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        XCTAssertEqual(
            client.frames.rpcSession.lastCloseCodeForTesting(environmentID: "env-cc-1"),
            1006,
            "Transport must preserve closeCode=1006 instead of dropping it to nil via UInt16(\"closeCode=1006\")"
        )
        XCTAssertEqual(client.buildWorkspaceSnapshot(shellCards: []).machines.first?.status, .offline)

        // Disconnect with `closeCode=4404` also preserves 4404.
        let sockID2 = "sock-cc-2"
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-cc-1", socketID: sockID2, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-cc-1", socketID: sockID2, state: "disconnected", detail: "closeCode=4404")],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        XCTAssertEqual(client.frames.rpcSession.lastCloseCodeForTesting(environmentID: "env-cc-1"), 4404)

        // Stale socket close while a newer socket is active must NOT overwrite lastCloseCodeByEnv.
        let sockID3 = "sock-cc-3"
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-cc-1", socketID: sockID3, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        client.frames.rpcSession.onSocketClosed(environmentID: "env-cc-1", socketID: "sock-stale-old", closeCode: 1001)
        XCTAssertEqual(
            client.frames.rpcSession.lastCloseCodeForTesting(environmentID: "env-cc-1"),
            4404,
            "Stale socket close while newer socket is active must not overwrite lastCloseCodeByEnv"
        )
    }

    // MARK: - Task 5: Remove redundant `encodeJSON(root)` in `+BotSettings.swift` via `rawJSON` threading

    func testTask5_BotSettingsFrameIngestionAvoidsRedundantEncodeJSONWhenRawJSONIsThreaded() {
        let frames = LiveGoatCoreClientFrames()
        let envID = "env-perf-json"
        let sampleFrames: [String] = [
            #"{"type":"phone_hello","environmentId":"env-perf-json","label":"Studio","scopes":["orchestration:read","orchestration:operate"]}"#,
            #"{"type":"cards_reset","subId":"s1"}"#,
            #"{"type":"card_changed","card":{"id":"thr-1","title":"Test","status":"idle","appliedSeq":1,"updatedAt":"2026-12-20T10:00:00Z"}}"#,
            #"{"type":"cards_changed","cards":[{"id":"thr-2","title":"Test 2","status":"idle","appliedSeq":2,"updatedAt":"2026-12-20T10:00:01Z"}]}"#,
            #"{"type":"card_removed","threadId":"thr-2"}"#,
            #"{"type":"bot_changed","bot":{"botId":"bot-1","name":"GOAT","role":"main"}}"#,
            #"{"type":"bot_removed","botId":"bot-1"}"#,
            #"{"type":"cards_caught_up","subId":"s1"}"#,
        ]

        for raw in sampleFrames {
            let parsed = LiveGoatCoreClientProjections.parseJSONObject(raw)
            frames.handleInboundFrame(
                environmentID: envID,
                socketID: "sock-1",
                rawJSON: raw,
                preParsedRoot: parsed,
                machineNameLookup: { $0 }
            )
        }

        XCTAssertEqual(
            frames.botSettings.perfFallbackEncodeJSONCount,
            0,
            "Threading rawJSON from handleInboundFrame into botSettings.handleFrame must perform 0 redundant encodeJSON(root) calls"
        )

        // Verify bot_upsert / bot_delete normalize their JSON type to bot_changed / bot_removed for sessionStore!
        let upsertRaw = #"{"type":"bot_upsert","bot":{"botId":"bot-up-1","name":"Upsert Bot","role":"member","purpose":"QA"}}"#
        frames.handleInboundFrame(
            environmentID: envID,
            socketID: "sock-1",
            rawJSON: upsertRaw,
            preParsedRoot: LiveGoatCoreClientProjections.parseJSONObject(upsertRaw),
            machineNameLookup: { $0 }
        )
        let rosterAfterUpsert = frames.botSettings.sessionStore.projectRosterJSON(scopeKey: envID, nowMs: 1_700_000_000_000)
        if let rosterAfterUpsert {
            XCTAssertTrue(
                rosterAfterUpsert.contains("bot-up-1"),
                "bot_upsert must normalize type to bot_changed so Rust BotSessionStore ingests it (got: \(rosterAfterUpsert))"
            )
        }
        let deleteRaw = #"{"type":"bot_delete","botId":"bot-up-1"}"#
        frames.handleInboundFrame(
            environmentID: envID,
            socketID: "sock-1",
            rawJSON: deleteRaw,
            preParsedRoot: LiveGoatCoreClientProjections.parseJSONObject(deleteRaw),
            machineNameLookup: { $0 }
        )
        let rosterAfterDelete = frames.botSettings.sessionStore.projectRosterJSON(scopeKey: envID, nowMs: 1_700_000_000_000)
        if let rosterAfterDelete {
            XCTAssertFalse(
                rosterAfterDelete.contains("bot-up-1"),
                "bot_delete must normalize type to bot_removed so Rust BotSessionStore removes it (got: \(rosterAfterDelete))"
            )
        }
        XCTAssertEqual(frames.botSettings.perfFallbackEncodeJSONCount, 0)
    }
}
