import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// iOS UX audit P0/P1/P2 (hit targets, accidental loss, Bot Chat docks, thread header title, copy). These tests use
/// only what the base already had, so each one fails on the code before the fix.
@MainActor
final class IOSAuditSafeguardRegressionTests: XCTestCase {
    private static let ko = Locale(identifier: "ko_KR")

    private static func source(_ relative: String) throws -> String {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try String(contentsOf: root.appendingPathComponent("Sources").appendingPathComponent(relative), encoding: .utf8)
    }

    // MARK: P1-9 thread header title

    func testTheCompactTitleKeepsRoomOnA390PointPhoneWithFourActions() {
        let width = ThreadHeaderLayout.titleWidth(usableWidth: 390, actions: 4)
        XCTAssertGreaterThanOrEqual(width, 120, "The old 100 + 56 per action rule left 66 pt for the title")
        // Back 44, margins 32, gaps 16, and four 34 pt items 2 pt apart in their 16 pt glass chrome.
        XCTAssertLessThanOrEqual(width + 44 + 32 + 16 + (4 * 34 + 3 * 2 + 16), 390)
    }

    // MARK: P0-15 / P2 copy

    func testTheKoreanSteerWaitingLabelSaysAnAddedInstructionNotYetRead() {
        XCTAssertEqual(GoatL10n.sourceText("Steer · waiting to be read", locale: Self.ko), "추가 지시 · 아직 안 읽음")
    }

    func testTheQrApprovalHttpsRefusalIsTranslated() {
        let korean = GoatL10n.sourceText("HTTPS is required for QR approval requests.", locale: Self.ko)
        XCTAssertNotEqual(korean, "HTTPS is required for QR approval requests.")
        XCTAssertEqual(korean, "QR 승인 요청에는 HTTPS가 필요합니다.")
        XCTAssertEqual(
            GoatL10n.sourceText("HTTPS is required for QR approval requests.", locale: Locale(identifier: "de")),
            "Für QR-Freigabeanfragen ist HTTPS erforderlich."
        )
    }

    func testFeedLinkMenusAlertsAndHtmlCardsHaveNoEnglishOnlyText() throws {
        let menu = try Self.source("Features/Threads/Detail/ThreadFeedLinkMenu.swift")
        for literal in ["case .openThread: \"Open thread\"", "case .copyLink: \"Copy link\"", "case .open: \"Open in file viewer\"", "? \"Thread\" :"] {
            XCTAssertFalse(menu.contains(literal), literal)
        }
        let scroll = try Self.source("Features/Threads/Detail/ThreadFeedScrollView.swift")
        XCTAssertFalse(scroll.contains(".alert(\"Thread unavailable\""))
        XCTAssertFalse(scroll.contains("Text(\"More than one machine has a thread with this id.\")"))
        let retained = try Self.source("Features/Threads/Detail/ThreadFeedRetainedItemView.swift")
        XCTAssertFalse(retained.contains("\"HTML Render\" : title"))
        XCTAssertFalse(retained.contains("Button(\"Retry\")"))
    }

    // MARK: P1-02 / P1-05 swipes

    func testSwipeButtonsThatAskFirstHaveNoDestructiveRole() throws {
        let row = try Self.source("Features/Threads/List/ThreadRowView.swift")
        XCTAssertFalse(row.contains("role: primary.destructive ? .destructive : nil"),
                       "SwiftUI takes a row away as soon as a destructive swipe button fires")
        let draft = try Self.source("Features/Threads/List/ThreadPendingDraftRow.swift")
        let swipe = try XCTUnwrap(draft.range(of: ".swipeActions(edge: .trailing, allowsFullSwipe: true)"))
        XCTAssertFalse(draft[swipe.upperBound...].prefix(240).contains("role: .destructive"))
    }

    func testAFullSwipeStopDoesNotStopTheRunBeforeTheQuestion() async throws {
        let preview = PreviewGoatCoreClient()
        let vm = ThreadListFixtures.viewModel()
        await ThreadListFixtures.loadHostPage(vm, preview)
        let threads = vm.listedThreads(snapshot: nil)
        await vm.loadLifecycle(threads: threads, client: preview)
        for shelf in ThreadListShelf.allCases { vm.toggleShelf(shelf) }
        let row = try XCTUnwrap(vm.layout(threads: threads, selectedThreadID: nil).rows.first)
        // An unattached client fails every call, so a stop that ran would leave its error alert.
        await vm.perform(.stop, on: row, client: UnconfiguredGoatCoreClient(),
                         destinations: ThreadsTabDestinations(openMachines: {}, addConnection: {}), refresh: {})
        XCTAssertNil(vm.alert, "Stop asks first; nothing reached the computer")
    }

