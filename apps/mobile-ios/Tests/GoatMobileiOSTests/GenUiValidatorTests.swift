import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Conformance with RN `packages/goat2-client/src/genui/genui.test.ts` (validator cases) and the Rust contract
/// `crates/goat2-contracts/src/genui/tests.rs`. Each test names the case it ports.
final class GenUiValidatorTests: XCTestCase {
    private func parse(_ raw: String, streaming: Bool = false) -> Result<GenUiCardSpec, GenUiParseFailure> {
        GenUiValidator.parse(raw, streaming: streaming)
    }

    private func failureCode(_ raw: String) -> String? {
        if case .failure(let failure) = parse(raw) { return failure.code }
        return nil
    }

    private func spec(_ raw: String, file: StaticString = #filePath, line: UInt = #line) -> GenUiCardSpec? {
        switch parse(raw) {
        case .success(let spec): return spec
        case .failure(let failure):
            XCTFail("rejected: \(failure.code) \(failure.message)", file: file, line: line)
            return nil
        }
    }

    private func nodeTypes(_ node: GenUiNode) -> Set<String> {
        switch node {
        case .stack(_, _, _, _, _, _, let children): return children.reduce(["stack"]) { $0.union(nodeTypes($1)) }
        case .grid(_, _, _, let children): return children.reduce(["grid"]) { $0.union(nodeTypes($1)) }
        case .section(_, _, _, _, let children): return children.reduce(["section"]) { $0.union(nodeTypes($1)) }
        case .tabs(_, _, let tabs): return tabs.flatMap(\.children).reduce(["tabs"]) { $0.union(nodeTypes($1)) }
        case .divider: return ["divider"]
        case .spacer: return ["spacer"]
        case .heading: return ["heading"]
        case .text: return ["text"]
        case .badge: return ["badge"]
        case .metric: return ["metric"]
        case .keyValue: return ["key_value"]
        case .table: return ["table"]
        case .code: return ["code"]
        case .progress: return ["progress"]
        case .callout: return ["callout"]
        case .list: return ["list"]
        case .button: return ["button"]
        case .textInput: return ["text_input"]
        case .select: return ["select"]
        case .toggle: return ["toggle"]
        case .slider: return ["slider"]
        case .radioGroup: return ["radio_group"]
        }
    }

    private func withOpenFile(_ base: String, _ path: Any, line: Any? = nil, key: String = "open") -> String {
        GenUiFixtures.changed(base) { card in
            var intents = card["intents"] as? [String: Any] ?? [:]
            var open: [String: Any] = ["kind": "open_file", "relativePath": path]
            if let line { open["line"] = line }
            intents[key] = open
            card["intents"] = intents
        }
    }

    // MARK: genui.test.ts

    /// "caps card source by UTF-8 bytes rather than UTF-16 code units"
    func testCapsCardSourceByUTF8Bytes() {
        let raw = GenUiFixtures.changed(#"{"version":1,"cardId":"utf8-cap","root":{"type":"divider","id":"divider"}}"#) {
            $0["title"] = String(repeating: "가", count: 22_000)
        }
        XCTAssertLessThan(raw.utf16.count, 65_536)
        XCTAssertGreaterThan(raw.utf8.count, 65_536)
        XCTAssertEqual(failureCode(raw), "payload_too_large")
    }

    /// "parses all 22 node types, 5 state bindings, and 8 typed intents"
    func testParsesAll22NodeTypes5BindingsAnd8Intents() throws {
        let card = try XCTUnwrap(spec(GenUiFixtures.clientFullCard))
        XCTAssertEqual(card.bindings.count, 5)
        XCTAssertEqual(card.intents.count, 8)
        XCTAssertEqual(nodeTypes(card.root).count, 22)
    }

