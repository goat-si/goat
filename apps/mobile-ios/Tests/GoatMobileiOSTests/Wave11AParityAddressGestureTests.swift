import CoreGraphics
import XCTest
@testable import GoatMobileiOSCore

/// Parity with origin/goat2 e9ddb6dbec39471d57c63e11080bc458ea857f01, written independently from the RN source.
/// Addresses are parseLiveViewAddress plus normalizePreviewUrl.
/// Browser preview presses are covered in Wave11ARemoteBrowserPressParityTests.
final class Wave11AParityAddressGestureTests: XCTestCase {
    // MARK: - Address

    func testBareHostBecomesHttps() {
        // liveViewAddress.test.ts:7 and preview.ts:237-239. A schemeless public host gets https and a slash.
        assertParsed("example.com", "https://example.com/")
    }

    func testExplicitHttpsIsTrimmedAndPreserved() {
        // liveViewAddress.test.ts:8-11. Trim, then keep the path, query, and fragment.
        assertParsed("  https://example.com/a?b=1#c  ", "https://example.com/a?b=1#c")
    }

    func testLocalhostPortBecomesHttp() {
        // liveViewAddress.test.ts:12-14 and preview.ts:105, 237-239.
        // The loopback prefix is case insensitive, and an existing path is not given a second slash.
        assertParsed("localhost:3000/app", "http://localhost:3000/app")
        assertParsed("LOCALHOST:3000/app", "http://localhost:3000/app")
    }

    func testExplicitHttpSchemeAndHostAreLowercased() {
        // liveViewAddress.test.ts:15. The explicit scheme stays http. The host is lowercased and the path becomes /.
        assertParsed("HTTP://Example.com", "http://example.com/")
    }

    func testNonHttpSchemesAreUnsupported() {
        // liveViewAddress.test.ts:18-32 and preview.ts:120-136, 229-236.
        let refused = [
            "javascript:alert(1)",
            " JAVASCRIPT:alert(1)",
            "javascript://%0Aalert(1)",
            "file:///etc/passwd",
            "data:text/html,hi",
            "blob:https://example.com/x",
            "about:blank",
            "chrome://settings",
            "ftp://example.com",
            "mailto:a@example.com",
        ]
        for raw in refused {
            XCTAssertEqual(RemoteBrowserAddress.parse(raw), .failure(.unsupported), raw)
        }
    }

    func testBlankAddressIsEmptyRatherThanUnsupported() {
        // liveViewAddress.ts:16 and liveViewAddress.test.ts:35-36. Trim happens before scheme checks.
        XCTAssertEqual(RemoteBrowserAddress.parse(""), .failure(.empty))
        XCTAssertEqual(RemoteBrowserAddress.parse("   "), .failure(.empty))
        XCTAssertEqual(
            RemoteBrowserAddress.parse(String(UnicodeScalar(10)) + String(UnicodeScalar(9))),
            .failure(.empty)
        )
    }

    func testShippingOverlongAddressIsTooLong() {
        // liveViewAddress.test.ts:37-38 and liveViewAddress.ts:23.
        // The limit is the normalized URL, so the scheme prefix counts and 8192 path bytes overflow.
        let long = "https://example.com/" + String(repeating: "a", count: RemoteBrowserAddress.maxCharacters)
        XCTAssertEqual(RemoteBrowserAddress.maxCharacters, 8192)
        XCTAssertEqual(RemoteBrowserAddress.parse(long), .failure(.tooLong))
    }

    func testLengthLimitIsUnicodeScalarsOfTheNormalizedURL() {
        // liveViewAddress.ts:23. Array.from(url).length counts Unicode scalars of the normalized href.
        // U+1F600 percent-encodes to 12 ASCII scalars (%F0%9F%98%80). 681 of them land on 8192.
        // 682 cross it, even though the raw input is still far under 8192 scalars and UTF-16 units.
        let prefix = "https://example.com/"
        let encoded = "%F0%9F%98%80"
        let under = prefix + String(repeating: encoded, count: 681)
        XCTAssertEqual(under.unicodeScalars.count, 8192)
        let rawUnder = prefix + String(repeating: "\u{1F600}", count: 681)
        XCTAssertEqual(RemoteBrowserAddress.parse(rawUnder), .success(under))

        let rawOver = prefix + String(repeating: "\u{1F600}", count: 682)
        XCTAssertLessThan(rawOver.unicodeScalars.count, RemoteBrowserAddress.maxCharacters)
        XCTAssertLessThan(rawOver.utf16.count, RemoteBrowserAddress.maxCharacters)
        XCTAssertEqual(RemoteBrowserAddress.parse(rawOver), .failure(.tooLong))

        let exactASCII = prefix + String(repeating: "a", count: 8172)
        XCTAssertEqual(exactASCII.unicodeScalars.count, 8192)
        XCTAssertEqual(RemoteBrowserAddress.parse(exactASCII), .success(exactASCII))
        XCTAssertEqual(
            RemoteBrowserAddress.parse(prefix + String(repeating: "a", count: 8173)),
            .failure(.tooLong)
        )
    }

    func testExplicitHttpsLocalhostStaysHttps() {
        // preview.ts:264. The http rewrite runs only when the input had no explicit scheme.
        assertParsed("https://localhost", "https://localhost/")
    }

    func testSchemelessIPv4LoopbackBecomesHttp() {
        // preview.ts:105 and 237-239. 127.0.0.1 is a loopback prefix, so the added scheme is http.
        assertParsed("127.0.0.1:8080", "http://127.0.0.1:8080/")
    }

    func testSchemelessLocalhostNameBecomesHttp() {
        // preview.ts:259-266. foo.localhost is not the loopback prefix, so the first candidate is https,
        // then the .localhost suffix reparses it as http.
        assertParsed("foo.localhost", "http://foo.localhost/")
    }

    func testUserinfoAndDefaultHttpsPortAreRemoved() {
        // preview.ts:267-269. Userinfo is cleared and the default https port is omitted.
        assertParsed("https://user:pw@Example.com:443/x", "https://example.com/x")
    }

    func testDefaultHttpPortIsRemoved() {
        // preview.ts:269. Port 80 on http is omitted and an empty path becomes /.
        assertParsed("http://example.com:80", "http://example.com/")
    }

    func testBareHostKeepsANonDefaultPort() {
        // preview.ts:237-239. example.com:8443/a is not a scheme. It becomes https and keeps 8443.
        assertParsed("example.com:8443/a", "https://example.com:8443/a")
    }

    func testStrippedUserinfoDoesNotCountTowardTheLimit() {
        // preview.ts:267-269 and liveViewAddress.ts:23. The raw string is over the limit. The normalized URL is not.
        let raw = "https://" + String(repeating: "a", count: 9000) + ":pw@example.com/x"
        XCTAssertGreaterThan(raw.unicodeScalars.count, RemoteBrowserAddress.maxCharacters)
        assertParsed(raw, "https://example.com/x")
    }

    private func assertParsed(
        _ raw: String,
        _ expected: String,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        XCTAssertEqual(RemoteBrowserAddress.parse(raw), .success(expected), raw, file: file, line: line)
    }
}
