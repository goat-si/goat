import CoreGraphics
import Observation
import XCTest
@testable import GoatMobileiOSCore

/// Which keyboard shows hide the bottom tabs. The turns' frames were recorded on an iPhone with a 402 x 874 screen (iOS 27.3
/// Simulator). The bar of a hardware keyboard and the small screen are calculated.
@MainActor
final class WorkspaceKeyboardStateTests: XCTestCase {
    private static let portrait = CGRect(x: 0, y: 0, width: 402, height: 874)
    private static let landscape = CGRect(x: 0, y: 0, width: 874, height: 402)

    private func show(_ keyboard: WorkspaceKeyboardState, _ endFrame: CGRect, on screen: CGRect) {
        keyboard.handle(.willShow, endFrame: endFrame, screen: screen)
        keyboard.handle(.didShow, endFrame: endFrame, screen: screen)
    }

    func testAShowWithoutAKeyboardLeavesTheTabs() {
        let shows: [(CGRect, CGRect)] = [
            (CGRect(x: 0, y: 402, width: 874, height: 0), Self.landscape),
            (CGRect(x: 0, y: 874, width: 402, height: 0), Self.portrait),
            // The hidden keyboard's landscape frame, reported on the portrait screen.
            (CGRect(x: 0, y: 402, width: 402, height: 224), Self.portrait),
            (CGRect(x: 0, y: 402, width: 402, height: 328), Self.portrait),
            // Below the screen, and beside it while a page slides away.
            (CGRect(x: 0, y: 402, width: 874, height: 224), Self.landscape),
            (CGRect(x: 402, y: 650, width: 402, height: 224), Self.portrait),
        ]
        for (endFrame, screen) in shows {
            let keyboard = WorkspaceKeyboardState()
            show(keyboard, endFrame, on: screen)
            XCTAssertFalse(keyboard.isVisible, "\(endFrame) on \(screen.size)")
        }
    }

    func testAKeyboardOnTheScreenHidesTheTabs() {
        let shows: [(CGRect, CGRect)] = [
            (CGRect(x: 0, y: 546, width: 402, height: 328), Self.portrait),
            (CGRect(x: 0, y: 178, width: 874, height: 224), Self.landscape),
            // Only the bar above a hardware keyboard.
            (CGRect(x: 0, y: 805, width: 402, height: 69), Self.portrait),
        ]
        for (endFrame, screen) in shows {
            let keyboard = WorkspaceKeyboardState()
            show(keyboard, endFrame, on: screen)
            XCTAssertTrue(keyboard.isVisible, "\(endFrame) on \(screen.size)")
            keyboard.handle(.didHide)
            XCTAssertFalse(keyboard.isVisible)
        }
    }

    /// The same old frame on an iPhone SE with Display Zoom would reach the bottom edge. Nothing has the focus then.
    func testAnOldFrameOnASmallScreenLeavesTheTabs() {
        let screen = CGRect(x: 0, y: 0, width: 320, height: 568)
        let endFrame = CGRect(x: 0, y: 320, width: 320, height: 253)
        XCTAssertTrue(WorkspaceKeyboardState.isDocked(endFrame, on: screen), "the frame alone does not tell")
        let keyboard = WorkspaceKeyboardState()
        keyboard.handle(.willShow, endFrame: endFrame, screen: screen, isTyping: false)
        keyboard.handle(.didShow, endFrame: endFrame, screen: screen, isTyping: false)
        XCTAssertFalse(keyboard.isVisible)
    }

    /// While someone types, a turn hides the keyboard and shows it again in several steps.
    func testAKeyboardThatStaysUpThroughTurnsKeepsTheTabsAway() {
        let keyboard = WorkspaceKeyboardState()
        show(keyboard, CGRect(x: 0, y: 546, width: 402, height: 328), on: Self.portrait)

        keyboard.handle(.didHide)
        show(keyboard, CGRect(x: 0, y: 74, width: 402, height: 328), on: Self.landscape)
        show(keyboard, CGRect(x: 0, y: 178, width: 874, height: 224), on: Self.landscape)
        XCTAssertTrue(keyboard.isVisible, "landscape")

        keyboard.handle(.didHide)
        show(keyboard, CGRect(x: 0, y: 650, width: 402, height: 224), on: Self.portrait)
        show(keyboard, CGRect(x: 0, y: 546, width: 402, height: 328), on: Self.portrait)
        XCTAssertTrue(keyboard.isVisible, "portrait")
    }

    func testAShowWithoutAFrameCounts() {
        let keyboard = WorkspaceKeyboardState()
        keyboard.handle(.willShow)
        XCTAssertTrue(keyboard.isVisible)
    }

    /// The dock is drawn again only when the keyboard comes or goes.
    func testRepeatedShowsDoNotRedrawTheDock() {
        let keyboard = WorkspaceKeyboardState()
        let frame = CGRect(x: 0, y: 546, width: 402, height: 328)
        show(keyboard, frame, on: Self.portrait)
        let redraw = expectation(description: "the dock is drawn again")
        redraw.isInverted = true
        withObservationTracking { _ = keyboard.isVisible } onChange: { redraw.fulfill() }
        show(keyboard, frame, on: Self.portrait)
        wait(for: [redraw], timeout: 0.1)
    }
}
