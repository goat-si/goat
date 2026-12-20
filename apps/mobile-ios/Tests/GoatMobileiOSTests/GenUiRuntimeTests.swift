import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Conformance with RN `packages/goat2-client/src/genui/genui.test.ts` (runtime case) and `runtime.ts`'s rules.
final class GenUiRuntimeTests: XCTestCase {
    private func clientCard() throws -> GenUiCardSpec {
        try GenUiValidator.parse(GenUiFixtures.clientFullCard).get()
    }

    /// "evaluates all 5 bindings and resolves all 8 typed intents deterministically"
    func testEvaluatesAll5BindingsAndResolvesAll8Intents() throws {
        let spec = try clientCard()
        var state = GenUiRuntime.initialState(spec)
        var evaluated = GenUiRuntime.evaluate(spec, state)
        XCTAssertEqual(evaluated.values["total"], .number(2))
        XCTAssertFalse(evaluated.hiddenNodeIds.contains("cal-note"))
        XCTAssertFalse(evaluated.disabledNodeIds.contains("btn-send"))
        XCTAssertEqual(evaluated.textOverrides["txt-summary"], "Env staging (retries=2, total=2)")

        state = GenUiRuntime.reduce(spec, state, .set(key: "approved", value: .bool(false)))
        evaluated = GenUiRuntime.evaluate(spec, state)
        XCTAssertTrue(evaluated.hiddenNodeIds.contains("cal-note"))
        XCTAssertTrue(evaluated.disabledNodeIds.contains("btn-send"))

        XCTAssertEqual(GenUiRuntime.resolve("send", spec, state), .sendPrompt(text: "Deploy to staging with 2 retries: Ready for canary"))
        guard case .submitForm(let title, let payload, let summary)? = GenUiRuntime.resolve("submit", spec, state) else {
            return XCTFail("submit_form")
        }
        XCTAssertEqual(title, "Release approval")
        XCTAssertEqual(payload, ["env": .string("staging"), "approved": .bool(false), "retries": .number(2)])
        XCTAssertEqual(summary, "Release approval\n- env: staging\n- approved: false\n- retries: 2")
        XCTAssertEqual(GenUiRuntime.resolve("setProd", spec, state), .setState(stateKey: "env", value: .string("production")))
        XCTAssertEqual(GenUiRuntime.resolve("reset", spec, state), .resetState)
        XCTAssertEqual(GenUiRuntime.resolve("copy", spec, state), .copyText(text: "ENV=staging RETRIES=2"))
        XCTAssertEqual(GenUiRuntime.resolve("open", spec, state),
                       .openFile(relativePath: "crates/goat2-contracts/src/genui.rs", line: 12))
        XCTAssertEqual(GenUiRuntime.resolve("propose", spec, state),
                       .runCommandProposal(command: "pnpm --filter @goat2/client test", rationale: "Run unit tests"))
        XCTAssertEqual(GenUiRuntime.resolve("dismiss", spec, state), .dismiss)
        XCTAssertNil(GenUiRuntime.resolve("missing", spec, state))
        XCTAssertNil(GenUiRuntime.resolve("__proto__", spec, state))
    }

    /// `reset` returns to the initial state; `dismiss` only sets the flag; an invalid key is ignored.
    func testReducer() throws {
        let spec = try clientCard()
        let initial = GenUiRuntime.initialState(spec)
        let changed = GenUiRuntime.reduce(spec, initial, .set(key: "env", value: .string("production")))
        XCTAssertEqual(changed.values["env"], .string("production"))
        XCTAssertEqual(GenUiRuntime.reduce(spec, changed, .reset), initial)
        XCTAssertTrue(GenUiRuntime.reduce(spec, initial, .dismiss).dismissed)
        XCTAssertEqual(GenUiRuntime.reduce(spec, initial, .set(key: "constructor", value: .bool(true))), initial)
    }

