import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class Build21MermaidAll33TypesTests: XCTestCase {
    // JUN's exact Korean gantt Mermaid diagram from iOS Build 20 feedback.
    static let junKoreanGantt = """
    gantt
        title 신규 기능 출시 일정
        dateFormat YYYY-MM-DD
        section 기획 및 디자인
        요구사항 정의 :done, a1, 2026-04-01, 5d
        UI/UX 시안 완료 :done, a2, after a1, 7d
        section 개발
        백엔드 API 구축 :active, b1, after a2, 10d
        프론트엔드 연동 :b2, after b1, 8d
        section 배포
        최종 출시 :milestone, m1, after b2, 0d
    """

    // MARK: - 6. Invalid Syntax, Oversized Input & Missing Resource Safety

    func testInvalidSyntaxEmptyAndOver50KInputReturnCleanErrorWithoutCrashing() async {
        let engine = MermaidPeleEngine()

        let emptyResult = await engine.render("   \n\t  ")
        guard case .error(let emptyMsg) = emptyResult else {
            return XCTFail("Expected error for empty input")
        }
        XCTAssertFalse(emptyMsg.isEmpty)

        let unknownResult = await engine.render("totally-not-mermaid ???")
        guard case .error(let unknownMsg) = unknownResult else {
            return XCTFail("Expected error for unknown Mermaid syntax")
        }
        XCTAssertFalse(unknownMsg.isEmpty)

        let syntaxErrResult = await engine.render("flowchart TD\n    A --> --> B")
        guard case .error(let syntaxMsg) = syntaxErrResult else {
            return XCTFail("Expected error for malformed flowchart syntax")
        }
        XCTAssertFalse(syntaxMsg.isEmpty)

        let seqErrResult = await engine.render("sequenceDiagram\n    Alice ->>")
        guard case .error(let seqErrMsg) = seqErrResult else {
            return XCTFail("Expected error for malformed sequence syntax")
        }
        XCTAssertFalse(seqErrMsg.isEmpty)

        // Over 50,000-character source cap is rejected cleanly without running JS.
        let oversized = "flowchart TD\n" + String(repeating: "A --> B\n", count: 7_000)
        XCTAssertGreaterThan(oversized.count, MermaidPeleEngine.maxSourceCharacters)
        let oversizedResult = await engine.render(oversized)
        guard case .error(let capMsg) = oversizedResult else {
            return XCTFail("Expected error for >50,000 char diagram")
        }
        XCTAssertTrue(capMsg.contains("50000") || capMsg.contains("50,000"))

        // Context remains completely healthy after errors.
        let recovery = await engine.render(Self.junKoreanGantt)
        guard case .ready(let recovered) = recovery else {
            return XCTFail("Engine must remain healthy after syntax errors, got: \(recovery)")
        }
        XCTAssertEqual(recovered.diagramType, .gantt)

        // Missing bundle resource returns clean loader error and is NOT cached.
        let brokenBundleEngine = MermaidPeleEngine(bundle: Bundle(for: Self.self))
        let loaderResult = await brokenBundleEngine.render("info")
        guard case .error(let loaderMsg) = loaderResult else {
            return XCTFail("Expected loader error for bundle missing pele resource")
        }
        XCTAssertFalse(loaderMsg.isEmpty)
        XCTAssertNil(brokenBundleEngine.cachedResult(for: "info"))
    }
}
