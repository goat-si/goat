import Foundation

struct GenUiCardSpec: Equatable, Decodable {
    let version: Int
    let cardId: String
    let title: String?
    let subtitle: String?
    let root: GenUiNode
    let initialState: [String: GenUiStateValue]
    let bindings: [GenUiStateBinding]
    let intents: [String: GenUiIntent]
    let dismissible: Bool?

    init(
        version: Int,
        cardId: String,
        title: String?,
        subtitle: String?,
        root: GenUiNode,
        initialState: [String: GenUiStateValue],
        bindings: [GenUiStateBinding],
        intents: [String: GenUiIntent],
        dismissible: Bool?
    ) {
        self.version = version
        self.cardId = cardId
        self.title = title
        self.subtitle = subtitle
        self.root = root
        self.initialState = initialState
        self.bindings = bindings
        self.intents = intents
        self.dismissible = dismissible
    }

    private enum CodingKeys: String, CodingKey {
        case version, cardId, title, subtitle, root, initialState, bindings, intents, dismissible
    }

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        version = try c.decode(Int.self, forKey: .version)
        cardId = try c.decode(String.self, forKey: .cardId)
        title = try c.decodeIfPresent(String.self, forKey: .title)
        subtitle = try c.decodeIfPresent(String.self, forKey: .subtitle)
        root = try c.decode(GenUiNode.self, forKey: .root)
        initialState = try c.decodeIfPresent([String: GenUiStateValue].self, forKey: .initialState) ?? [:]
        bindings = try c.decodeIfPresent([GenUiStateBinding].self, forKey: .bindings) ?? []
        intents = try c.decodeIfPresent([String: GenUiIntent].self, forKey: .intents) ?? [:]
        dismissible = try c.decodeIfPresent(Bool.self, forKey: .dismissible)
    }
}

enum GenUiStateValue: Equatable, Decodable {
    case null, bool(Bool), number(Double), string(String), stringList([String])

    init(from decoder: any Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { self = .null; return }
        if let value = try? c.decode(Bool.self) { self = .bool(value); return }
        if let value = try? c.decode(Double.self) { self = .number(value); return }
        if let value = try? c.decode(String.self) { self = .string(value); return }
        if let value = try? c.decode([String].self) { self = .stringList(value); return }
        throw DecodingError.typeMismatch(GenUiStateValue.self, .init(codingPath: decoder.codingPath, debugDescription: "Unsupported GenUiStateValue"))
    }
}

enum GenUiSpacing: String, Decodable { case compact, `default`, relaxed }
enum GenUiDirection: String, Decodable { case vertical, horizontal }
enum GenUiAlign: String, Decodable { case start, center, end, stretch }
enum GenUiJustify: String, Decodable { case start, center, end, between }
enum GenUiTone: String, Decodable { case neutral, muted, info, danger }
enum GenUiButtonVariant: String, Decodable { case primary, secondary, ghost, danger }
enum GenUiTextStyle: String, Decodable { case body, muted, caption, mono }
enum GenUiListStyle: String, Decodable { case unordered, ordered, checklist }
enum GenUiConditionOp: String, Decodable { case truthy, falsy, equals, notEquals = "not_equals" }
enum GenUiComputedOp: String, Decodable { case count, sum, join, not, equals, gt, lt }

struct GenUiTabItem: Equatable, Decodable {
    let id: String
    let label: String
    let children: [GenUiNode]
}
struct GenUiKeyValueItem: Equatable, Decodable { let key: String; let value: String; let mono: Bool? }
struct GenUiTableColumn: Equatable, Decodable { let key: String; let label: String; let align: GenUiAlign?; let numeric: Bool? }
struct GenUiListItem: Equatable, Decodable { let text: String; let checked: Bool? }
struct GenUiSelectOption: Equatable, Decodable { let value: String; let label: String; let description: String? }