    /// `interpolateGenUiTemplate`: missing keys are empty, spaces inside braces are allowed, control characters go, output is capped.
    func testInterpolation() {
        let values: [String: GenUiStateValue] = ["a": .string("x\u{07}y"), "n": .number(2.5), "b": .bool(true),
                                                 "list": .stringList(["p", "q"]), "z": .null]
        XCTAssertEqual(GenUiRuntime.interpolate("{{ a }}|{{n}}|{{b}}|{{list}}|{{z}}|{{missing}}", values), "xy|2.5|true|p, q||")
        XCTAssertEqual(GenUiRuntime.interpolate("{{__proto__}}x", ["__proto__": .string("bad")]), "x")
        let long = GenUiRuntime.interpolate(String(repeating: "{{a}}", count: 3_000), ["a": .string("abcd")])
        XCTAssertEqual(long.utf16.count, GenUiRuntime.maxInterpolatedChars)
        XCTAssertEqual(GenUiRuntime.interpolate("tab\there\nline", [:]), "tab\there\nline", "tab and newline stay")
        // RN's pattern runs on JavaScript's \s (runtime.ts:68): U+FEFF is whitespace, U+0085 is not; a key over 64 stays text.
        XCTAssertEqual(GenUiRuntime.interpolate("{{\u{FEFF}a\u{3000}}}", ["a": .string("v")]), "v")
        XCTAssertEqual(GenUiRuntime.interpolate("{{\u{85}a}}", ["a": .string("v")]), "{{\u{85}a}}")
        let longKey = "{{" + String(repeating: "a", count: 65) + "}}"
        XCTAssertEqual(GenUiRuntime.interpolate(longKey, [:]), longKey)
        XCTAssertEqual(GenUiRuntime.interpolate("{{{a}}}", ["a": .string("v")]), "{v}")
        // Parity pass 18 P18G-10: a large value repeated by the template stops at the limit while it is built.
        let large = GenUiStateValue.stringList(Array(repeating: String(repeating: "z", count: 600), count: 100))
        let repeated = GenUiRuntime.interpolate(String(repeating: "{{x}}\u{7}", count: 819), ["x": large])
        XCTAssertEqual(repeated.utf16.count, GenUiRuntime.maxInterpolatedChars)
        XCTAssertFalse(repeated.unicodeScalars.contains("\u{7}"), "controls are dropped before the limit is counted")
    }

    /// Review P1: a valid number beyond Int64 formats as JavaScript's `String(number)` instead of crashing (RN runtime.ts:58).
    func testLargeNumbersFormatLikeJavaScript() {
        XCTAssertEqual(GenUiRuntime.numberText(1e20), "100000000000000000000")
        XCTAssertEqual(GenUiRuntime.numberText(-1e20), "-100000000000000000000")
        XCTAssertEqual(GenUiRuntime.numberText(Double(Int64.max)), "9223372036854776000")
        XCTAssertEqual(GenUiRuntime.numberText(Double(9_007_199_254_740_993 as Int64)), "9007199254740992", "2^53 + 1 rounds to 2^53")
        XCTAssertEqual(GenUiRuntime.numberText(1e21), "1e+21")
        XCTAssertEqual(GenUiRuntime.numberText(1.5e300), "1.5e+300")
        XCTAssertEqual(GenUiRuntime.numberText(-0.0), "0")
        XCTAssertEqual(GenUiRuntime.numberText(.infinity), "", "RN formatStateScalar prints a non-finite number as nothing")
        XCTAssertEqual(GenUiRuntime.numberText(2.5), "2.5")
        XCTAssertEqual(GenUiRuntime.numberText(100), "100")
        XCTAssertEqual(GenUiRuntime.numberText(0.000001), "0.000001")
        XCTAssertEqual(GenUiRuntime.numberText(1e-7), "1e-7")
        XCTAssertEqual(GenUiRuntime.numberText(0.1 + 0.2), "0.30000000000000004")
        XCTAssertEqual(GenUiRuntime.numberText(-123.456), "-123.456")
        XCTAssertEqual(GenUiRuntime.interpolate("{{n}}", ["n": .number(1e20)]), "100000000000000000000")
    }

