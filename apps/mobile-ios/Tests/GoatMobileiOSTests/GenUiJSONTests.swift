import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The card JSON reader follows serde_json as the Rust contract reads it (crates/goat2-contracts/src/genui/mod.rs), where RN's
/// JSON.parse and Foundation's JSONSerialization differ (parity pass 18 P18G-05..08 and the lone-surrogate test).
final class GenUiJSONTests: XCTestCase {
    private func card(_ fields: String, root: String = #"{"type":"divider","id":"d"}"#) -> String {
        #"{"version":1,"cardId":"c",\#(fields)"root":\#(root)}"#
    }
    private func code(_ raw: String) -> String? {
        if case .failure(let failure) = GenUiValidator.parse(raw) { return failure.code }
        return nil
    }
    private func spec(_ raw: String) -> GenUiCardSpec? { try? GenUiValidator.parse(raw).get() }

    /// serde_json refuses a lone surrogate escape; a pair is one scalar.
    func testLoneSurrogatesAreInvalidJSON() {
        for escape in [#"\ud800"#, #"\udc00"#, #"\ud800x"#, #"\ud800\u0041"#, #"\udc00\ud800"#] {
            XCTAssertEqual(code(card(#""title":"a\#(escape)","#)), "invalid_json", escape)
        }
        XCTAssertEqual(spec(card(#""title":"\ud83d\ude00","#))?.title, "\u{1F600}")
    }

    /// Duplicate fields of a struct are refused (serde "duplicate field"); the two maps keep the last value (BTreeMap).
    func testDuplicateKeysFollowTheContract() {
        XCTAssertEqual(code(#"{"version":1,"version":1,"cardId":"c","root":{"type":"divider","id":"d"}}"#), "invalid_json")
        XCTAssertEqual(code(card("", root: #"{"type":"divider","type":"spacer","id":"d"}"#)), "invalid_json")
        XCTAssertEqual(code(card("", root: #"{"type":"divider","id":"d","id":"e"}"#)), "invalid_json")
        let state = spec(card(#""initialState":{"a":1,"a":2},"#))
        XCTAssertEqual(state?.initialState["a"], .number(2), "the map keeps the last value")
        let intents = spec(card(#""intents":{"i":{"kind":"dismiss"},"i":{"kind":"reset_state"}},"#))
        XCTAssertEqual(intents?.intents["i"], .resetState)
        // serde reads every map entry before keeping the last, so a malformed earlier duplicate still refuses the card.
        XCTAssertNotNil(code(card(#""initialState":{"a":{"x":1},"a":1},"#)), "a shadowed state value that is not a state value")
        XCTAssertNotNil(code(card(#""intents":{"i":{"kind":"launch"},"i":{"kind":"dismiss"}},"#)), "a shadowed unknown intent kind")
        XCTAssertNotNil(code(card(#""intents":{"i":{"kind":"open_file","relativePath":"../x"},"i":{"kind":"dismiss"}},"#)),
                        "native also applies the safety rules to a shadowed entry, stricter than serde's shape check")
    }

    /// Integer fields take only integer literals (serde u8/u32); RN's Number.isInteger also takes 1.0 and 1e0.
    func testIntegerFieldsTakeIntegerLiteralsOnly() {
        XCTAssertEqual(code(#"{"version":1.0,"cardId":"c","root":{"type":"divider","id":"d"}}"#), "unsupported_version")
        XCTAssertEqual(code(#"{"version":1e0,"cardId":"c","root":{"type":"divider","id":"d"}}"#), "unsupported_version")
        XCTAssertNotNil(code(card("", root: #"{"type":"grid","id":"g","columns":2.0,"children":[]}"#)))
        XCTAssertNotNil(code(card("", root: #"{"type":"heading","id":"h","text":"t","level":2.0}"#)))
        XCTAssertNotNil(code(card(#""intents":{"o":{"kind":"open_file","relativePath":"a","line":3.0}},"#)))
        XCTAssertNotNil(spec(card("", root: #"{"type":"grid","id":"g","columns":2,"children":[]}"#)))
        XCTAssertNotNil(spec(card("", root: #"{"type":"slider","id":"s","label":"l","stateKey":"k","min":0,"max":1.5}"#)),
                        "float fields take integer literals too")
    }

    /// initialState, bindings and intents default when absent but refuse null (serde default, not Option); optional fields
    /// take null.
    func testNullCollectionsAreRefusedAndNullOptionalsAreAbsent() {
        for field in ["initialState", "bindings", "intents"] {
            XCTAssertNotNil(code(card(#""\#(field)":null,"#)), field)
        }
        XCTAssertNotNil(spec(card(#""title":null,"subtitle":null,"dismissible":null,"#)))
    }

    /// The contract counts a string in Unicode scalars (validate.rs:115); RN counts UTF-16 units.
    func testTheStringCapCountsScalars() {
        let astral = String(repeating: "\u{1F600}", count: 4_096)
        XCTAssertNotNil(spec(card(#""title":"\#(astral)","#)), "4,096 scalars, 8,192 UTF-16 units")
        XCTAssertEqual(code(card(#""title":"\#(astral)x","#)), "string_too_long")
    }

    /// serde_json stops at 128 levels of nesting.
    func testNestingStopsAt128Levels() {
        func nested(_ levels: Int) -> String { String(repeating: "[", count: levels) + String(repeating: "]", count: levels) }
        XCTAssertNotNil(spec(card(#""extra":\#(nested(127)),"#)), "128 levels including the card")
        XCTAssertEqual(code(card(#""extra":\#(nested(128)),"#)), "invalid_json")
    }

    func testNumberAndLiteralGrammarIsStrict() {
        for bad in ["01", "1.", ".5", "-", "+1", "1e", "1e400", "-1e400", "NaN", "Infinity", "0x10", "tru", "nul", "\"\u{1}\""] {
            XCTAssertEqual(code(card(#""extra":\#(bad),"#)), "invalid_json", bad)
        }
        for good in ["0", "-0", "1.5e-3", "1E+2", "123456789012345678901234567890", "true", "null", "\"\\b\\f\\n\\r\\t\\/\\\\\""] {
            XCTAssertNotNil(spec(card(#""extra":\#(good),"#)), good)
        }
        XCTAssertEqual(code(card("") + " x"), "invalid_json", "trailing text")
        XCTAssertNotNil(spec(" \n\t" + card("") + "\r\n "), "JSON whitespace around the card")
        // serde_json reads -0 as a float negative zero (review round 6 P3).
        let negativeZero = spec(card(#""initialState":{"z":-0},"#))?.initialState["z"]
        guard case .number(let zero)? = negativeZero else { return XCTFail("number") }
        XCTAssertEqual(zero.sign, .minus)
        XCTAssertNotNil(code(card("", root: #"{"type":"grid","id":"g","columns":-0,"children":[]}"#)), "-0 is not a u8")
    }

    /// On documents without duplicate keys the reader builds the same values JSONSerialization does.
    func testTheReaderAgreesWithFoundationWithoutDuplicates() throws {
        for source in [GenUiFixtures.contractFullCard, GenUiFixtures.clientFullCard, #"{"a":[1,2.5,-0,"\u00e9",true,false,null,{"b":{}}]}"#] {
            let ours = try GenUiJSON.parse(source) as? NSObject
            let foundation = try JSONSerialization.jsonObject(with: Data(source.utf8)) as? NSObject
            XCTAssertEqual(ours, foundation)
        }
    }
}
