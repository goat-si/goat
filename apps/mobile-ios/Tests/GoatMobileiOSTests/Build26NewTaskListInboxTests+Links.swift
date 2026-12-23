import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 26, lane 5: links in what an agent asks, pressed on a real window (I-23).
#if os(macOS)
extension Build26NewTaskListInboxTests {
    private static let linked = "[the plan](goat-thread://v1/thr_plan)"

    /// Presses across the whole screen until the linked thread opens, and answers with every thread that opened.
    private func opened(_ screen: Build24Window, _ size: CGSize, _ list: () -> [String]) throws -> [String] {
        for y in stride(from: CGFloat(4), to: size.height, by: 7) {
            for x in stride(from: CGFloat(20), to: size.width, by: 30) where !list().contains("thr_plan") {
                try screen.click(CGPoint(x: x, y: y))
            }
        }
        return list()
    }

    private func openedFromInbox(_ item: InboxDecisionItem) throws -> [String] {
        var threads: [String] = []
        let size = CGSize(width: 360, height: 300)
        let routes = InboxRoutes(
            openDecisionInbox: nil, openMachines: nil, openAddEnvironment: nil, openThread: { thread, _ in threads.append(thread) },
            machineFilterID: { nil }, answerUserInput: nil, answerSecretRequest: nil, respondHandoff: nil
        )
        let card = InboxExpandedBody(
            viewModel: InboxViewModel(), item: item, queue: [item], routes: routes,
            client: TestGoatCoreClient(), onRefresh: {}, onOpenThread: {}
        )
        let screen = Build24Window(card, size: size)
        defer { screen.close() }
        return try opened(screen, size) { threads }
    }

    func testALinkInAQuestionOpensItsThread() throws {
        let item = InboxDecisionItem(
            id: "q", threadID: "thr_own", kind: .userInput, title: "Go on?", summary: "", requiresBiometricApproval: false, machineID: Self.env,
            questions: [InboxQuestion(id: "q1", question: "\(Self.linked) is ready. Go on?")]
        )
        XCTAssertEqual(try openedFromInbox(item), ["thr_plan"])
    }

    func testALinkInADecisionOpensItsThread() throws {
        let item = InboxDecisionItem(
            id: "d", threadID: "thr_own", kind: .decision, title: "Ship?", summary: "", requiresBiometricApproval: false, machineID: Self.env,
            decision: InboxDurableDecision(title: "Ship?", context: "\(Self.linked) is ready.", options: [])
        )
        XCTAssertEqual(try openedFromInbox(item), ["thr_plan"])
    }

    func testALinkInThePastDecisionsOpensItsThreadAndTheRowOpensItsOwn() async throws {
        var threads: [String] = []
        let item = DecisionHistoryItem(
            id: "decision:thr_own:r1", title: "Ship?", context: "\(Self.linked) is ready.", status: .open, requiredProfile: "owner"
        )
        let model = DecisionHistoryViewModel(service: PreviewDecisionHistoryService(
            targets: DecisionHistoryTargets(hasPairedMachines: true, environments: [DecisionHistoryEnvironment(id: Self.env, label: "Studio")]),
            pagesByEnvironment: [Self.env: DecisionHistoryPage(items: [item])]
        ))
        await model.load()
        let size = CGSize(width: 360, height: 420)
        let screen = Build24Window(DecisionHistoryContent(viewModel: model, onOpenThread: { thread, _ in threads.append(thread) }), size: size)
        defer { screen.close() }
        let all = try opened(screen, size) { threads }
        XCTAssertEqual(Set(all), [HostScopedThreadID.format(environmentID: Self.env, threadID: "thr_own"), "thr_plan"])
    }
}
#endif
