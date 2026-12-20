import XCTest
@testable import GoatMobileiOSCore

final class ThreadMcpAppEnvironmentTests: XCTestCase {
    func testEnvironmentFallbackAndEmpty() {
        XCTAssertEqual(threadMcpEnvironmentID(machineID: "live", summaryMachineID: "summary"), "live")
        XCTAssertEqual(threadMcpEnvironmentID(machineID: nil, summaryMachineID: "summary"), "summary")
        XCTAssertNil(threadMcpEnvironmentID(machineID: nil, summaryMachineID: ""))
        XCTAssertNil(threadMcpEnvironmentID(machineID: "", summaryMachineID: "summary"))
    }
}
