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

    /// RN SubagentStatusDot.tsx:6-18: adaptive sky, emerald and rose (600 in Light, 400 in Dark), whatever the
    /// theme accent is; stopped uses the muted foreground (nil here).
    func testAgentToneColorsAreRNAdaptiveValuesIndependentOfThemeAccent() {
        XCTAssertEqual(agentToneHex(.working, dark: false), GoatHexColor(hex: 0x0284C7))
        XCTAssertEqual(agentToneHex(.working, dark: true), GoatHexColor(hex: 0x38BDF8))
        XCTAssertEqual(agentToneHex(.completed, dark: false), GoatHexColor(hex: 0x059669))
        XCTAssertEqual(agentToneHex(.completed, dark: true), GoatHexColor(hex: 0x34D399))
        XCTAssertEqual(agentToneHex(.failed, dark: false), GoatHexColor(hex: 0xE11D48))
        XCTAssertEqual(agentToneHex(.failed, dark: true), GoatHexColor(hex: 0xFB7185))
        XCTAssertNil(agentToneHex(.stopped, dark: false))
    }

    /// RN shows "Not reported" when no model is known, so the metadata line is never a bare icon
    /// (subagentDisplay.ts:79-83, SubagentRow.tsx:213-225).
    func testAnAgentWithoutAModelSaysNotReported() {
        XCTAssertEqual(agentMetadataLabel(nil), "Not reported")
        XCTAssertEqual(agentMetadataLabel("  "), "Not reported")
        XCTAssertEqual(agentMetadataLabel("Codex · High"), "Codex · High")
    }
}

