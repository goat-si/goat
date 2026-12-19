import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Wave 12A-iOS pure RN rules (plan T12, T13, T14, T17).
final class Wave12AGoatBotFullRulesTests: XCTestCase {
    // T12
    func testApprovalPresentationMatchesRN() {
        let plain = goatBotApprovalPresentation(GoatBotApproval(requestID: "r1", threadTitle: "t", requestKind: .fileChange))
        XCTAssertEqual(plain.badge, "Approval needed")
        XCTAssertEqual(plain.title, "Change files")
        XCTAssertEqual(plain.options.map(\.label), ["Allow once", "Allow session", "Decline"])
        XCTAssertEqual(plain.options.filter(\.isPrimary).map(\.decision), [.accept])

        let singleCall = goatBotApprovalPresentation(
            GoatBotApproval(requestID: "r2", threadTitle: "t", requestKind: .command, detail: "Run this code cell")
        )
        XCTAssertEqual(singleCall.options.map(\.label), ["Allow once", "Decline"])

        let signIn = goatBotApprovalPresentation(GoatBotApproval(requestID: "r3", threadTitle: "t", requestKind: .permission, appName: "Sign in"))
        XCTAssertEqual([signIn.badge, signIn.title], ["Sign-in required", "Sign in"])
        XCTAssertEqual(signIn.options.map(\.label), ["Continue", "Cancel"])

        let paused = goatBotApprovalPresentation(
            GoatBotApproval(requestID: "cua_1", threadTitle: "t", requestKind: .permission, detail: "Paused, you used the screen")
        )
        XCTAssertEqual([paused.badge, paused.title], ["Computer use paused", "Resume computer use"])
        XCTAssertEqual(paused.options.map(\.label), ["Resume", "Keep paused"])

        let permission = goatBotApprovalPresentation(
            GoatBotApproval(requestID: "cua_2", threadTitle: "t", requestKind: .permission, detail: "Grant Accessibility access")
        )
        XCTAssertEqual(permission.title, "Permission required")
        XCTAssertEqual(permission.options.map(\.label), ["Check again", "Not now"])

        let computer = goatBotApprovalPresentation(
            GoatBotApproval(requestID: "r4", threadTitle: "t", requestKind: .command, appName: "Computer use: Safari")
        )
        XCTAssertEqual([computer.badge, computer.title], ["Computer use approval", "Safari"])

        let server = GoatBotApproval(
            requestID: "r5",
            threadTitle: "",
            requestKind: .command,
            options: [
                GoatBotApprovalOption(decision: .acceptForSession, label: "Always"),
                GoatBotApprovalOption(decision: .accept, label: "Once", warning: "Runs as root"),
            ]
        )
        let serverPresentation = goatBotApprovalPresentation(server)
        XCTAssertEqual(serverPresentation.options.map(\.label), ["Always", "Once"], "server options win")
        XCTAssertEqual(serverPresentation.options.map(\.isPrimary), [false, true], "only accept is primary")
        XCTAssertEqual(serverPresentation.warning, "Runs as root")
        XCTAssertEqual(server.heading, "Approval from this chat")
    }

    func testApprovalTextCutsTheMiddleLikeRN() {
        let text = String(repeating: "a", count: 12) + String(repeating: "b", count: 6)
        let cut = GoatBotApprovalText(text, limit: 10, tailLength: 4)
        XCTAssertEqual(cut.head, "aaaaaa")
        XCTAssertEqual(cut.tail, "bbbb")
        XCTAssertEqual(cut.hiddenLength, 8)
        XCTAssertEqual(cut.hiddenNote, "… 8 characters in the middle are not shown. The text ends with:")
        XCTAssertNil(GoatBotApprovalText("short").hiddenNote)
    }

    // T13
    func testGroupingStampsAndRunShapes() {
        let clock = GoatBotFullFixtures.clock
        let start = GoatBotFullFixtures.referenceDate
        func row(_ id: String, _ kind: GoatBotChatRowKind, _ minutes: Double, proactive: Bool = false) -> GoatBotChatRow {
            GoatBotChatRow(id: id, kind: kind, text: id, createdAt: start.addingTimeInterval(minutes * 60), isProactive: proactive)
        }
        let items = goatBotFeedItems(
            [
                row("u1", .user, 0),
                row("b1", .bot, 1),
                row("b2", .bot, 2),
                row("b3", .bot, 8),
                row("b4", .bot, 30),
                row("b5", .bot, 31, proactive: true),
                row("a1", .artifact(GoatBotFullFixtures.artifact), 32),
            ],
            calendar: clock.calendar
        )
        let summary = items.map { item -> String in
            switch item {
            case .dayStamp: return "stamp"
            case .row(let row, let position): return "\(row.id):\(position)"
            }
        }
        XCTAssertEqual(summary, [
            "stamp", "u1:single",
            "b1:first", "b2:last",
            "b3:single",
            "stamp", "b4:single",
            "b5:first", "a1:last",
        ])
        XCTAssertEqual(GoatBotGroupPosition.first.rowGap, 16)
        XCTAssertEqual(GoatBotGroupPosition.middle.rowGap, 4)

        let runs = GoatBotFullFixtures.home(botID: "bot-goat").routines[0].recentRuns
        XCTAssertEqual(runs.map(\.shape), [.filledCircle, .bar, .filledSquare, .hollowSquare])
        XCTAssertEqual(runs.map(\.word), ["completed", "no update", "dispatch failed", "cancelled"])
        XCTAssertEqual(GoatBotRoutineRun(firingID: "x", status: "running", requestedAt: start).shape, .hollowDiamond)
        XCTAssertEqual(goatBotRunPanelText(runs[2], isNewest: false, lastRunError: nil, botName: "GOAT Bot"), "This run didn't reach GOAT Bot.")
        XCTAssertEqual(goatBotRunPanelText(runs[1], isNewest: false, lastRunError: nil, botName: "GOAT Bot"), "No update")
    }

