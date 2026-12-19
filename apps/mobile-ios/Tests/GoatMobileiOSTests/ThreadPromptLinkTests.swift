import XCTest
@testable import GoatMobileiOSCore

/// U3-25: "Copy prompt link" on a user message (RN UserMessageCopyButton.tsx:30-45, packages/shared/src/promptLinks.ts).
final class ThreadPromptLinkTests: XCTestCase {
    func testTheLinkOpensANewThreadWithTheFormEncodedPrompt() {
        XCTAssertEqual(ThreadPromptLink.link(forMessage: "Fix the build & ship"), "goat2://new?prompt=Fix+the+build+%26+ship")
        XCTAssertEqual(ThreadPromptLink.formEncoded("a*b-c.d_e~f/g"), "a*b-c.d_e%7Ef%2Fg", "URLSearchParams keeps only *-._")
        XCTAssertEqual(ThreadPromptLink.formEncoded("한"), "%ED%95%9C")
    }

    func testContextReferencesReadAsTheirLabels() {
        let text = "Review [Plan  v2\\ final](goat-context://v1/artifact/art_1) and ![](t3-context://v1/image/img-9)."
        XCTAssertEqual(ThreadPromptLink.promptText(text), "Review Plan v2 final and image.")
        XCTAssertEqual(ThreadPromptLink.promptText("[x](goat-context://v1/Bad/id)"), "[x](goat-context://v1/Bad/id)", "an invalid kind stays as written")
        let fenced = "```\n[a](goat-context://v1/file/f1)\n```\n[b](goat-context://v1/file/f2)"
        XCTAssertEqual(ThreadPromptLink.promptText(fenced), "```\n[a](goat-context://v1/file/f1)\n```\nb", "references inside a closed fence stay")
    }

    func testAPromptOverEightThousandUnitsOffersNoLink() {
        XCTAssertNotNil(ThreadPromptLink.link(forMessage: String(repeating: "a", count: 8_000)))
        XCTAssertNil(ThreadPromptLink.link(forMessage: String(repeating: "a", count: 8_001)))
        XCTAssertNotNil(ThreadPromptLink.link(forMessage: String(repeating: "a", count: 7_990) + "[label](goat-context://v1/file/" + String(repeating: "x", count: 100) + ")"),
                       "the length counts the label, not the reference")
    }
}
