import Foundation

struct GenUiCardSpec: Equatable {
    let version: Int
    let cardId: String
    let title: String?
    let subtitle: String?
    let root: GenUiNode
    let initialState: [String: GenUiStateValue]
    let bindings: [GenUiStateBinding]
    let intents: [String: GenUiIntent]
    let dismissible: Bool?
}

enum GenUiStateValue: Equatable {
    case null, bool(Bool), number(Double), string(String), stringList([String])
}

enum GenUiSpacing: String { case compact, `default`, relaxed }
enum GenUiDirection: String { case vertical, horizontal }
enum GenUiAlign: String { case start, center, end, stretch }
enum GenUiJustify: String { case start, center, end, between }
enum GenUiTone: String { case neutral, muted, info, danger }
enum GenUiButtonVariant: String { case primary, secondary, ghost, danger }
enum GenUiTextStyle: String { case body, muted, caption, mono }
enum GenUiListStyle: String { case unordered, ordered, checklist }
enum GenUiConditionOp: String { case truthy, falsy, equals, notEquals = "not_equals" }
enum GenUiComputedOp: String { case count, sum, join, not, equals, gt, lt }

struct GenUiTabItem: Equatable {
    let id: String
    let label: String
    let children: [GenUiNode]
}
struct GenUiKeyValueItem: Equatable { let key: String; let value: String; let mono: Bool? }
struct GenUiTableColumn: Equatable { let key: String; let label: String; let align: GenUiAlign?; let numeric: Bool? }
struct GenUiListItem: Equatable { let text: String; let checked: Bool? }
struct GenUiSelectOption: Equatable { let value: String; let label: String; let description: String? }

indirect enum GenUiNode: Equatable {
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
}

enum GenUiStateBinding: Equatable {
    case value(nodeId: String, stateKey: String, defaultValue: GenUiStateValue?)
    case visibility(nodeId: String, stateKey: String, op: GenUiConditionOp, compareTo: GenUiStateValue?)
    case disabled(nodeId: String, stateKey: String, op: GenUiConditionOp, compareTo: GenUiStateValue?)
    case textTemplate(nodeId: String, template: String)
    case computed(targetKey: String, op: GenUiComputedOp, sourceKeys: [String], separator: String?)
}

enum GenUiIntent: Equatable {
    case sendPrompt(promptTemplate: String)
    case submitForm(title: String?, fields: [String])
    case setState(stateKey: String, value: GenUiStateValue)
    case resetState
    case copyText(textTemplate: String)
    case openFile(relativePath: String, line: Int?)
    case runCommandProposal(commandTemplate: String, rationale: String?)
    case dismiss
}
