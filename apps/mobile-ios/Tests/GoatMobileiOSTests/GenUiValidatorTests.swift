import XCTest
@testable import GoatMobileiOSCore

final class GenUiValidatorTests: XCTestCase {
    private func card(_ root: String, extra: String = "") -> String {
        "{\"version\":1,\"cardId\":\"c1\",\(extra)\"root\":\(root)}"
    }

    private func accepts(_ raw: String, file: StaticString = #filePath, line: UInt = #line) {
        if case .failure(let error) = GenUiValidator.parse(raw) {
            XCTFail("Unexpected rejection: \(error)", file: file, line: line)
        }
    }

    private func rejects(_ raw: String, file: StaticString = #filePath, line: UInt = #line) {
        if case .success = GenUiValidator.parse(raw) {
            XCTFail("Unexpected acceptance", file: file, line: line)
        }
    }

    // genui.test.ts: caps card source by UTF-8 bytes rather than UTF-16 code units
    func testClientUtf8Limit() {
        rejects(card("{\"type\":\"divider\",\"id\":\"d1\"}", extra: "\"title\":\"" + String(repeating: "가", count: 22_000) + "\","))
    }

    // genui.test.ts and tests.rs: comments are allowed; protocol-relative URLs are not
    func testClientAndRustCommentsAndProtocolRelativeURL() {
        accepts(card(#"{"type":"code","id":"c1","code":"// leading comment\nconst n = 42; // trailing comment"}"#))
        rejects(card(#"{"type":"divider","id":"d1"}"#, extra: #""title":"Load //evil.example/pixel.png","#))
    }

    // genui.test.ts: accepts null optional fields matching Rust serde and JSON schema
    func testClientNullOptionalFields() {
        accepts(card(#"{"type":"stack","id":"root","direction":null,"gap":null,"children":[{"type":"heading","id":"h1","text":"Hello","level":null},{"type":"code","id":"c1","code":"echo ok","language":null,"copyable":null}]}"#, extra: #""title":null,"subtitle":null,"dismissible":null,"initialState":null,"bindings":null,"intents":{"open":{"kind":"open_file","relativePath":"src/index.ts","line":null}},"#))
    }

    // genui.test.ts and tests.rs: zero egress, traversal, and prototype pollution
    func testClientAndRustUnsafeInput() {
        for title in ["Load https://evil.example/a.png", "<script>alert(1)</script>", "background: url(x)"] {
            let data = try! JSONSerialization.data(withJSONObject: ["version": 1, "cardId": "c1", "title": title, "root": ["type": "divider", "id": "d1"]])
            rejects(String(decoding: data, as: UTF8.self))
        }
        for path in ["../../etc/passwd", "/etc/passwd", "~/Documents/example.txt", "~", "~other/notes.md"] {
            let data = try! JSONSerialization.data(withJSONObject: ["version": 1, "cardId": "c1", "intents": ["open": ["kind": "open_file", "relativePath": path]], "root": ["type": "divider", "id": "d1"]])
            rejects(String(decoding: data, as: UTF8.self))
        }
        rejects(#"{"version":1,"cardId":"c1","initialState":{"__proto__":true},"root":{"type":"divider","id":"d1"}}"#)
    }

    // Additional regression: JSON booleans must not satisfy numeric fields.
    func testBooleanIsNotANumber() {
        rejects(card(#"{"type":"grid","id":"g1","columns":true,"children":[]}"#))
        rejects(card(#"{"type":"progress","id":"p1","value":true}"#))
        rejects(card(#"{"type":"heading","id":"h1","text":"Hi","level":true}"#))
    }
}
