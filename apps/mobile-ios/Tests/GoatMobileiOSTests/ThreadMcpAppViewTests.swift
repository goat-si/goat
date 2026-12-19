import XCTest
@testable import GoatMobileiOSCore

final class ThreadMcpAppViewTests: XCTestCase {
    func testHeightClampAndCrashRecovery() {
        XCTAssertEqual(ThreadMcpAppViewState.height(20), 80)
        XCTAssertEqual(ThreadMcpAppViewState.height(999), 420)
        XCTAssertEqual(ThreadMcpAppViewState.height(120), 120)
        XCTAssertEqual(ThreadMcpAppViewState.height(.nan), 320)
        var state = ThreadMcpAppViewState()
        XCTAssertTrue(state.processTerminated())
        XCTAssertFalse(state.processTerminated())
    }
}
