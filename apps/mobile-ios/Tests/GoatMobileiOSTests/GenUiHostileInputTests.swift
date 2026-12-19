import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// A model's reply is untrusted input. Every path that reads card JSON or fence text must answer with a rejection or a
/// fallback, never trap: a trap here is a crash any reply can cause in the feed. Inputs come from a fixed-seed generator so a
/// failure reproduces.
final class GenUiHostileInputTests: XCTestCase {
    private struct Generator {
        var state: UInt64
        mutating func next(_ bound: Int) -> Int {
            state = state &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            return Int((state >> 33) % UInt64(bound))
        }
    }

    private func isRejected(_ raw: String, streaming: Bool = false, file: StaticString = #filePath, line: UInt = #line) {
        if case .success = GenUiValidator.parse(raw, streaming: streaming) { XCTFail("accepted: \(raw.prefix(80))", file: file, line: line) }
    }

    func testEmptyTruncatedAndNonJSONInputIsRejected() {
        for raw in ["", " ", "\n", "{", "[", "null", "true", "1", "\"card\"", "{}", "[]", "{\"version\":1}", "\u{0}"] { isRejected(raw) }
        let invalidUTF8 = String(decoding: [0xC3, 0x28, 0xFF, 0xFE, 0x7B], as: UTF8.self)
        isRejected(invalidUTF8)
        isRejected("{\"version\":1,\"cardId\":\"\u{FFFD}\",\"root\":{\"type\":\"divider\",\"id\":\"d\"}}")
        for source in [GenUiFixtures.contractFullCard, GenUiFixtures.clientFullCard] {
            let units = Array(source.utf16)
            for length in 0..<units.count {
                guard let prefix = String(utf16CodeUnits: units, count: length) as String? else { continue }
                isRejected(prefix)
                isRejected(prefix, streaming: true)
            }
            XCTAssertNotNil(try? GenUiValidator.parse(source).get(), "the whole card still parses")
        }
    }

    func testDeepNestingIsRejected() {
        isRejected(String(repeating: "[", count: 60_000))
        isRejected(String(repeating: "{\"a\":", count: 13_000) + "1" + String(repeating: "}", count: 13_000))
        var node = "{\"type\":\"divider\",\"id\":\"d\"}"
        for level in 0..<1_000 { node = "{\"type\":\"stack\",\"id\":\"s\(level)\",\"children\":[\(node)]}" }
        isRejected("{\"version\":1,\"cardId\":\"deep\",\"root\":\(node)}")
        let bigList = "[" + Array(repeating: "\"x\"", count: 20_000).joined(separator: ",") + "]"
        isRejected("{\"version\":1,\"cardId\":\"c\",\"initialState\":{\"l\":\(bigList)},\"root\":{\"type\":\"divider\",\"id\":\"d\"}}")
    }

    func testHugeAndOddNumbersAreRejectedOrKept() {
        let card = { (root: String) in "{\"version\":1,\"cardId\":\"n\",\"root\":\(root)}" }
        for raw in [
            "{\"version\":1e400,\"cardId\":\"n\",\"root\":{\"type\":\"divider\",\"id\":\"d\"}}",
            "{\"version\":1.5,\"cardId\":\"n\",\"root\":{\"type\":\"divider\",\"id\":\"d\"}}",
            "{\"version\":9007199254740993,\"cardId\":\"n\",\"root\":{\"type\":\"divider\",\"id\":\"d\"}}",
            "{\"version\":-1e308,\"cardId\":\"n\",\"root\":{\"type\":\"divider\",\"id\":\"d\"}}",
            card("{\"type\":\"grid\",\"id\":\"g\",\"columns\":1e308,\"children\":[]}"),
            card("{\"type\":\"grid\",\"id\":\"g\",\"columns\":-9223372036854775809,\"children\":[]}"),
            card("{\"type\":\"grid\",\"id\":\"g\",\"columns\":2.5,\"children\":[]}"),
            card("{\"type\":\"heading\",\"id\":\"h\",\"text\":\"t\",\"level\":1e20}"),
            card("{\"type\":\"slider\",\"id\":\"s\",\"label\":\"l\",\"stateKey\":\"k\",\"min\":1e308,\"max\":-1e308}"),
            card("{\"type\":\"progress\",\"id\":\"p\",\"value\":-1e-320}"),
            "{\"version\":1,\"cardId\":\"n\",\"intents\":{\"o\":{\"kind\":\"open_file\",\"relativePath\":\"a\",\"line\":1e300}},\"root\":{\"type\":\"divider\",\"id\":\"d\"}}",
        ] { isRejected(raw) }
        let kept = card("{\"type\":\"progress\",\"id\":\"p\",\"value\":1e308,\"max\":1.7976931348623157e308}")
        XCTAssertNotNil(try? GenUiValidator.parse(kept).get(), "a large finite value is a valid card")
    }

