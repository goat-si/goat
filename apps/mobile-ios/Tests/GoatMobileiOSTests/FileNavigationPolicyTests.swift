import XCTest
@testable import GoatMobileiOSCore

final class FileNavigationPolicyTests: XCTestCase {
    func testNavigationDecisions() {
        let initial = "https://host.example/api/assets/doc.html"
        let cases: [(String, Bool, FileNavigationDecision)] = [
            ("about:blank#x", true, .allow),
            (initial + "#part", true, .allow),
            ("https://host.example/api/assets/other.html", true, .allow),
            ("https://host.example:443/api/assets/other.html", true, .allow),
            ("https://host.example/api/assets/report.pdf", true, .openPDF),
            ("https://host.example/api/assets/report.pdf", false, .allow),
            ("https://host.example/other", true, .block),
            ("https://host.example/api/assets/../other", true, .block),
            ("https://host.example/api/assets/%2e%2e/other", true, .block),
            ("https://external.example/", true, .openExternal),
            ("https://external.example/", false, .block),
            ("http://external.example/", true, .block),
            ("https://external.example/report.pdf", true, .openExternal),
            ("http://host.example/api/assets/doc.html", true, .block),
            ("https://user:pass@external.example/", true, .block),
            ("https://user@host.example/api/assets/other.html", true, .block),
            ("https://external.example/\n", true, .block),
            ("file:///etc/passwd", true, .block),
            ("javascript:alert(1)", true, .block),
            ("", true, .block),
        ]
        for (url, top, expected) in cases {
            XCTAssertEqual(FileNavigationPolicy.evaluate(url, initial: initial, isTopFrame: top), expected, url)
        }
        XCTAssertEqual(FileNavigationPolicy.evaluate(initial, initial: "file:///tmp/doc.html", isTopFrame: true), .block)
    }

    func testExternalMenuAllowsOnlyUncredentialedHTTPURLs() {
        XCTAssertTrue(FileNavigationPolicy.allowsExternal("https://example.test/doc"))
        XCTAssertTrue(FileNavigationPolicy.allowsExternal("http://example.test/doc"))
        for url in ["file:///tmp/doc", "javascript:alert(1)", "https://user:pass@example.test/", "https://example.test/\n"] {
            XCTAssertFalse(FileNavigationPolicy.allowsExternal(url), url)
        }
    }
}
