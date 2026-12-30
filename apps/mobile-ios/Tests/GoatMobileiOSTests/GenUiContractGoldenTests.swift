import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The Rust contract's golden fixtures (crates/goat2-contracts/tests/fixtures/genui_*/basic.json, read from the repository so
/// there is one copy) and its serde round trip (tests.rs validates_and_roundtrips_all_22_nodes_5_bindings_8_intents). Swift
/// has no wire encoder in the app, so the test encodes the parsed model back to contract JSON: a field the parser drops or
/// changes shows up as a difference from the golden file.
final class GenUiContractGoldenTests: XCTestCase {
    private func fixture(_ name: String) throws -> Any {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let url = root.appendingPathComponent("crates/goat2-contracts/tests/fixtures/\(name)/basic.json")
        return try JSONSerialization.jsonObject(with: Data(contentsOf: url))
    }

    private func assertSameJSON(_ encoded: Any, _ golden: Any, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(encoded as? NSObject, golden as? NSObject, "encoded model differs from the golden JSON", file: file, line: line)
    }

    func testCardSpecGoldenRoundTrips() throws {
        let golden = try fixture("genui_card_spec")
        let text = String(decoding: try JSONSerialization.data(withJSONObject: golden), as: UTF8.self)
        let card = try GenUiValidator.parse(text).get()
        let encoded = GenUiWireEncoder.card(card)
        assertSameJSON(encoded, golden)
        let again = String(decoding: try JSONSerialization.data(withJSONObject: encoded), as: UTF8.self)
        XCTAssertEqual(try GenUiValidator.parse(again).get(), card)
    }

    func testIntentNodeAndBindingGoldensRoundTrip() throws {
        func decoded<T: Decodable>(_ type: T.Type, _ json: Any) throws -> T {
            try JSONDecoder().decode(type, from: JSONSerialization.data(withJSONObject: json))
        }
        let intent = try fixture("genui_intent")
        assertSameJSON(GenUiWireEncoder.intent(try decoded(GenUiIntent.self, intent)), intent)
        let binding = try fixture("genui_state_binding")
        assertSameJSON(GenUiWireEncoder.binding(try decoded(GenUiStateBinding.self, binding)), binding)
        let node = try fixture("genui_node")
        assertSameJSON(GenUiWireEncoder.node(try decoded(GenUiNode.self, node)), node)
    }

    /// tests.rs validates_and_roundtrips_all_22_nodes_5_bindings_8_intents, and the same for RN's all-features card.
    func testAllFeatureCardsRoundTripEveryField() throws {
        for source in [GenUiFixtures.contractFullCard, GenUiFixtures.clientFullCard] {
            XCTAssertEqual(Set(source.matches(of: /"type":"([a-z_]+)"/).map(\.1)).count, 22, "the card uses every node type")
            let card = try GenUiValidator.parse(source).get()
            let encoded = GenUiWireEncoder.card(card)
            assertSameJSON(encoded, try JSONSerialization.jsonObject(with: Data(source.utf8)))
            let again = String(decoding: try JSONSerialization.data(withJSONObject: encoded), as: UTF8.self)
            XCTAssertEqual(try GenUiValidator.parse(again).get(), card)
        }
    }
}

/// Contract JSON for the Swift model, as serde writes it: camelCase fields, absent optionals omitted.
enum GenUiWireEncoder {
    static func card(_ spec: GenUiCardSpec) -> [String: Any] {
        var object: [String: Any] = ["version": spec.version, "cardId": spec.cardId, "root": node(spec.root)]
        object["title"] = spec.title
        object["subtitle"] = spec.subtitle
        object["dismissible"] = spec.dismissible
        if !spec.initialState.isEmpty { object["initialState"] = spec.initialState.mapValues(value) }
        if !spec.bindings.isEmpty { object["bindings"] = spec.bindings.map(binding) }
        if !spec.intents.isEmpty { object["intents"] = spec.intents.mapValues(intent) }
        return object
    }

    static func value(_ state: GenUiStateValue) -> Any {
        switch state {
        case .null: return NSNull()
        case .bool(let flag): return flag
        case .number(let number): return number
        case .string(let string): return string
        case .stringList(let list): return list
        }
    }

    static func intent(_ intent: GenUiIntent) -> [String: Any] {
        switch intent {
        case .sendPrompt(let template): return ["kind": "send_prompt", "promptTemplate": template]
        case .submitForm(let title, let fields):
            var object: [String: Any] = ["kind": "submit_form", "fields": fields]
            object["title"] = title
            return object
        case .setState(let key, let state): return ["kind": "set_state", "stateKey": key, "value": value(state)]
        case .resetState: return ["kind": "reset_state"]
        case .copyText(let template): return ["kind": "copy_text", "textTemplate": template]
        case .openFile(let path, let line):
            var object: [String: Any] = ["kind": "open_file", "relativePath": path]
            object["line"] = line
            return object
        case .runCommandProposal(let template, let rationale):
            var object: [String: Any] = ["kind": "run_command_proposal", "commandTemplate": template]
            object["rationale"] = rationale
            return object
        case .dismiss: return ["kind": "dismiss"]
        }
    }

