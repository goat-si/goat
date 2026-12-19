import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit

/// On the simulator: the handle reads and restores the exact offset of a plain SwiftUI List.
@MainActor
final class ThreadsScrollRestoreTests: XCTestCase {
    func testListOffsetIsReadAndRestoredExactly() throws {
        let handle = ThreadsScrollOffsetHandle()
        let list = List(0..<200, id: \.self) { index in
            Text("Row \(index)").frame(height: 44).threadsScrollOffset(handle)
        }
        .listStyle(.plain)
        let controller = UIHostingController(rootView: list)
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        window.rootViewController = controller
        window.makeKeyAndVisible()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.6))
        XCTAssertEqual(try XCTUnwrap(handle.offset), 0, accuracy: 1)
        handle.restore(777)
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.3))
        XCTAssertEqual(try XCTUnwrap(handle.offset), 777, accuracy: 1)
        handle.restore(0)
        XCTAssertEqual(try XCTUnwrap(handle.offset), 0, accuracy: 1)
        window.isHidden = true
    }
}
#endif