    /// Valid cards with extreme state still evaluate, interpolate and resolve every intent.
    func testExtremeStateValuesEvaluateWithoutTrapping() throws {
        let card = try GenUiValidator.parse(GenUiFixtures.contractFullCard).get()
        var state = GenUiRuntime.initialState(card)
        let extremes: [GenUiStateValue] = [
            .number(.greatestFiniteMagnitude), .number(-.greatestFiniteMagnitude), .number(.leastNonzeroMagnitude),
            .number(.infinity), .number(.nan), .number(-0.0), .string(String(repeating: "\u{1F600}", count: 4_096)),
            .string("0x" + String(repeating: "f", count: 4_000)), .stringList(Array(repeating: "e\u{301}", count: 100)), .null,
        ]
        for value in extremes {
            for key in Array(state.values.keys) + ["query", "count", "env", "missing"] {
                state = GenUiRuntime.reduce(card, state, .set(key: key, value: value))
            }
            let evaluated = GenUiRuntime.evaluate(card, state)
            for text in evaluated.textOverrides.values { XCTAssertLessThanOrEqual(text.utf16.count, GenUiRuntime.maxInterpolatedChars) }
            for intentID in card.intents.keys { _ = GenUiRuntime.resolve(intentID, card, state) }
        }
        XCTAssertEqual(GenUiRuntime.numberText(.greatestFiniteMagnitude), "1.7976931348623157e+308")
        XCTAssertEqual(GenUiRuntime.numberText(.leastNonzeroMagnitude), "5e-324")
        XCTAssertEqual(GenUiRuntime.numberText(-.leastNonzeroMagnitude), "-5e-324")
    }

    /// Random fence text: the splitter keeps every offset inside the text and every card body inside its source.
    func testRandomFenceTextNeverTraps() {
        let pieces = ["\u{60}\u{60}\u{60}", "~~~", "\r", "\n", "\r\n", "genui", "GENUI", "interactive-card", " ", "{", "}", "x",
                      "title=\"t\"", "\u{0130}", "e\u{301}", "\u{1F600}", "\u{60}", "    "]
        var generator = Generator(state: 0x5EED_6E01)
        for _ in 0..<4_000 {
            var text = ""
            for _ in 0..<generator.next(40) { text += pieces[generator.next(pieces.count)] }
            for streaming in [false, true] {
                let budget = GenUiBudget(cards: generator.next(10), bytes: generator.next(300))
                let segments = GenUiFence.split(text, streaming: streaming, budget: budget)
                for segment in segments {
                    switch segment {
                    case .markdown(_, let offset): XCTAssertLessThanOrEqual(offset, text.utf16.count)
                    case .genui(let code, _, _, _, _, let offset):
                        XCTAssertLessThanOrEqual(offset, text.utf16.count)
                        XCTAssertLessThanOrEqual(code.utf16.count, text.utf16.count)
                    }
                }
                _ = GenUiFence.budgetAfter(text, budget, streaming: streaming)
            }
            _ = GenUiFence.fencedCodeBlock(language: text, code: text)
            _ = GenUiFence.title(fromMeta: text)
        }
    }

    /// Random JSON-like text built from card tokens: parsing always answers, streaming or not.
    func testRandomCardTextNeverTraps() {
        let tokens = ["{", "}", "[", "]", ":", ",", "\"version\"", "1", "\"cardId\"", "\"c\"", "\"root\"", "\"type\"", "\"stack\"",
                      "\"grid\"", "\"columns\"", "\"id\"", "\"children\"", "\"slider\"", "\"min\"", "\"max\"", "1e999", "-0", "null",
                      "true", "\"\u{0130}\"", "\"//localhost\u{212A}\"", "\"intents\"", "\"kind\"", "\"open_file\"", "\"relativePath\"",
                      "\"../x\"", "9007199254740993", "\"\\u0000\"", "\"\\ud800\""]
        var generator = Generator(state: 0xC0FF_EE01)
        for _ in 0..<4_000 {
            var text = ""
            for _ in 0..<generator.next(60) { text += tokens[generator.next(tokens.count)] }
            _ = GenUiValidator.parse(text)
            _ = GenUiValidator.parse(text, streaming: true)
        }
    }
}