    static func binding(_ binding: GenUiStateBinding) -> [String: Any] {
        switch binding {
        case .value(let nodeId, let stateKey, let defaultValue):
            var object: [String: Any] = ["kind": "value", "nodeId": nodeId, "stateKey": stateKey]
            object["defaultValue"] = defaultValue.map(value)
            return object
        case .visibility(let nodeId, let stateKey, let op, let compareTo), .disabled(let nodeId, let stateKey, let op, let compareTo):
            let kind: String
            if case .visibility = binding { kind = "visibility" } else { kind = "disabled" }
            var object: [String: Any] = ["kind": kind, "nodeId": nodeId, "stateKey": stateKey, "op": op.rawValue]
            object["compareTo"] = compareTo.map(value)
            return object
        case .textTemplate(let nodeId, let template): return ["kind": "text_template", "nodeId": nodeId, "template": template]
        case .computed(let targetKey, let op, let sourceKeys, let separator):
            var object: [String: Any] = ["kind": "computed", "targetKey": targetKey, "op": op.rawValue, "sourceKeys": sourceKeys]
            object["separator"] = separator
            return object
        }
    }

    private static func options(_ options: [GenUiSelectOption]) -> [[String: Any]] {
        options.map { option in
            var object: [String: Any] = ["value": option.value, "label": option.label]
            object["description"] = option.description
            return object
        }
    }

    static func node(_ node: GenUiNode) -> [String: Any] {
        var object: [String: Any]
        switch node {
        case .stack(let id, let direction, let gap, let align, let justify, let wrap, let children):
            object = ["type": "stack", "id": id, "children": children.map(self.node)]
            object["direction"] = direction?.rawValue
            object["gap"] = gap?.rawValue
            object["align"] = align?.rawValue
            object["justify"] = justify?.rawValue
            object["wrap"] = wrap
        case .grid(let id, let columns, let gap, let children):
            object = ["type": "grid", "id": id, "columns": columns, "children": children.map(self.node)]
            object["gap"] = gap?.rawValue
        case .section(let id, let title, let collapsible, let defaultCollapsed, let children):
            object = ["type": "section", "id": id, "title": title, "children": children.map(self.node)]
            object["collapsible"] = collapsible
            object["defaultCollapsed"] = defaultCollapsed
        case .divider(let id, let label):
            object = ["type": "divider", "id": id]
            object["label"] = label
        case .spacer(let id, let size):
            object = ["type": "spacer", "id": id]
            object["size"] = size?.rawValue
        case .tabs(let id, let stateKey, let tabs):
            object = ["type": "tabs", "id": id, "tabs": tabs.map { ["id": $0.id, "label": $0.label, "children": $0.children.map(self.node)] }]
            object["stateKey"] = stateKey
        case .heading(let id, let text, let level):
            object = ["type": "heading", "id": id, "text": text]
            object["level"] = level
        case .text(let id, let text, let style, let tone):
            object = ["type": "text", "id": id, "text": text]
            object["style"] = style?.rawValue
            object["tone"] = tone?.rawValue
        case .badge(let id, let label, let tone):
            object = ["type": "badge", "id": id, "label": label]
            object["tone"] = tone?.rawValue
        case .metric(let id, let label, let value, let delta, let unit):
            object = ["type": "metric", "id": id, "label": label, "value": value]
            object["delta"] = delta
            object["unit"] = unit
        case .keyValue(let id, let items):
            object = ["type": "key_value", "id": id, "items": items.map { item -> [String: Any] in
                var entry: [String: Any] = ["key": item.key, "value": item.value]
                entry["mono"] = item.mono
                return entry
            }]
        case .table(let id, let columns, let rows, let caption):
            object = ["type": "table", "id": id, "rows": rows, "columns": columns.map { column -> [String: Any] in
                var entry: [String: Any] = ["key": column.key, "label": column.label]
                entry["align"] = column.align?.rawValue
                entry["numeric"] = column.numeric
                return entry
            }]
            object["caption"] = caption
        case .code(let id, let code, let language, let copyable):
            object = ["type": "code", "id": id, "code": code]
            object["language"] = language
            object["copyable"] = copyable
        case .progress(let id, let value, let max, let label):
            object = ["type": "progress", "id": id, "value": value]
            object["max"] = max
            object["label"] = label
        case .callout(let id, let title, let body, let tone):
            object = ["type": "callout", "id": id, "body": body]
            object["title"] = title
            object["tone"] = tone?.rawValue
        case .list(let id, let style, let items):
            object = ["type": "list", "id": id, "items": items.map { item -> [String: Any] in
                var entry: [String: Any] = ["text": item.text]
                entry["checked"] = item.checked
                return entry
            }]
            object["style"] = style?.rawValue
        case .button(let id, let label, let intentId, let variant, let disabled):
            object = ["type": "button", "id": id, "label": label, "intentId": intentId]
            object["variant"] = variant?.rawValue
            object["disabled"] = disabled
        case .textInput(let id, let label, let stateKey, let placeholder, let multiline, let submitIntentId):
            object = ["type": "text_input", "id": id, "label": label, "stateKey": stateKey]
            object["placeholder"] = placeholder
            object["multiline"] = multiline
            object["submitIntentId"] = submitIntentId
        case .select(let id, let label, let stateKey, let choices):
            object = ["type": "select", "id": id, "label": label, "stateKey": stateKey, "options": options(choices)]
        case .toggle(let id, let label, let stateKey, let description):
            object = ["type": "toggle", "id": id, "label": label, "stateKey": stateKey]
            object["description"] = description
        case .slider(let id, let label, let stateKey, let min, let max, let step, let unit):
            object = ["type": "slider", "id": id, "label": label, "stateKey": stateKey, "min": min, "max": max]
            object["step"] = step
            object["unit"] = unit
        case .radioGroup(let id, let label, let stateKey, let choices):
            object = ["type": "radio_group", "id": id, "label": label, "stateKey": stateKey, "options": options(choices)]
        }
        return object
    }
}