    func testRoutineCopyMatchesRN() {
        let now = GoatBotFullFixtures.referenceDate
        let routines = GoatBotFullFixtures.home(botID: "bot-goat").routines
        XCTAssertEqual(routines[0].schedule.label, "Weekdays at 08:00")
        XCTAssertEqual(routines[1].schedule.label, "Every 30 min")
        XCTAssertEqual(routines[2].schedule.label, "On webhook")
        XCTAssertEqual(routines[0].nextRunText(now: now), "Next run in 22h")
        XCTAssertEqual(routines[1].nextRunText(now: now), "Next run in 12m")
        XCTAssertEqual(routines[2].nextRunText(now: now), "Listening")
        XCTAssertEqual(routines[3].nextRunText(now: now), "Paused")
        XCTAssertEqual(routines[1].lastRunText(now: now), "Last run 18m ago · failed: lidge runner offline")
        XCTAssertTrue(routines[1].lastFailed)
        XCTAssertEqual(routines[3].lastRunText(now: now), "Not run yet")
        XCTAssertEqual(routines[2].webhookNote, "Deliveries to the webhook URL start this routine.")
        XCTAssertEqual(routines[0].switchAccessibilityLabel, "Pause Morning briefing")
        XCTAssertEqual(goatBotSortedRoutines(routines.reversed()).map(\.id), ["rt-ci", "rt-brief", "rt-hook", "rt-weekly"])
        XCTAssertEqual(GoatBotRoutineCopy.emptyNext(botName: "GOAT Bot", canDraft: true),
                       "Ask GOAT Bot in chat to set up a routine, or start with New routine.")
    }

    // T14
    func testChannelStatusCopy() {
        let slack = GoatBotChannelConnection(id: "s", kind: .slack, isConnected: true)
        let discord = GoatBotChannelConnection(id: "d", kind: .discord, isConnected: false)
        XCTAssertEqual(goatBotChannelsStatusText(.ready([])), "Connect Slack, Discord, or Telegram")
        XCTAssertEqual(goatBotChannelsStatusText(.ready([discord])), "1 channel configured")
        XCTAssertEqual(goatBotChannelsStatusText(.ready([discord, discord])), "2 channels configured")
        XCTAssertEqual(goatBotChannelsStatusText(.ready([slack, discord])), "1 connected")
        XCTAssertEqual(goatBotChannelsStatusText(.ready([slack, slack])), "2 connected")
        XCTAssertEqual(goatBotChannelsStatusText(.checking), "Checking...")
        XCTAssertEqual(goatBotChannelsStatusText(.offline), "Computer offline")
        XCTAssertEqual(goatBotChannelsStatusText(.unreadable), "Couldn't read channel settings")
        XCTAssertFalse(goatBotChannelsHasAny(.ready([])))
        XCTAssertTrue(goatBotChannelsHasAny(.ready([discord])))
        XCTAssertEqual(GoatBotLegacySlackStatus.desktopOnly.label, "Set up in the desktop app")
        XCTAssertTrue(GoatBotLegacySlackStatus.off.isConfigured)
        XCTAssertFalse(GoatBotLegacySlackStatus.notSetUp.isConfigured)
        XCTAssertEqual(GoatBotNeedsYouCopy.title(count: 2), "Needs you · 2")
        XCTAssertEqual(GoatBotNeedsYouCopy.offline(computer: "mac-studio"), "Needs you · unavailable while mac-studio is offline")
    }

    // T17
    func testGoatBotFullSourcesPassNativeDesignGate() throws {
        let folder = NativeDesignGateTests.sourcesDirectory.appendingPathComponent("Features/GoatBotFull", isDirectory: true)
        let files = try FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "swift" }
        XCTAssertGreaterThanOrEqual(files.count, 15)
        var violations: [String] = []
        for file in files {
            let text = try String(contentsOf: file, encoding: .utf8)
            violations += try NativeDesignGateTests.violations(in: text, path: file.lastPathComponent)
            XCTAssertLessThanOrEqual(text.components(separatedBy: "\n").count, 600, "\(file.lastPathComponent) passes the 600-line cap")
            XCTAssertFalse(text.contains("statusOnline"), "\(file.lastPathComponent): no green status dots (artifact rows stay monochrome)")
        }
        XCTAssertEqual(violations, [])
    }
}