indirect enum GenUiNode: Equatable, Decodable {
    case stack(id: String, direction: GenUiDirection?, gap: GenUiSpacing?, align: GenUiAlign?, justify: GenUiJustify?, wrap: Bool?, children: [GenUiNode])
    case grid(id: String, columns: Int, gap: GenUiSpacing?, children: [GenUiNode])
    case section(id: String, title: String, collapsible: Bool?, defaultCollapsed: Bool?, children: [GenUiNode])
    case divider(id: String, label: String?)
    case spacer(id: String, size: GenUiSpacing?)
    case tabs(id: String, stateKey: String?, tabs: [GenUiTabItem])
    case heading(id: String, text: String, level: Int?)
    case text(id: String, text: String, style: GenUiTextStyle?, tone: GenUiTone?)
    case badge(id: String, label: String, tone: GenUiTone?)
    case metric(id: String, label: String, value: String, delta: String?, unit: String?)
    case keyValue(id: String, items: [GenUiKeyValueItem])
    case table(id: String, columns: [GenUiTableColumn], rows: [[String]], caption: String?)
    case code(id: String, code: String, language: String?, copyable: Bool?)
    case progress(id: String, value: Double, max: Double?, label: String?)
    case callout(id: String, title: String?, body: String, tone: GenUiTone?)
    case list(id: String, style: GenUiListStyle?, items: [GenUiListItem])
    case button(id: String, label: String, intentId: String, variant: GenUiButtonVariant?, disabled: Bool?)
    case textInput(id: String, label: String, stateKey: String, placeholder: String?, multiline: Bool?, submitIntentId: String?)
    case select(id: String, label: String, stateKey: String, options: [GenUiSelectOption])
    case toggle(id: String, label: String, stateKey: String, description: String?)
    case slider(id: String, label: String, stateKey: String, min: Double, max: Double, step: Double?, unit: String?)
    case radioGroup(id: String, label: String, stateKey: String, options: [GenUiSelectOption])

    private enum CodingKeys: String, CodingKey {
        case type, id, direction, gap, align, justify, wrap, children, columns, title, collapsible, defaultCollapsed
        case label, size, stateKey, tabs, text, level, style, tone, value, delta, unit, items, rows, caption
        case code, language, copyable, max, body, intentId, variant, disabled, placeholder, multiline, submitIntentId
        case options, description, min, step
    }

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let type = try c.decode(String.self, forKey: .type)
        let id = try c.decode(String.self, forKey: .id)
        switch type {
        case "stack":
            self = .stack(id: id, direction: try c.decodeIfPresent(GenUiDirection.self, forKey: .direction),
                          gap: try c.decodeIfPresent(GenUiSpacing.self, forKey: .gap), align: try c.decodeIfPresent(GenUiAlign.self, forKey: .align),
                          justify: try c.decodeIfPresent(GenUiJustify.self, forKey: .justify), wrap: try c.decodeIfPresent(Bool.self, forKey: .wrap),
                          children: try c.decode([GenUiNode].self, forKey: .children))
        case "grid":
            self = .grid(id: id, columns: try c.decode(Int.self, forKey: .columns), gap: try c.decodeIfPresent(GenUiSpacing.self, forKey: .gap),
                         children: try c.decode([GenUiNode].self, forKey: .children))
        case "section":
            self = .section(id: id, title: try c.decode(String.self, forKey: .title), collapsible: try c.decodeIfPresent(Bool.self, forKey: .collapsible),
                            defaultCollapsed: try c.decodeIfPresent(Bool.self, forKey: .defaultCollapsed), children: try c.decode([GenUiNode].self, forKey: .children))
        case "divider": self = .divider(id: id, label: try c.decodeIfPresent(String.self, forKey: .label))
        case "spacer": self = .spacer(id: id, size: try c.decodeIfPresent(GenUiSpacing.self, forKey: .size))
        case "tabs": self = .tabs(id: id, stateKey: try c.decodeIfPresent(String.self, forKey: .stateKey), tabs: try c.decode([GenUiTabItem].self, forKey: .tabs))
        case "heading": self = .heading(id: id, text: try c.decode(String.self, forKey: .text), level: try c.decodeIfPresent(Int.self, forKey: .level))
        case "text": self = .text(id: id, text: try c.decode(String.self, forKey: .text), style: try c.decodeIfPresent(GenUiTextStyle.self, forKey: .style), tone: try c.decodeIfPresent(GenUiTone.self, forKey: .tone))
        case "badge": self = .badge(id: id, label: try c.decode(String.self, forKey: .label), tone: try c.decodeIfPresent(GenUiTone.self, forKey: .tone))
        case "metric": self = .metric(id: id, label: try c.decode(String.self, forKey: .label), value: try c.decode(String.self, forKey: .value), delta: try c.decodeIfPresent(String.self, forKey: .delta), unit: try c.decodeIfPresent(String.self, forKey: .unit))
        case "key_value": self = .keyValue(id: id, items: try c.decode([GenUiKeyValueItem].self, forKey: .items))
        case "table": self = .table(id: id, columns: try c.decode([GenUiTableColumn].self, forKey: .columns), rows: try c.decode([[String]].self, forKey: .rows), caption: try c.decodeIfPresent(String.self, forKey: .caption))
        case "code": self = .code(id: id, code: try c.decode(String.self, forKey: .code), language: try c.decodeIfPresent(String.self, forKey: .language), copyable: try c.decodeIfPresent(Bool.self, forKey: .copyable))
        case "progress": self = .progress(id: id, value: try c.decode(Double.self, forKey: .value), max: try c.decodeIfPresent(Double.self, forKey: .max), label: try c.decodeIfPresent(String.self, forKey: .label))
        case "callout": self = .callout(id: id, title: try c.decodeIfPresent(String.self, forKey: .title), body: try c.decode(String.self, forKey: .body), tone: try c.decodeIfPresent(GenUiTone.self, forKey: .tone))
        case "list": self = .list(id: id, style: try c.decodeIfPresent(GenUiListStyle.self, forKey: .style), items: try c.decode([GenUiListItem].self, forKey: .items))
        case "button": self = .button(id: id, label: try c.decode(String.self, forKey: .label), intentId: try c.decode(String.self, forKey: .intentId), variant: try c.decodeIfPresent(GenUiButtonVariant.self, forKey: .variant), disabled: try c.decodeIfPresent(Bool.self, forKey: .disabled))
        case "text_input": self = .textInput(id: id, label: try c.decode(String.self, forKey: .label), stateKey: try c.decode(String.self, forKey: .stateKey), placeholder: try c.decodeIfPresent(String.self, forKey: .placeholder), multiline: try c.decodeIfPresent(Bool.self, forKey: .multiline), submitIntentId: try c.decodeIfPresent(String.self, forKey: .submitIntentId))
        case "select": self = .select(id: id, label: try c.decode(String.self, forKey: .label), stateKey: try c.decode(String.self, forKey: .stateKey), options: try c.decode([GenUiSelectOption].self, forKey: .options))
        case "toggle": self = .toggle(id: id, label: try c.decode(String.self, forKey: .label), stateKey: try c.decode(String.self, forKey: .stateKey), description: try c.decodeIfPresent(String.self, forKey: .description))
        case "slider": self = .slider(id: id, label: try c.decode(String.self, forKey: .label), stateKey: try c.decode(String.self, forKey: .stateKey), min: try c.decode(Double.self, forKey: .min), max: try c.decode(Double.self, forKey: .max), step: try c.decodeIfPresent(Double.self, forKey: .step), unit: try c.decodeIfPresent(String.self, forKey: .unit))
        case "radio_group": self = .radioGroup(id: id, label: try c.decode(String.self, forKey: .label), stateKey: try c.decode(String.self, forKey: .stateKey), options: try c.decode([GenUiSelectOption].self, forKey: .options))
        default: throw DecodingError.dataCorruptedError(forKey: .type, in: c, debugDescription: "Unknown GenUiNode type \(type)")
        }
    }
}

