import XCTest
@testable import GoatMobileiOSCore

/// U3-25: "Copy prompt link" on a user message (RN UserMessageCopyButton.tsx:30-45, packages/shared/src/promptLinks.ts).
final class ThreadPromptLinkTests: XCTestCase {
    func testTheLinkOpensANewThreadWithTheFormEncodedPrompt() {
        XCTAssertEqual(ThreadPromptLink.link(forMessage: "Fix the build & ship"), "goat2://new?prompt=Fix+the+build+%26+ship")
        XCTAssertEqual(ThreadPromptLink.formEncoded("a*b-c.d_e~f/g"), "a*b-c.d_e%7Ef%2Fg", "URLSearchParams keeps only *-._")
        XCTAssertEqual(ThreadPromptLink.formEncoded("한"), "%ED%95%9C")
    }

    func testAPromptOverEightThousandUnitsOffersNoLink() {
        XCTAssertNotNil(ThreadPromptLink.link(forMessage: String(repeating: "a", count: 8_000)))
        XCTAssertNil(ThreadPromptLink.link(forMessage: String(repeating: "a", count: 8_001)))
        XCTAssertNotNil(ThreadPromptLink.link(forMessage: String(repeating: "a", count: 7_990) + "[label](goat-context://v1/file/" + String(repeating: "x", count: 100) + ")"),
                       "the length counts the label, not the reference")
    }
}
