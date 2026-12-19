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