enum GenUiStateBinding: Equatable, Decodable {
    case value(nodeId: String, stateKey: String, defaultValue: GenUiStateValue?)
    case visibility(nodeId: String, stateKey: String, op: GenUiConditionOp, compareTo: GenUiStateValue?)
    case disabled(nodeId: String, stateKey: String, op: GenUiConditionOp, compareTo: GenUiStateValue?)
    case textTemplate(nodeId: String, template: String)
    case computed(targetKey: String, op: GenUiComputedOp, sourceKeys: [String], separator: String?)

    private enum CodingKeys: String, CodingKey {
        case kind, nodeId, stateKey, defaultValue, op, compareTo, template, targetKey, sourceKeys, separator
    }

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try c.decode(String.self, forKey: .kind)
        switch kind {
        case "value": self = .value(nodeId: try c.decode(String.self, forKey: .nodeId), stateKey: try c.decode(String.self, forKey: .stateKey), defaultValue: try c.decodeIfPresent(GenUiStateValue.self, forKey: .defaultValue))
        case "visibility": self = .visibility(nodeId: try c.decode(String.self, forKey: .nodeId), stateKey: try c.decode(String.self, forKey: .stateKey), op: try c.decode(GenUiConditionOp.self, forKey: .op), compareTo: try c.decodeIfPresent(GenUiStateValue.self, forKey: .compareTo))
        case "disabled": self = .disabled(nodeId: try c.decode(String.self, forKey: .nodeId), stateKey: try c.decode(String.self, forKey: .stateKey), op: try c.decode(GenUiConditionOp.self, forKey: .op), compareTo: try c.decodeIfPresent(GenUiStateValue.self, forKey: .compareTo))
        case "text_template": self = .textTemplate(nodeId: try c.decode(String.self, forKey: .nodeId), template: try c.decode(String.self, forKey: .template))
        case "computed": self = .computed(targetKey: try c.decode(String.self, forKey: .targetKey), op: try c.decode(GenUiComputedOp.self, forKey: .op), sourceKeys: try c.decode([String].self, forKey: .sourceKeys), separator: try c.decodeIfPresent(String.self, forKey: .separator))
        default: throw DecodingError.dataCorruptedError(forKey: .kind, in: c, debugDescription: "Unknown GenUiStateBinding kind \(kind)")
        }
    }
}

