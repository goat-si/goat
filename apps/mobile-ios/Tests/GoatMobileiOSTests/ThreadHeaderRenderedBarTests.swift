#if os(iOS)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// The phone's thread header in a real navigation bar. A plan a few points too wide makes iOS swap the whole cluster for its
/// own unnamed "More" button, which no arithmetic test can see, so these measure what iOS drew.
@available(iOS 26.0, *)
@MainActor
final class ThreadHeaderRenderedBarTests: XCTestCase {
    private static let items: [ThreadHeaderItem] = [
        .git, .files(disabled: false), .terminalButton(liveCount: 0, disabled: false), .threadActions,
    ]

    /// The header as ThreadDetailView builds it: one width for the title and the buttons, corrected by the window's reading.
    private struct Page: View {
        @State private var metrics: ThreadWindowMetrics?

        var body: some View {
            let width = metrics?.usableWidth ?? ThreadWindowMetrics.launchUsableWidth
            Color.clear
                .background { ThreadWindowMetricsReader(metrics: $metrics) }
                .toolbar {
                    ToolbarItem(placement: .topBarLeading) {
                        ThreadCompactTitle(
                            title: "Check the settings of the shared phone today", subtitle: "goat · studio",
                            width: ThreadHeaderLayout.titleWidth(usableWidth: width, actions: items.count)
                        )
                    }
                    .sharedBackgroundVisibility(.hidden)
                    ThreadHeaderToolbar(
                        items: items,
                        gitEntries: [ThreadMenuEntry(id: "review", title: "Review", action: .openReview)],
                        terminalEntries: [],
                        threadActionEntries: [ThreadMenuEntry(id: "files", title: "Files", action: .openFiles)],
                        tint: .primary, showsNewTask: false, usableWidth: width, onAction: { _ in }
                    )
                }
                .navigationBarTitleDisplayMode(.inline)
        }
    }

    private struct Root: View {
        @State private var path = [1]

        var body: some View {
            NavigationStack(path: $path) {
                Color.clear.navigationDestination(for: Int.self) { _ in Page() }
            }
        }
    }

    private func host(width: CGFloat) -> UIWindow {
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: width, height: 800))
        window.rootViewController = UIHostingController(rootView: Root())
        window.isHidden = false
        addTeardownBlock { @MainActor in
            window.isHidden = true
            window.rootViewController = nil
        }
        return window
    }

    private func views(in view: UIView) -> [UIView] {
        view.isHidden || view.alpha == 0 ? [] : [view] + view.subviews.flatMap { views(in: $0) }
    }

    /// The widest thing drawn in the bar's trailing part: the cluster's glass, or iOS's 46 pt "More" button.
    private func trailingWidth(in window: UIWindow) -> CGFloat {
        guard let bar = views(in: window).first(where: { $0 is UINavigationBar }) else { return 0 }
        return views(in: bar)
            .map { $0.convert($0.bounds, to: bar) }
            .filter { $0.minX > bar.bounds.width * 0.4 && $0.maxX <= bar.bounds.width }
            .map(\.width).max() ?? 0
    }

    private func expectCluster(slots: Int, in window: UIWindow, _ what: String, line: UInt = #line) async {
        let planned = ThreadHeaderCompactBudget.clusterWidth(slots: slots)
        var drawn: CGFloat = 0
        await waitUntilPolled("\(what): \(slots) buttons, \(planned) pt", timeout: .seconds(5), line: line) {
            window.layoutIfNeeded()
            drawn = trailingWidth(in: window)
            return abs(drawn - planned) < 1
        }
        XCTAssertEqual(drawn, planned, accuracy: 1, what, line: line)
    }

    func testEveryPhoneWidthDrawsOurOwnButtons() async {
        for (width, slots) in [(CGFloat(320), 2), (375, 4), (390, 4), (393, 4), (402, 4), (414, 4), (420, 4), (430, 4), (440, 4)] {
            let window = host(width: width)
            await expectCluster(slots: slots, in: window, "\(Int(width)) pt")
            XCTAssertGreaterThanOrEqual(ThreadHeaderLayout.titleWidth(usableWidth: width, actions: 4), ThreadHeaderCompactBudget.minTitleWidth)
        }
    }

    func testAResizedWindowGetsItsButtonsBack() async {
        let window = host(width: 440)
        await expectCluster(slots: 4, in: window, "440 pt")
        for (width, slots) in [(CGFloat(320), 2), (402, 4), (320, 2), (375, 4)] {
            window.frame.size.width = width
            await expectCluster(slots: slots, in: window, "resized to \(Int(width)) pt")
        }
    }

    func testThe402PointTitleUsesTheRoomTheButtonsLeave() {
        // Build 33 left this title about 100 pt; 402 less Back, margins, gaps and the 154 pt cluster is 148.
        XCTAssertGreaterThanOrEqual(ThreadHeaderLayout.titleWidth(usableWidth: 402, actions: 4), 144)
    }
}
#endif