    /// Review P1: chained `join` bindings grew a small card's state exponentially before any output cap (RN runtime.ts:129-133,
    /// 210-215 has the same growth). Native bounds every join result at the interpolation limit while it builds it.
    func testChainedJoinsStayBounded() throws {
        continueAfterFailure = false // without the bound, the 128-step chain below never finishes
        func chain(_ steps: Int) throws -> [String: GenUiStateValue] {
            var bindings: [String] = []
            for step in 1...steps {
                let sources = Array(repeating: "\"k\(step - 1)\"", count: 16).joined(separator: ",")
                bindings.append(#"{"kind":"computed","targetKey":"k\#(step)","op":"join","sourceKeys":[\#(sources)]}"#)
            }
            let raw = #"{"version":1,"cardId":"grow","initialState":{"k0":"\#(String(repeating: "x", count: 40))"},"bindings":[\#(bindings.joined(separator: ","))],"root":{"type":"divider","id":"d"}}"#
            let spec = try GenUiValidator.parse(raw).get()
            return GenUiRuntime.evaluate(spec, GenUiRuntime.initialState(spec)).values
        }
        let three = try chain(3)
        guard case .string(let first)? = three["k1"], case .string(let joined)? = three["k3"] else { return XCTFail("join result") }
        XCTAssertEqual(first.utf16.count, 16 * 40 + 15 * 2, "a join under the limit is untouched")
        XCTAssertEqual(joined.utf16.count, GenUiRuntime.maxInterpolatedChars)
        XCTAssertTrue(joined.hasPrefix(first + ", " + first))
        guard case .string(let last)? = try chain(128)["k128"] else { return XCTFail("join result") }
        XCTAssertEqual(last.utf16.count, GenUiRuntime.maxInterpolatedChars)
    }

    /// Review P2: JavaScript `===` compares UTF-16 code units, so a composed and a decomposed accent differ (RN runtime.ts:84-89).
    func testStringEqualityComparesCodeUnits() {
        let composed = GenUiStateValue.string("\u{e9}"), decomposed = GenUiStateValue.string("e\u{301}")
        XCTAssertFalse(GenUiRuntime.equal(composed, decomposed))
        XCTAssertTrue(GenUiRuntime.equal(composed, .string("\u{e9}")))
        XCTAssertFalse(GenUiRuntime.equal(.stringList(["\u{e9}"]), .stringList(["e\u{301}"])))
        XCTAssertTrue(GenUiRuntime.equal(.stringList(["a", "b"]), .stringList(["a", "b"])))
    }

    /// Review P2: JavaScript `Number()` reads any length of hex, octal or binary digits and rounds to nearest (RN runtime.ts:138-145).
    func testRadixNumbersBeyondUInt64ReadLikeJavaScript() {
        XCTAssertEqual(GenUiRuntime.jsNumber("0x10000000000000000"), 0x1p64)
        XCTAssertEqual(GenUiRuntime.jsNumber("0xFF"), 255)
        XCTAssertEqual(GenUiRuntime.jsNumber("0b101"), 5)
        XCTAssertEqual(GenUiRuntime.jsNumber("0o17"), 15)
        XCTAssertEqual(GenUiRuntime.jsNumber("0x20000000000001"), 9_007_199_254_740_992, "a tie rounds to even")
        XCTAssertEqual(GenUiRuntime.jsNumber("0x20000000000003"), 9_007_199_254_740_996, "a tie rounds to even")
        XCTAssertEqual(GenUiRuntime.jsNumber("0x40000000000002000000000"), 0x1p90, "a tie rounds to even")
        XCTAssertEqual(GenUiRuntime.jsNumber("0x40000000000002000000001"), 0x1.0000000000001p90, "above a tie rounds up")
        XCTAssertEqual(GenUiRuntime.jsNumber("0x" + String(repeating: "f", count: 300)), .infinity)
        XCTAssertEqual(GenUiRuntime.jsNumber("0x0000000000000000000000001"), 1)
        XCTAssertTrue(GenUiRuntime.jsNumber("0x").isNaN)
        XCTAssertTrue(GenUiRuntime.jsNumber("0xG").isNaN)
        XCTAssertTrue(GenUiRuntime.jsNumber("-0x10").isNaN)
        XCTAssertTrue(GenUiRuntime.jsNumber("0b102").isNaN)
        // JavaScript trims its own whitespace set before reading a number and in `trim()`: U+FEFF yes, U+0085 no.
        XCTAssertEqual(GenUiRuntime.jsNumber("\u{FEFF}7\u{3000}"), 7)
        XCTAssertTrue(GenUiRuntime.jsNumber("\u{85}7").isNaN)
        XCTAssertFalse(GenUiRuntime.isTruthy(.string("\u{FEFF}\u{2028}")))
        XCTAssertTrue(GenUiRuntime.isTruthy(.string("\u{85}")))
        // Review round 2 P2: JavaScript reads only ASCII digits after a radix prefix.
        XCTAssertTrue(GenUiRuntime.jsNumber("0x\u{FF26}\u{FF26}").isNaN, "full-width F")
        XCTAssertTrue(GenUiRuntime.jsNumber("0b\u{FF11}").isNaN, "full-width 1")
        XCTAssertTrue(GenUiRuntime.jsNumber("0o\u{FF17}").isNaN, "full-width 7")
    }

    /// Review round 2 P2: the 8,192-unit cut keeps every whole Unicode scalar that fits, as RN's `slice(0, 8192)` in UTF-16 units
    /// does (runtime.ts:73), instead of dropping a whole grapheme. Only a surrogate pair across the limit is left out.
    func testTheLimitCutsByScalarNotByGrapheme() throws {
        let accented = String(repeating: "a", count: 8_191) + "e\u{301}"
        XCTAssertEqual(GenUiRuntime.interpolate("{{t}}", ["t": .string(accented)]).utf16.count, 8_192)
        let emoji = String(repeating: "a", count: 8_191) + "\u{1F600}"
        XCTAssertEqual(GenUiRuntime.interpolate("{{t}}", ["t": .string(emoji)]), String(repeating: "a", count: 8_191))
        let raw = #"{"version":1,"cardId":"cut","initialState":{"a":"\#(String(repeating: "a", count: 4_096))","b":"\#(String(repeating: "b", count: 4_095))","c":"e\u0301"},"bindings":[{"kind":"computed","targetKey":"j","op":"join","sourceKeys":["a","b","c"],"separator":""}],"root":{"type":"divider","id":"d"}}"#
        let spec = try GenUiValidator.parse(raw).get()
        guard case .string(let joined)? = GenUiRuntime.evaluate(spec, GenUiRuntime.initialState(spec)).values["j"] else {
            return XCTFail("join result")
        }
        XCTAssertEqual(joined.utf16.count, 8_192)
        XCTAssertTrue(joined.unicodeScalars.last == "e")
    }

    /// The computed operations, with JavaScript's number coercion for sum, gt and lt.
    func testComputedOperations() throws {
        func value(_ op: String, _ sources: [String], state: String, separator: String? = nil) throws -> GenUiStateValue? {
            let sep = separator.map { #","separator":"\#($0)""# } ?? ""
            let raw = #"{"version":1,"cardId":"c","initialState":\#(state),"bindings":[{"kind":"computed","targetKey":"out","op":"\#(op)","sourceKeys":[\#(sources.map { "\"\($0)\"" }.joined(separator: ","))]\#(sep)}],"root":{"type":"divider","id":"d"}}"#
            let spec = try GenUiValidator.parse(raw).get()
            return GenUiRuntime.evaluate(spec, GenUiRuntime.initialState(spec)).values["out"]
        }
        let state = #"{"a":2,"b":"3","c":"","d":["x","y"],"e":true,"f":"x"}"#
        XCTAssertEqual(try value("count", ["a", "c", "d", "e"], state: state), .number(4))
        XCTAssertEqual(try value("sum", ["a", "b", "c", "e", "f"], state: state), .number(5))
        XCTAssertEqual(try value("join", ["a", "c", "f"], state: state, separator: "-"), .string("2-x"))
        XCTAssertEqual(try value("not", ["c"], state: state), .bool(true))
        XCTAssertEqual(try value("equals", ["a", "b"], state: state), .bool(false))
        XCTAssertEqual(try value("gt", ["b", "a"], state: state), .bool(true))
        XCTAssertEqual(try value("lt", ["f", "a"], state: state), .bool(false), "a non-number string is never compared")
    }
}
