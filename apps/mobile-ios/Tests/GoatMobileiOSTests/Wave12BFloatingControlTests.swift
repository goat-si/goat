import Foundation
import XCTest

@testable import GoatMobileiOSCore

final class Wave12BFloatingControlTests: XCTestCase {
    private func pill(_ label: String) -> AgentPillSegment {
        AgentPillSegment(label: label, accessibilityLabel: label)
    }

    private func stop(disabled: Bool = false) -> FloatingStopAction {
        FloatingStopAction(label: "Stop", accessibilityLabel: "Stop working", disabled: disabled)
    }

    func testVisibleSegmentsFollowRNOrderAndOmitEmpty() {
        let full = FloatingControlState(
            devicePreviewCount: 1,
            browserTabCount: 3,
            agents: pill("2/4"),
            queuedCount: 2,
            stop: stop(),
            showsScrollToEnd: true
        )
        XCTAssertEqual(full.visibleSegments, [
            .devicePreview(1),
            .browserPreview(3),
            .agents(pill("2/4")),
            .queued(2),
            .stop(stop()),
        ])
        XCTAssertTrue(full.hasCapsule)
        XCTAssertTrue(full.showsScrollToEnd)

        let empty = FloatingControlState(showsScrollToEnd: true)
        XCTAssertEqual(empty.visibleSegments, [])
        XCTAssertFalse(empty.hasCapsule)

        let zeros = FloatingControlState(devicePreviewCount: 0, browserTabCount: 0, queuedCount: 0, stop: nil)
        XCTAssertEqual(zeros.visibleSegments, [])
        XCTAssertFalse(zeros.hasCapsule)

        let onlyStop = FloatingControlState(stop: stop(disabled: true))
        XCTAssertEqual(onlyStop.visibleSegments, [.stop(stop(disabled: true))])
        guard case .stop(let action) = onlyStop.visibleSegments.first else {
            XCTFail("missing stop")
            return
        }
        XCTAssertTrue(action.disabled)
        XCTAssertEqual(action.label, "Stop")
    }

    func testPreviewCompactTruthTableAndHasCapsule() {
        let alone = FloatingControlState(devicePreviewCount: 1)
        XCTAssertFalse(alone.previewCompact(hasStatus: false))
        XCTAssertTrue(alone.previewCompact(hasStatus: true))
        XCTAssertTrue(alone.hasCapsule)

        let browser = FloatingControlState(browserTabCount: 2)
        XCTAssertFalse(browser.previewCompact(hasStatus: false))

        let both = FloatingControlState(devicePreviewCount: 1, browserTabCount: 1)
        XCTAssertTrue(both.previewCompact(hasStatus: false))

        let agents = FloatingControlState(devicePreviewCount: 1, agents: pill("1/1"))
        XCTAssertTrue(agents.previewCompact(hasStatus: false))

        let queue = FloatingControlState(browserTabCount: 1, queuedCount: 2)
        XCTAssertTrue(queue.previewCompact(hasStatus: false))

        let neither = FloatingControlState()
        XCTAssertFalse(neither.previewCompact(hasStatus: false))
        XCTAssertTrue(neither.previewCompact(hasStatus: true))
        XCTAssertFalse(neither.hasCapsule)
    }

    func testStopInkOnlyWhenPressedAndEnabled() {
        XCTAssertEqual(AgentCapsuleStopStyle.foreground(isPressed: true, isEnabled: true), .danger)
        XCTAssertEqual(AgentCapsuleStopStyle.foreground(isPressed: true), .danger)
        XCTAssertEqual(AgentCapsuleStopStyle.foreground(isPressed: true, isEnabled: false), .foreground)
        XCTAssertEqual(AgentCapsuleStopStyle.foreground(isPressed: false, isEnabled: true), .foreground)
        XCTAssertEqual(AgentCapsuleStopStyle.foreground(isPressed: false, isEnabled: false), .foreground)
        XCTAssertEqual(SubagentCapsuleChrome.resolve(isIOS26: true), .liquidGlass)
        XCTAssertEqual(SubagentCapsuleChrome.resolve(isIOS26: false), .frostedFallback)
    }
}
