import CoreGraphics
import XCTest
@testable import GoatMobileiOSCore

final class Wave11ARemoteBrowserPressParityTests: XCTestCase {
    func testTwoPressesAreSingleClicksAndDragDoesNotScroll() {
        var touch = RemoteBrowserGestureInterpreter()
        _ = touch.began(at: .zero, time: 0)
        XCTAssertEqual(touch.ended(at: .zero, time: 0), [.click(x: 0, y: 0, clickCount: 1)])
        _ = touch.began(at: .zero, time: 0.1)
        XCTAssertEqual(touch.ended(at: .zero, time: 0.1), [.click(x: 0, y: 0, clickCount: 1)])
        _ = touch.began(at: .zero, time: 0.2)
        XCTAssertEqual(touch.changed(to: CGPoint(x: 20, y: 0), time: 0.3), [])
        XCTAssertEqual(touch.ended(at: CGPoint(x: 20, y: 0), time: 0.3), [])
    }

    func testCancelledPressAndMovementOutsideSlopDoNotClick() {
        var touch = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(touch.ended(at: .zero, time: 0), [])
        _ = touch.began(at: .zero, time: 0)
        touch.cancel()
        XCTAssertEqual(touch.ended(at: .zero, time: 0), [])
        _ = touch.began(at: .zero, time: 0)
        _ = touch.changed(to: CGPoint(x: 8, y: 0), time: 0)
        XCTAssertEqual(touch.ended(at: .zero, time: 0), [])
    }

    func testLongTextIsSentToHost() {
        let text = String(repeating: "a", count: 10_001)
        XCTAssertEqual(RemoteBrowserInputFactory.text(text), .success(.text(text)))
    }
}
