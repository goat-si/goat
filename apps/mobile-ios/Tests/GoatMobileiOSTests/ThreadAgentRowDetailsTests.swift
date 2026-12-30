import XCTest
@testable import GoatMobileiOSCore

final class ThreadAgentsRowDetailsTests: XCTestCase {
    func testMemoryLimitAndCurrentAccessMatchRN() {
        XCTAssertNil(ThreadAgentRowDetails().memoryLabel)
        XCTAssertEqual(ThreadAgentRowDetails(memoryGrantCeiling: "read_write").memoryLabel, "Memory limit: read & write")
        XCTAssertEqual(ThreadAgentRowDetails(memoryGrantCeiling: "read_write", currentMemoryAccess: "none", currentMemoryReason: "environment_off").memoryLabel,
                       "Memory limit: read & write · Allowed now: None (Agent memory access is off)")
        XCTAssertEqual(ThreadAgentRowDetails(currentMemoryAccess: "read").memoryLabel, "Memory limit: none · Allowed now: Read only")
    }

    /// RN shows "Not reported" when no model is known, so the metadata line is never a bare icon
    /// (subagentDisplay.ts:79-83, SubagentRow.tsx:213-225).
    func testAnAgentWithoutAModelSaysNotReported() {
        XCTAssertEqual(agentMetadataLabel(nil), "Not reported")
        XCTAssertEqual(agentMetadataLabel("  "), "Not reported")
        XCTAssertEqual(agentMetadataLabel("Codex · High"), "Codex · High")
    }
}

