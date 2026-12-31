import XCTest
@testable import GoatMobileiOSCore

/// What Swift adds to the shared scanner. Its rules are tested in composer_subagent/secret_scan.rs.
final class ComposerSecretScannerTests: XCTestCase {
    private let key = "sk-" + ["Ab3De5Gh", "7Jk9Mn2P", "q4Rs6Tu8"].joined()

    func testAKeyIsCutOutByItsOffsets() {
        let text = "🐐 가 \(key) 끝, OTHER=\(key)"
        let found = ComposerSecretScanner.matches(in: text)
        XCTAssertEqual(found.map { String(text[$0.range]) }, [key, key])
        XCTAssertEqual(found.map(\.suggestedName), ["API_KEY", "OTHER"])
        XCTAssertEqual(ComposerSecretScanner.replacingSecrets(in: text) { $0.suggestedName }, "🐐 가 API_KEY 끝, OTHER=OTHER")
    }

    func testADraftHidesAKeyThatIsStillBeingTyped() {
        let typed = "메모 " + key.prefix(12)
        XCTAssertFalse(ComposerSecretScanner.containsSecret(typed))
        XCTAssertEqual(ComposerSecretScanner.redactedForStorage(typed), "메모 API_KEY")
    }
}
