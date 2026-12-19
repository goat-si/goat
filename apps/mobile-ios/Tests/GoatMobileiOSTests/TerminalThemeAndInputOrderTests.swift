import XCTest
@testable import GoatMobileiOSCore

/// Terminal theme and input order against RN (`terminalTheme.ts`, `ThreadTerminalRouteScreen.tsx:739-742`).
@MainActor
final class TerminalThemeAndInputOrderTests: XCTestCase {
    func testThemeFollowsTheAppAppearance() {
        let light = TerminalThemeSpec.make(dark: false)
        let dark = TerminalThemeSpec.make(dark: true)
        XCTAssertEqual(light.background, "#f5f6f8")
        XCTAssertEqual(light.foreground, "#15171b")
        XCTAssertEqual(light.cursor, "#115ea6")
        XCTAssertEqual(dark.background, "#101114")
        XCTAssertEqual(dark.cursor, "#83c1ff")
        XCTAssertEqual(light.appearanceScheme, "light")
        XCTAssertEqual(light.palette.count, 16)
    }

    func testGhosttyConfigMatchesRNFormat() {
        let lines = TerminalThemeSpec.make(dark: true).ghosttyConfig.split(separator: "\n").map(String.init)
        XCTAssertEqual(Array(lines.prefix(4)), [
            "background = #101114", "foreground = #f1f2f5", "cursor-color = #83c1ff", "cursor-text = #101114",
        ])
        XCTAssertEqual(lines[4], "palette = 0=#141415")
        XCTAssertEqual(lines.count, 20)
    }

    func testQueuedInputRunsInOrderEvenWhenAnEarlierWriteIsSlow() async {
        let model = TerminalViewModel(threadID: "t1", client: PreviewGoatCoreClient())
        var order: [String] = []
        model.enqueueInput {
            try? await Task.sleep(nanoseconds: 50_000_000) // discipline-allow: test-fixed-sleep an in-process slow write, no child process or deadline
            order.append("modifier")
        }
        model.enqueueInput { order.append("typed") }
        await model.drainInput()
        XCTAssertEqual(order, ["modifier", "typed"])
    }

    func testQueuedInputIsDroppedWhenTheTerminalChanges() async {
        let model = TerminalViewModel(threadID: "t1", client: PreviewGoatCoreClient())
        await model.loadRoute()
        XCTAssertTrue(model.access.canOperate)
        let sessions = model.snapshot?.sessions.map(\.sessionID) ?? []
        guard sessions.count >= 2, let first = model.activeSession?.sessionID,
              let other = sessions.first(where: { $0 != first }) else {
            return XCTFail("the preview needs two terminals")
        }
        var ran: [String] = []
        var dropped = 0
        model.enqueueInput {
            ran.append("slow write")
            await model.openSession(other)
        }
        model.enqueueInput(onDropped: { dropped += 1 }) { ran.append("typed for the first terminal") }
        await model.drainInput()
        XCTAssertEqual(model.activeSession?.sessionID, other)
        XCTAssertEqual(ran, ["slow write"])
        XCTAssertEqual(dropped, 1)
    }

    /// A stalled write must not let typed input pile up without end: past the limit, input is refused with the
    /// queue-full banner, and the queue takes input again once it drains.
    func testInputQueueRefusesWorkPastItsLimitAndRecovers() async {
        let model = TerminalViewModel(threadID: "t1", client: PreviewGoatCoreClient())
        var release: CheckedContinuation<Void, Never>?
        var ran = 0
        var dropped = 0
        model.enqueueInput { await withCheckedContinuation { release = $0 } }
        for _ in 1..<TerminalViewModel.inputQueueLimit {
            model.enqueueInput(onDropped: { dropped += 1 }) { ran += 1 }
        }
        XCTAssertNil(model.bannerMessage)
        model.enqueueInput(onDropped: { dropped += 1 }) { ran += 1 }
        XCTAssertEqual(dropped, 1, "work past the limit is refused at once")
        XCTAssertEqual(model.bannerMessage, "Terminal input queue is full.")
        while release == nil { await Task.yield() }
        release?.resume()
        await model.drainInput()
        XCTAssertEqual(ran, TerminalViewModel.inputQueueLimit - 1)
        model.enqueueInput { ran += 1 }
        await model.drainInput()
        XCTAssertEqual(ran, TerminalViewModel.inputQueueLimit)
    }
}
