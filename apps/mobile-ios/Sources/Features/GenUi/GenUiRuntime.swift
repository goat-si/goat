import Foundation

/// A card's local state (RN `GenUiCardState`).
struct GenUiCardState: Equatable {
    var values: [String: GenUiStateValue]
    var dismissed: Bool
}

enum GenUiStateAction: Equatable {
    case set(key: String, value: GenUiStateValue)
    case reset
    case dismiss
}

/// The 5 bindings evaluated against the state (RN `GenUiEvaluatedBindings`).
struct GenUiEvaluatedBindings: Equatable {
    var values: [String: GenUiStateValue]
    var hiddenNodeIds: Set<String>
    var disabledNodeIds: Set<String>
    var textOverrides: [String: String]
    var valueKeyByNodeId: [String: String]
}

/// An intent resolved against the current state (RN `GenUiResolvedIntent`).
enum GenUiResolvedIntent: Equatable {
    case sendPrompt(text: String)
    case submitForm(title: String?, payload: [String: GenUiStateValue], summaryText: String)
    case setState(stateKey: String, value: GenUiStateValue)
    case resetState
    case copyText(text: String)
    case openFile(relativePath: String, line: Int?)
    case runCommandProposal(command: String, rationale: String?)
    case dismiss
}

/// The deterministic state engine, binding evaluator and intent resolver of RN `packages/goat2-client/src/genui/runtime.ts`.
enum GenUiRuntime {
    static let maxInterpolatedChars = 8_192

    private static func own(_ values: [String: GenUiStateValue], _ key: String) -> GenUiStateValue? {
        GenUiValidator.isValidIdentifier(key) ? values[key] : nil
    }

    private static func valid(_ values: [String: GenUiStateValue]) -> [String: GenUiStateValue] {
        values.filter { GenUiValidator.isValidIdentifier($0.key) }
    }

    /// JavaScript `String(number)` for the values cards hold.
    static func numberText(_ value: Double) -> String {
        guard value.isFinite else { return "" }
        if value == value.rounded(), abs(value) < 1e21 { return String(Int64(value)) }
        return String(value)
    }

    /// RN `formatStateScalar`: safe plain text, control characters removed.
    static func scalarText(_ value: GenUiStateValue?) -> String {
        switch value {
        case nil, .null?: return ""
        case .bool(let flag)?: return flag ? "true" : "false"
        case .number(let number)?: return numberText(number)
        case .stringList(let list)?: return list.joined(separator: ", ")
        case .string(let string)?: return stripControls(string)
        }
    }

    private static func isStrippedControl(_ unit: UInt16) -> Bool {
        unit <= 0x08 || unit == 0x0b || unit == 0x0c || (0x0e...0x1f).contains(unit) || unit == 0x7f
    }

    static func stripControls(_ text: String) -> String {
        String(String.UnicodeScalarView(text.unicodeScalars.filter { !($0.value < 0x80 && isStrippedControl(UInt16($0.value))) }))
    }

