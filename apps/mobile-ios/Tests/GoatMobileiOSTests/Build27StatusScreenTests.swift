#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Build 27: the status line's sheet and its place among the other bars, laid out as on a phone (audit 4.7). Needs a simulator.
@MainActor
final class Build27StatusScreenTests: XCTestCase {
    private final class Frames { var all: [String: CGRect] = [:] }

    private func host(_ root: some View, top: CGFloat = 0, bottom: CGFloat = 0) -> UIWindow {
        let controller = UIHostingController(rootView: root.environment(\.goatPalette, .light).environment(\.locale, Locale(identifier: "en")))
        controller.additionalSafeAreaInsets = UIEdgeInsets(top: top, left: 0, bottom: bottom, right: 0)
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 393, height: 852))
        window.rootViewController = controller
        window.makeKeyAndVisible()
        let end = Date().addingTimeInterval(0.6)
        repeat {
            controller.view.setNeedsLayout()
            controller.view.layoutIfNeeded()
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        } while Date() < end
        return window
    }

    private static func scrollViews(in view: UIView) -> [UIScrollView] { ((view as? UIScrollView).map { [$0] } ?? []) + view.subviews.flatMap(scrollViews) }

    private func screen() async -> ThreadDetailViewModel {
        let vm = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: PreviewGoatCoreClient())
        await vm.load()
        return vm
    }

    private let thread = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain")

    /// Background work, and nothing that asks the host.
    private func busyModel() -> ThreadFloatingControlModel {
        let model = ThreadFloatingControlModel(stopStore: ThreadBackgroundStopStore())
        model.backgroundWork = ThreadBackgroundWork(
            items: [.init(taskID: "cmd", kind: .command, label: "pnpm test", description: nil, childThreadID: nil, waiting: false)],
            parentBusy: false, canOperateThread: true, delegatesChildStopToParent: false
        )
        return model
    }

    func testTheSheetHasTheWholeGoal() async throws {
        let vm = await screen()
        func height(_ objective: String) throws -> CGFloat {
            vm.turnControl.control.goal = ThreadProviderGoalSnapshot(objective: objective, status: "active", tokensUsed: nil, timeUsedSeconds: nil, checks: nil)
            let window = host(ThreadStatusSheet(viewModel: vm, floating: busyModel(), thread: thread, destinations: ThreadChromeDestinations()))
            defer { window.isHidden = true }
            return try XCTUnwrap(Self.scrollViews(in: window).map(\.contentSize.height).max())
        }
        let long = String(String(repeating: "Ship the build without a blank feed. ", count: 60).prefix(2_000))
        XCTAssertEqual(long.count, 2_000)
        let font = UIFont.preferredFont(forTextStyle: .subheadline)
        func text(_ words: String) -> CGFloat {
            (words as NSString).boundingRect(
                with: CGSize(width: 353, height: CGFloat.greatestFiniteMagnitude), options: [.usesLineFragmentOrigin], attributes: [.font: font], context: nil
            ).height
        }
        let grown = try height(long) - height("Ship it")
        XCTAssertGreaterThan(text(long), 300)
        XCTAssertGreaterThanOrEqual(grown, (text(long) - text("Ship it")) * 0.95, "no line of the goal is cut")
    }

    /// The thread waits for an approval while a goal is set and work goes on in the background.
    func testAnApprovalStaysReachableWithEveryBarOpen() async throws {
        let thread = thread
        let floating = busyModel()
        let approval = ThreadMessageItem(
            id: "approval", role: .assistant, authorLabel: "GOAT", body: "May I push?", timestampLabel: "", isStreaming: false,
            inlineApproval: ThreadInlineApprovalCard(
                decisionID: "dec-1", title: "Run git push", summary: "Pushes the branch to origin.", requiresBiometricApproval: false
            )
        )
        let client = PreviewGoatCoreClient(snapshot: TestGoatCoreClient.sampleSnapshot, page2Threads: [], messagesByThreadID: ["thr-keychain": [approval]])
        let vm = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: client)
        await vm.load()
        XCTAssertEqual(ThreadPendingRequests.approvals(in: vm.messages).count, 1)
        vm.turnControl.control.goal = ThreadProviderGoalSnapshot(
            objective: String(repeating: "Ship it. ", count: 40), status: "active", tokensUsed: 433_000, timeUsedSeconds: 2_160, checks: 2
        )
        func layOut(keyboard: CGFloat) -> [String: CGRect] {
            let frames = Frames()
            func note(_ name: String, _ view: some View) -> some View {
                view.onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { frames.all[name] = $0 }
            }
            let root = ThreadComposerColumn {
                note("feed", Color.gray.frame(maxWidth: .infinity, maxHeight: .infinity))
            } pending: {
                ThreadTurnNoticesView(viewModel: vm)
                note("approval", ThreadPendingRequestsView(viewModel: vm))
            } composer: {
                note("composer", VStack(spacing: 0) {
                    ThreadStatusLineMount(viewModel: vm, floating: floating, thread: thread, isDraft: false, destinations: ThreadChromeDestinations())
                    ThreadComposerBarView(viewModel: vm, onMessageSent: {})
                })
            }
            // The window has the status bar and the home indicator. The header and the keyboard come on top.
            let window = host(root, top: 44, bottom: keyboard)
            window.isHidden = true
            return frames.all
        }
        for keyboard: CGFloat in [0, 302] {
            let frames = layOut(keyboard: keyboard)
            let card = try XCTUnwrap(frames["approval"]), composer = try XCTUnwrap(frames["composer"]), feed = try XCTUnwrap(frames["feed"])
            XCTAssertGreaterThan(card.height, 60)
            XCTAssertGreaterThanOrEqual(card.minY, 44, "below the header, keyboard \(keyboard)")
            XCTAssertLessThanOrEqual(card.maxY, composer.minY + 0.5, "its buttons, at its end, are not covered, keyboard \(keyboard), \(frames)")
            XCTAssertLessThanOrEqual(composer.maxY, 852 - keyboard, "the composer stays above the keyboard")
            if keyboard == 0 { XCTAssertGreaterThanOrEqual(feed.height, 120, "the conversation stays readable") }
        }
    }
}
#endif