enum GenUiIntent: Equatable, Decodable {
    case sendPrompt(promptTemplate: String)
    case submitForm(title: String?, fields: [String])
    case setState(stateKey: String, value: GenUiStateValue)
    case resetState
    case copyText(textTemplate: String)
    case openFile(relativePath: String, line: Int?)
    case runCommandProposal(commandTemplate: String, rationale: String?)
    case dismiss

    private enum CodingKeys: String, CodingKey {
        case kind, promptTemplate, title, fields, stateKey, value, textTemplate, relativePath, line, commandTemplate, rationale
    }

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try c.decode(String.self, forKey: .kind)
        switch kind {
        case "send_prompt": self = .sendPrompt(promptTemplate: try c.decode(String.self, forKey: .promptTemplate))
        case "submit_form": self = .submitForm(title: try c.decodeIfPresent(String.self, forKey: .title), fields: try c.decode([String].self, forKey: .fields))
        case "set_state": self = .setState(stateKey: try c.decode(String.self, forKey: .stateKey), value: try c.decode(GenUiStateValue.self, forKey: .value))
        case "reset_state": self = .resetState
        case "copy_text": self = .copyText(textTemplate: try c.decode(String.self, forKey: .textTemplate))
        case "open_file": self = .openFile(relativePath: try c.decode(String.self, forKey: .relativePath), line: try c.decodeIfPresent(Int.self, forKey: .line))
        case "run_command_proposal": self = .runCommandProposal(commandTemplate: try c.decode(String.self, forKey: .commandTemplate), rationale: try c.decodeIfPresent(String.self, forKey: .rationale))
        case "dismiss": self = .dismiss
        default: throw DecodingError.dataCorruptedError(forKey: .kind, in: c, debugDescription: "Unknown GenUiIntent kind \(kind)")
        }
    }
}