    // MARK: P0-04 / P0-05 queued messages

    // Build25Screen (the hosting harness) exists only on macOS.
    #if os(macOS)
    func testQueuedMessageEditIsAFullTouchTargetAndDeleteIsNotOnTheRow() throws {
        let vm = ThreadDetailViewModel(threadID: "t", client: PreviewGoatCoreClient())
        vm.outboxEntries = [OutboxMessageEntry(id: "o1", threadID: "t", text: "Run the tests")]
        let screen = Build25Screen(ThreadQueueStripView(viewModel: vm), size: CGSize(width: 390, height: 300))
        defer { screen.close() }
        XCTAssertTrue(screen.press("1 queued message"), "\(screen.labels)")
        let edit = try XCTUnwrap(screen.frames("Edit queued message").first, "\(screen.labels)")
        XCTAssertGreaterThanOrEqual(edit.height, 44)
        XCTAssertGreaterThanOrEqual(edit.width, 44)
        XCTAssertFalse(screen.labels.contains("Remove queued message"), "Delete waits behind More, away from Edit")
    }
    #endif

    func testTheBotQueuedTrayKeepsDeleteOffTheRow() throws {
        let tray = try Self.source("Features/Bots/Chat/GoatBotTurnTraysView.swift")
        XCTAssertFalse(tray.contains("action(\"trash\""), "Delete sat right after Edit with no question")
    }

    // MARK: P0-19 Settings

    func testSettingsRemoveAndRevokeAllButtonsDoNotActOnTheFirstTap() throws {
        let hub = try Self.source("Features/Settings/Machines/SettingsHubNodesPage.swift")
        XCTAssertFalse(hub.contains("Task { await model.removeNode(node.id) }"))
        let byok = try Self.source("Features/Settings/Pages/SettingsLiveVoiceByokSection.swift")
        XCTAssertFalse(byok.contains("Task { await model.removeKey(for: entry.provider) }"))
        let account = try Self.source("Features/Settings/Account/SettingsAccountPage.swift")
        XCTAssertFalse(account.contains("Button(web.revokeAllLabel) { Task { await model.revokeAllWebSessions() } }"))
    }

    // MARK: P1-2 Bot Chat docks

    func testBotChatCardsAboveTheComposerDoNotEachCapThemselves() throws {
        let chat = try Self.source("Features/Bots/Chat/GoatBotChatView.swift")
        XCTAssertFalse(chat.contains("approvalsMaxHeight + 80"), "Four separate caps added up to more than the column")
    }
}

#if os(macOS)
extension Build26LiveVoiceWebRTCTests {
    // MARK: P0-05 Live Voice

    func testTheOverlayCloseButtonMinimizesARunningCall() async {
        let computer = Build26VoiceComputer([.geminiPcm])
        let call = makeCall(computer)
        await call.startBestPcmSession(target: computer.target)
        await wait("the call runs") { call.phase.isActiveSession }
        var minimized = 0
        let screen = Build25Screen(LiveVoiceV2OverlayView(
            controller: call, byokViewModel: LiveVoiceByokViewModel(client: computer, environmentID: "env-1"),
            target: computer.target, onMinimize: { minimized += 1 }, onDismiss: {}
        ), size: CGSize(width: 390, height: 844))
        defer { screen.close() }
        XCTAssertFalse(screen.labels.contains("Close Live Voice"), "During a call the header × folds it into the pill")
        XCTAssertEqual(screen.frames("Minimize Live Voice").count, 1, "\(screen.labels)")
        XCTAssertTrue(screen.press("Minimize Live Voice"))
        XCTAssertEqual(minimized, 1)
        XCTAssertTrue(call.phase.isActiveSession, "The call keeps running")
        await call.endSession()
    }

    func testThePillKeepsMuteAndEndApart() async {
        let computer = Build26VoiceComputer([.geminiPcm])
        let store = ThreadLiveVoiceSessionStore(audioManagerFactory: { Build26VoiceAudio() }, permissionAuthorizer: Build26Microphone())
        store.openOrResume(target: computer.target, computerName: "Mac Studio", client: computer)
        await wait("the call runs") { store.controller?.phase.isActiveSession == true }
        store.minimize()
        let screen = Build25Screen(LiveCallPillView(store: store).padding(16), size: CGSize(width: 390, height: 84))
        defer { screen.close() }
        guard let mute = screen.frames("Mute").first, let end = screen.frames("End call").first else {
            return XCTFail("\(screen.labels)")
        }
        XCTAssertGreaterThanOrEqual(end.minX - mute.maxX, 8, "Mute \(mute), End \(end)")
        await store.endAndDismiss()
    }
}
#endif
