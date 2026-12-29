import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class IosAndroidParitySweepTests: XCTestCase {
    func testCompactComposerRailPreservesActiveSpeedAndPersistenceIndicators() {
        let fast = ProviderOptionDescriptor.boolean(id: "fastMode", label: "Fast", currentValue: false)
        let persistent = ProviderOptionDescriptor.boolean(id: "persistenceMode", label: "Persistent", currentValue: false)
        let config = ComposerConfiguration(
            modelID: "gpt-5.4",
            modelLabel: "GPT-5.4",
            providerInstanceID: "codex",
            effort: .high,
            optionSelections: [
                ProviderOptionSelection(id: "fastMode", value: .bool(true)),
                ProviderOptionSelection(id: "persistenceMode", value: .bool(true)),
            ]
        )
        let phrase = ComposerRailPhrase(
            config: config,
            descriptors: [fast, persistent],
            supportsEffort: true,
            providerLabel: "Codex"
        )

        let compactParts = ComposerRailPhraseView.parts(of: phrase, isExpanded: false)
        XCTAssertTrue(compactParts.contains(.speed(1)), "Compact rail must keep active speed bolt: \(compactParts)")
        XCTAssertTrue(compactParts.contains(.infinity), "Compact rail must keep active persistence infinity: \(compactParts)")
        XCTAssertEqual(compactParts.first, .provider)
        XCTAssertEqual(compactParts.last, .chevron)
    }

    func testNewTaskCapabilityCandidatesIncludeKoreanAliases() {
        let candidates = NewTaskComposerTriggerLogic.capabilityCandidates()
        let computer = candidates.first { $0.id == "capability:computer-use" }
        let browser = candidates.first { $0.id == "capability:browser" }
        let phone = candidates.first { $0.id == "capability:phone" }

        XCTAssertTrue(computer?.aliases.contains("컴퓨터") == true)
        XCTAssertTrue(browser?.aliases.contains("브라우저") == true)
        XCTAssertTrue(phone?.aliases.contains("폰") == true)
        XCTAssertTrue(phone?.aliases.contains("휴대폰") == true)
    }

    func testProposedPlanCollapseThresholdMatchesAndroid() {
        let shortPlan = Array(repeating: "step", count: 5).joined(separator: "\n")
        let longLinePlan = Array(repeating: "step", count: 25).joined(separator: "\n")
        let longCharPlan = String(repeating: "a", count: 950)

        XCTAssertFalse(ThreadProposedPlanCollapse.shouldCollapse(shortPlan))
        XCTAssertTrue(ThreadProposedPlanCollapse.shouldCollapse(longLinePlan))
        XCTAssertTrue(ThreadProposedPlanCollapse.shouldCollapse(longCharPlan))
    }

    func testReviewWordDiffHighlightsChangedTokensOnly() {
        let (oldRanges, newRanges) = ReviewWordDiff.ranges(
            oldText: "let status = checkPending(item)",
            newText: "let status = checkFailed(item)"
        )
        XCTAssertFalse(oldRanges.isEmpty)
        XCTAssertFalse(newRanges.isEmpty)
        let oldStr = "let status = checkPending(item)"
        let newStr = "let status = checkFailed(item)"
        let oldSlice = oldRanges.map { String(oldStr[oldStr.index(oldStr.startIndex, offsetBy: $0.lowerBound)..<oldStr.index(oldStr.startIndex, offsetBy: $0.upperBound)]) }
        let newSlice = newRanges.map { String(newStr[newStr.index(newStr.startIndex, offsetBy: $0.lowerBound)..<newStr.index(newStr.startIndex, offsetBy: $0.upperBound)]) }
        XCTAssertEqual(oldSlice, ["checkPending"])
        XCTAssertEqual(newSlice, ["checkFailed"])

        // CRLF lines must drop only "\r\n" (single Swift Character) and never truncate the last content character.
        let (crlfOld, crlfNew) = ReviewWordDiff.ranges(oldText: "let x = foo\r\n", newText: "let x = bar\r\n")
        XCTAssertEqual(crlfOld, [8..<11])
        XCTAssertEqual(crlfNew, [8..<11])
    }

    func testSideChatRemoteStartRespectsHostSupportSeparatelyFromLocalManage() {
        XCTAssertTrue(
            ThreadSideChatAvailability.canStart(
                isMachineOffline: false,
                canOperateThread: true,
                isRemoteThread: true,
                hasStartDestination: true
            )
        )
        XCTAssertFalse(
            ThreadSideChatAvailability.canStart(
                isMachineOffline: true,
                canOperateThread: true,
                isRemoteThread: false,
                hasStartDestination: true
            )
        )
    }

    func testCodeCellApprovalDetectsTruncatedArgumentsAndBlockedLine() {
        let cut = ThreadCodeCellApproval(
            blockedPath: "shell.run",
            blockedLine: 42,
            arguments: "{\"cmd\":\"rm -rf /tmp/foo\"}… (truncated)"
        )
        let full = ThreadCodeCellApproval(
            blockedPath: "shell.run",
            blockedLine: 12,
            arguments: "{\"cmd\":\"echo ok\"}"
        )
        XCTAssertTrue(cut.isArgumentsCut)
        XCTAssertEqual(cut.blockedLine, 42)
        XCTAssertFalse(full.isArgumentsCut)
    }
}