    /// "blocks zero-egress violations, script/CSS injection, path traversal, and prototype pollution"
    func testBlocksEgressScriptsTraversalAndPrototypePollution() {
        let base = GenUiFixtures.clientFullCard
        XCTAssertNotNil(failureCode(GenUiFixtures.changed(base) { $0["title"] = "Load https://evil.example/a.png" }))
        XCTAssertNotNil(failureCode(GenUiFixtures.changed(base) { $0["subtitle"] = "<script>alert(1)</script>" }))
        XCTAssertNotNil(failureCode(GenUiFixtures.changed(base) { $0["subtitle"] = "background: url(x)" }))
        XCTAssertNotNil(failureCode(withOpenFile(base, "../../etc/passwd")))
        XCTAssertNotNil(failureCode(withOpenFile(base, "/etc/passwd")))
        for path in ["~/Documents/example.txt", "~", "~other/notes.md"] {
            XCTAssertNotNil(failureCode(withOpenFile(base, path)), path)
        }
        XCTAssertNotNil(failureCode(#"{"version":1,"cardId":"c1","initialState":{"__proto__":true},"root":{"type":"divider","id":"d1"}}"#))
    }

    /// "marks incomplete streaming JSON cleanly without throwing"
    func testMarksIncompleteStreamingJSON() {
        guard case .failure(let failure) = parse(#"{"version":1,"cardId":"stream""#, streaming: true) else {
            return XCTFail("a partial card must not parse")
        }
        XCTAssertTrue(failure.incomplete)
    }

    /// "accepts null optional fields matching Rust serde and JSON schema". RN's case also sends `"initialState":null` and
    /// `"bindings":null`, which serde refuses (`#[serde(default)]` on a BTreeMap and a Vec, mod.rs:64-69); native follows the
    /// contract there (parity pass 18 P18G-06, `GenUiJSONTests.testNullCollectionsAreRefusedAndNullOptionalsAreAbsent`).
    func testAcceptsNullOptionalFields() {
        XCTAssertNotNil(spec(#"""
        {"version":1,"cardId":"null_opts","title":null,"subtitle":null,"dismissible":null,
         "intents":{"open":{"kind":"open_file","relativePath":"src/index.ts","line":null}},
         "root":{"type":"stack","id":"root","direction":null,"gap":null,"children":[
           {"type":"heading","id":"h1","text":"Hello","level":null},
           {"type":"code","id":"c1","code":"echo ok","language":null,"copyable":null}]}}
        """#))
    }

    /// "allows // code comments while blocking protocol-relative URLs"
    func testAllowsCodeCommentsButNotProtocolRelativeURLs() {
        XCTAssertNotNil(spec(#"{"version":1,"cardId":"code_comment","root":{"type":"code","id":"c1","language":"ts","code":"// leading comment\nconst n = 42; // trailing comment"}}"#))
        XCTAssertNotNil(failureCode(#"{"version":1,"cardId":"proto_rel","title":"Load //evil.example/pixel.png","root":{"type":"divider","id":"d1"}}"#))
    }

    // MARK: Where RN's TypeScript and the Rust contract differ

    private func acceptsText(_ text: String) -> Bool { (try? GenUiValidator.safeText("t", text)) != nil }

    /// RN lowercases with toLowerCase (validate.ts:130,137), so a host followed by U+0130 or U+212A slips past its pattern; the
    /// contract lowercases ASCII only and scans the host (validate.rs:79-110,125). Native follows the contract.
    func testCaseFoldingCannotHideAProtocolRelativeHost() {
        for hidden in ["//localhost\u{0130}", "//localhost\u{212A}", "see //LOCALHOST\u{0130}/x", "(//[::1]\u{0130}", "=//a.b\u{212A}"] {
            XCTAssertFalse(acceptsText(hidden), hidden)
        }
        XCTAssertFalse(acceptsText("JAVASCRIPT:alert(1)"))
        XCTAssertFalse(acceptsText("<SCRIPT src=x>"))
    }

    /// The contract's host scan refuses hosts RN's pattern lets through (validate.rs:79-110); both accept comments.
    func testTheContractHostScanRefusesWhatRNsPatternMisses() {
        for refused in ["//a.b c", "//.x", "//[::1]x", "//a..b", "//localhost:"] { XCTAssertFalse(acceptsText(refused), refused) }
        for accepted in ["// comment", "//localhostx", "a//b.c", "//", "x //", "const n = 1 // done"] {
            XCTAssertTrue(acceptsText(accepted), accepted)
        }
    }

    /// RN's boundary class `\s` (validate.ts:137) also matches Unicode spaces; the contract's boundary set is ASCII only
    /// (validate.rs:86-89). Native refuses a host after either.
    func testAHostAfterAnyJavaScriptWhitespaceIsRefused() {
        for space in ["\u{0B}", "\u{0C}", "\u{A0}", "\u{1680}", "\u{2000}", "\u{200A}", "\u{2028}", "\u{2029}", "\u{202F}", "\u{205F}",
                      "\u{3000}", "\u{FEFF}"] {
            XCTAssertFalse(acceptsText("see\(space)//evil.example/p.png"), "U+\(String(space.unicodeScalars.first!.value, radix: 16))")
        }
        XCTAssertTrue(acceptsText("see\u{200B}//not.a.boundary"), "U+200B is not JavaScript whitespace")
    }

    /// RN compares UTF-16 code units and the contract compares bytes, so a combining mark after a marker, a slash or a dot
    /// changes nothing for them. Swift's String `contains`, `hasPrefix` and `split` compare whole graphemes, where U+0301
    /// joins the character before it; native checks bytes instead.
    func testACombiningMarkCannotHideAMarkerOrAPathPart() {
        for hidden in ["http://\u{301}evil", "<script\u{301}>", "data:\u{301}x", "url(\u{301}x)", "a\u{0}\u{301}"] {
            XCTAssertFalse(acceptsText(hidden), hidden)
        }
        for path in ["/\u{301}etc/passwd", "a/../\u{301}b", "~\u{301}/x", "file:\u{301}x", "a/%2e\u{301}%2e/b", "C:\u{301}x",
                     "mailto:\u{301}x", "a/.\u{301}/./b", "a//\u{301}b", "a\\..\\\u{301}b"] {
            XCTAssertThrowsError(try GenUiValidator.relativePath(path), path)
        }
        XCTAssertEqual(try? GenUiValidator.relativePath("docs\\e\u{301}.md"), "docs/e\u{301}.md")
        // The independent review's reproductions at ccf74bf1e8 (round 3).
        XCTAssertThrowsError(try GenUiValidator.relativePath("/\u{301}tmp/file"))
        XCTAssertThrowsError(try GenUiValidator.relativePath("a/%2f\u{301}b"))
        XCTAssertFalse(acceptsText("http://\u{301}example.com"))
        XCTAssertFalse(acceptsText("x\u{A0}//evil.example/"))
        XCTAssertFalse(acceptsText("x\u{0B}//evil.example/"))
        // Since goat2 6c9e189b4f (#6768) the contract refuses a host token with a non-ASCII scalar and a dot.
        XCTAssertFalse(acceptsText("//\u{212A}.example/"))
    }

    /// JSON keys are matched by exact code units, as RN's `raw["stateKey"]` is. Swift String keys compare canonically, so
    /// U+212A KELVIN SIGN would stand in for K; keys that collide that way must not trap either.
    func testJSONKeysMatchExactlyAndCollidingKeysDoNotTrap() {
        let toggle = #"{"version":1,"cardId":"k","root":{"type":"toggle","id":"t","label":"L","state\#u{212A}ey":"on"}}"#
        XCTAssertNotNil(failureCode(toggle), "a Kelvin-sign key is not stateKey")
        let colliding = #"{"version":1,"cardId":"k","initialState":{"\#u{E9}a":1,"e\#u{301}a":2},"root":{"type":"divider","id":"d"}}"#
        XCTAssertEqual(failureCode(colliding), "invalid_identifier")
        let intents = #"{"version":1,"cardId":"k","intents":{"\#u{212A}":{"kind":"dismiss"}},"root":{"type":"divider","id":"d"}}"#
        XCTAssertEqual(failureCode(intents), "invalid_identifier")
        let kelvinAndK = #"{"version":1,"cardId":"k","initialState":{"\#u{212A}":1,"K":2},"root":{"type":"divider","id":"d"}}"#
        XCTAssertEqual(failureCode(kelvinAndK), "invalid_identifier")
    }

    /// The contract limits a path to 512 UTF-8 bytes (validate.rs:153); RN counts UTF-16 units. RN's refusal of any URI scheme
    /// stays (the contract refuses only file:), and case is folded for ASCII only.
    func testRelativePathTakesTheStricterLimits() {
        XCTAssertThrowsError(try GenUiValidator.relativePath(String(repeating: "\u{AC00}", count: 200)), "600 UTF-8 bytes")
        XCTAssertNoThrow(try GenUiValidator.relativePath(String(repeating: "\u{AC00}", count: 170)), "510 UTF-8 bytes")
        XCTAssertThrowsError(try GenUiValidator.relativePath("MAILTO:x"))
        XCTAssertThrowsError(try GenUiValidator.relativePath("FILE:x"))
        XCTAssertNoThrow(try GenUiValidator.relativePath("src/\u{212A}elvin.swift"))
    }

    func testForbiddenKeysFoldASCIICaseOnly() {
        XCTAssertFalse(GenUiValidator.isValidIdentifier("__PROTO__"))
        XCTAssertFalse(GenUiValidator.isValidIdentifier("ValueOf"))
        XCTAssertTrue(GenUiValidator.isValidIdentifier("value_of"))
    }

    // MARK: tests.rs

    /// `validates_and_roundtrips_all_22_nodes_5_bindings_8_intents` (the serde round trip has no Swift counterpart).
    func testContractCardValidatesAll22Nodes5BindingsAnd8Intents() throws {
        let card = try XCTUnwrap(spec(GenUiFixtures.contractFullCard))
        XCTAssertEqual(card.bindings.count, 5)
        XCTAssertEqual(card.intents.count, 8)
        XCTAssertEqual(nodeTypes(card.root).count, 22)
    }

    /// `rejects_egress_scripts_path_traversal_and_prototype_pollution`, with the contract's codes.
    func testContractRejectCodes() {
        let base = GenUiFixtures.contractFullCard
        XCTAssertEqual(failureCode(GenUiFixtures.changed(base) { $0["title"] = "See https://evil.example/pixel.png" }), "egress_or_script_blocked")
        XCTAssertEqual(failureCode(GenUiFixtures.changed(base) { $0["subtitle"] = "<script>alert(1)</script>" }), "egress_or_script_blocked")
        XCTAssertEqual(failureCode(withOpenFile(base, "../etc/passwd")), "unsafe_path")
        XCTAssertEqual(failureCode(GenUiFixtures.changed(base) { card in
            var state = card["initialState"] as? [String: Any] ?? [:]
            state["__proto__"] = true
            card["initialState"] = state
        }), "forbidden_key")
    }

    /// `open_file_line_bounds_match_ts_validator`
    func testOpenFileLineBounds() {
        let base = GenUiFixtures.contractFullCard
        XCTAssertEqual(failureCode(withOpenFile(base, "src/main.rs", line: 0, key: "open_zero")), "invalid_line")
        XCTAssertEqual(failureCode(withOpenFile(base, "src/main.rs", line: 1_000_001, key: "open_huge")), "invalid_line")
        XCTAssertNotNil(spec(withOpenFile(base, "src/main.rs", line: 1_000_000, key: "open_max")))
    }

    /// `code_comments_allowed_while_protocol_relative_urls_blocked`
    func testContractCodeCommentsAllowedProtocolRelativeBlocked() {
        let base = GenUiFixtures.contractFullCard
        XCTAssertNotNil(spec(GenUiFixtures.changed(base) {
            $0["root"] = ["type": "code", "id": "snippet", "code": "// safe comment\nlet x = 1; // inline comment", "language": "rust", "copyable": true]
        }))
        XCTAssertEqual(failureCode(GenUiFixtures.changed(base) { $0["title"] = "Fetch //evil.example/track.gif" }), "egress_or_script_blocked")
    }

    /// `genui_relative_path_refuses_home_folder_paths`
    func testRelativePathRefusesHomeFolderPaths() {
        for path in ["~/Documents/example.txt", "~", "~other/notes.md"] {
            XCTAssertThrowsError(try GenUiValidator.relativePath(path), path)
        }
        XCTAssertEqual(try GenUiValidator.relativePath("docs/~draft.md"), "docs/~draft.md")
    }

    // MARK: Native

    /// Foundation bridges JSON booleans to NSNumber: `true` must never pass as a number or an integer.
    func testABooleanIsNeverANumber() {
        XCTAssertEqual(failureCode(#"{"version":true,"cardId":"c1","root":{"type":"divider","id":"d1"}}"#), "unsupported_version")
        XCTAssertEqual(failureCode(#"{"version":1,"cardId":"c1","root":{"type":"grid","id":"g1","columns":true,"children":[]}}"#), "invalid_grid_columns")
        XCTAssertEqual(failureCode(#"{"version":1,"cardId":"c1","root":{"type":"progress","id":"p1","value":true}}"#), "invalid_progress")
        XCTAssertEqual(failureCode(#"{"version":1,"cardId":"c1","root":{"type":"heading","id":"h1","text":"Hi","level":true}}"#), "invalid_heading_level")
        XCTAssertEqual(failureCode(withOpenFile(GenUiFixtures.contractFullCard, "src/a.rs", line: true)), "invalid_line")
        XCTAssertEqual(failureCode(#"{"version":1,"cardId":"c1","root":{"type":"stack","id":"s1","wrap":1,"children":[]}}"#), "invalid_boolean")
    }

    /// Paths RN refuses beyond the shared cases: schemes, drives, encoded separators, empty and dot segments, control characters.
    func testRelativePathRefusals() {
        for path in ["file:///etc/passwd", "C:/Windows/system.ini", "c:foo", "a/%2e%2e/b", "a%2Fb", "a%5cb", "a//b", "./a", "a/.", "a\u{1}b", "", "\\\\server\\share"] {
            XCTAssertThrowsError(try GenUiValidator.relativePath(path), path)
        }
        XCTAssertEqual(try GenUiValidator.relativePath("src\\main.rs"), "src/main.rs")
    }

    /// The node and depth limits (RN `MAX_NODES`, `MAX_DEPTH`).
    func testNodeAndDepthLimits() {
        func nested(_ depth: Int) -> [String: Any] {
            depth == 1 ? ["type": "divider", "id": "leaf"] : ["type": "stack", "id": "s\(depth)", "children": [nested(depth - 1)]]
        }
        let base = #"{"version":1,"cardId":"c1","root":{"type":"divider","id":"d1"}}"#
        XCTAssertNotNil(spec(GenUiFixtures.changed(base) { $0["root"] = nested(8) }))
        XCTAssertEqual(failureCode(GenUiFixtures.changed(base) { $0["root"] = nested(9) }), "max_depth_exceeded")
        let wide: (Int) -> [String: Any] = { count in
            ["type": "stack", "id": "root", "children": (0..<count).map { ["type": "divider", "id": "d\($0)"] }]
        }
        XCTAssertNotNil(spec(GenUiFixtures.changed(base) { $0["root"] = wide(255) }))
        XCTAssertEqual(failureCode(GenUiFixtures.changed(base) { $0["root"] = wide(256) }), "max_nodes_exceeded")
    }
}