    private static let templateKey = try! NSRegularExpression(pattern: #"\{\{\s*([A-Za-z0-9_.-]{1,64})\s*\}\}"#)

    /// RN `interpolateGenUiTemplate`: `{{key}}` plain-text interpolation, no evaluation, at most 8,192 UTF-16 units.
    static func interpolate(_ template: String, _ values: [String: GenUiStateValue]) -> String {
        let source = template as NSString
        var rendered = ""
        var cursor = 0
        for match in templateKey.matches(in: template, range: NSRange(location: 0, length: source.length)) {
            rendered += source.substring(with: NSRange(location: cursor, length: match.range.location - cursor))
            rendered += scalarText(own(values, source.substring(with: match.range(at: 1))))
            cursor = match.range.location + match.range.length
        }
        rendered += source.substring(from: cursor)
        let sanitized = stripControls(rendered)
        guard sanitized.utf16.count > maxInterpolatedChars else { return sanitized }
        var bounded = ""
        var units = 0
        for character in sanitized {
            let width = character.utf16.count
            if units + width > maxInterpolatedChars { break }
            bounded.append(character)
            units += width
        }
        return bounded
    }

    static func isTruthy(_ value: GenUiStateValue?) -> Bool {
        switch value {
        case nil, .null?, .bool(false)?: return false
        case .number(let number)?: return number != 0 && number.isFinite
        case .string(let string)?: return !string.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        case .stringList(let list)?: return !list.isEmpty
        case .bool(true)?: return true
        }
    }

    /// JavaScript `===` on state values, with arrays compared item by item.
    static func equal(_ left: GenUiStateValue?, _ right: GenUiStateValue?) -> Bool {
        switch (left, right) {
        case (nil, nil): return true
        case (.number(let a)?, .number(let b)?): return a == b
        default: return left == right
        }
    }

    private static func condition(_ op: GenUiConditionOp, _ current: GenUiStateValue?, _ compareTo: GenUiStateValue?) -> Bool {
        switch op {
        case .truthy: return isTruthy(current)
        case .falsy: return !isTruthy(current)
        case .equals: return equal(current, compareTo)
        case .notEquals: return !equal(current, compareTo)
        }
    }

    /// JavaScript `Number(value)` for state values.
    static func jsNumber(_ value: GenUiStateValue?) -> Double {
        switch value {
        case nil: return .nan
        case .null?: return 0
        case .bool(let flag)?: return flag ? 1 : 0
        case .number(let number)?: return number
        case .string(let string)?: return jsNumber(string)
        case .stringList(let list)?: return list.count > 1 ? .nan : jsNumber(list.first ?? "")
        }
    }

    static func jsNumber(_ text: String) -> Double {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return 0 }
        switch trimmed {
        case "Infinity", "+Infinity": return .infinity
        case "-Infinity": return -.infinity
        default: break
        }
        let lower = trimmed.lowercased()
        for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] where lower.hasPrefix(prefix) {
            return UInt64(lower.dropFirst(2), radix: radix).map(Double.init) ?? .nan
        }
        guard trimmed.allSatisfy({ "0123456789+-.eE".contains($0) }), let number = Double(trimmed) else { return .nan }
        return number
    }

    private static func computed(_ op: GenUiComputedOp, _ sources: [GenUiStateValue?], separator: String?) -> GenUiStateValue {
        switch op {
        case .count:
            return .number(Double(sources.reduce(0) { total, value in
                if case .stringList(let list)? = value { return total + list.count }
                return total + (isTruthy(value) ? 1 : 0)
            }))
        case .sum:
            return .number(sources.reduce(0.0) { total, value in
                switch value {
                case .number(let number)? where number.isFinite: return total + number
                case .string(let string)?:
                    let parsed = jsNumber(string)
                    return parsed.isFinite ? total + parsed : total
                default: return total
                }
            })
        case .join:
            return .string(sources.map(scalarText).filter { !$0.isEmpty }.joined(separator: separator ?? ", "))
        case .not:
            return .bool(!isTruthy(sources.first ?? nil))
        case .equals:
            return .bool(sources.count >= 2 ? equal(sources[0], sources[1]) : false)
        case .gt, .lt:
            let a = jsNumber(sources.first ?? nil), b = jsNumber(sources.count > 1 ? sources[1] : nil)
            guard a.isFinite, b.isFinite else { return .bool(false) }
            return .bool(op == .gt ? a > b : a < b)
        }
    }

    /// RN `createGenUiCardState`: the initial state plus value-binding defaults.
    static func initialState(_ spec: GenUiCardSpec) -> GenUiCardState {
        var values = valid(spec.initialState)
        for case .value(_, let stateKey, let defaultValue?) in spec.bindings where own(values, stateKey) == nil {
            if GenUiValidator.isValidIdentifier(stateKey) { values[stateKey] = defaultValue }
        }
        return GenUiCardState(values: values, dismissed: false)
    }

    /// RN `reduceGenUiCardState`.
    static func reduce(_ spec: GenUiCardSpec, _ state: GenUiCardState, _ action: GenUiStateAction) -> GenUiCardState {
        switch action {
        case .set(let key, let value):
            guard GenUiValidator.isValidIdentifier(key) else { return state }
            var next = state
            next.values = valid(state.values)
            next.values[key] = value
            return next
        case .reset:
            return initialState(spec)
        case .dismiss:
            var next = state
            next.dismissed = true
            return next
        }
    }

    /// RN `evaluateGenUiBindings`: value defaults, then computed values, then visibility, disabled and text templates.
    static func evaluate(_ spec: GenUiCardSpec, _ state: GenUiCardState) -> GenUiEvaluatedBindings {
        var result = GenUiEvaluatedBindings(values: valid(state.values), hiddenNodeIds: [], disabledNodeIds: [],
                                            textOverrides: [:], valueKeyByNodeId: [:])
        for case .value(let nodeId, let stateKey, let defaultValue) in spec.bindings {
            result.valueKeyByNodeId[nodeId] = stateKey
            if let defaultValue, own(result.values, stateKey) == nil, GenUiValidator.isValidIdentifier(stateKey) {
                result.values[stateKey] = defaultValue
            }
        }
        for case .computed(let targetKey, let op, let sourceKeys, let separator) in spec.bindings
        where GenUiValidator.isValidIdentifier(targetKey) {
            result.values[targetKey] = computed(op, sourceKeys.map { own(result.values, $0) }, separator: separator)
        }
        for binding in spec.bindings {
            switch binding {
            case .visibility(let nodeId, let stateKey, let op, let compareTo):
                if !condition(op, own(result.values, stateKey), compareTo) { result.hiddenNodeIds.insert(nodeId) }
            case .disabled(let nodeId, let stateKey, let op, let compareTo):
                if condition(op, own(result.values, stateKey), compareTo) { result.disabledNodeIds.insert(nodeId) }
            case .textTemplate(let nodeId, let template):
                result.textOverrides[nodeId] = interpolate(template, result.values)
            case .value, .computed:
                break
            }
        }
        return result
    }

    /// RN `resolveGenUiIntent`: a named intent against the current state; nil for an unknown or invalid one.
    static func resolve(_ intentId: String, _ spec: GenUiCardSpec, _ state: GenUiCardState) -> GenUiResolvedIntent? {
        guard GenUiValidator.isValidIdentifier(intentId), let intent = spec.intents[intentId] else { return nil }
        let values = evaluate(spec, state).values
        switch intent {
        case .sendPrompt(let template):
            return .sendPrompt(text: interpolate(template, values))
        case .submitForm(let title, let fields):
            var payload: [String: GenUiStateValue] = [:]
            // RN pushes the title only when it is non-empty (`if (intent.title)`).
            var lines: [String] = title.flatMap { $0.isEmpty ? nil : [$0] } ?? []
            for field in fields where GenUiValidator.isValidIdentifier(field) {
                let value = own(values, field) ?? .null
                payload[field] = value
                lines.append("- \(field): \(scalarText(value))")
            }
            return .submitForm(title: title, payload: payload, summaryText: lines.joined(separator: "\n"))
        case .setState(let stateKey, let value):
            return .setState(stateKey: stateKey, value: value)
        case .resetState:
            return .resetState
        case .copyText(let template):
            return .copyText(text: interpolate(template, values))
        case .openFile(let relativePath, let line):
            guard let path = try? GenUiValidator.relativePath(relativePath) else { return nil }
            return .openFile(relativePath: path, line: line)
        case .runCommandProposal(let template, let rationale):
            return .runCommandProposal(command: interpolate(template, values), rationale: rationale)
        case .dismiss:
            return .dismiss
        }
    }
}
