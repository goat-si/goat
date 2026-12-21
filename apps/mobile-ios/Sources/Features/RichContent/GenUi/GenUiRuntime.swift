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

    /// RN `formatStateScalar` for numbers (runtime.ts:58): JavaScript `String(number)` (ECMAScript Number::toString) built from
    /// Swift's shortest round-trip digits, and empty for NaN or Infinity. A card may hold any finite number, so nothing here
    /// converts to a fixed-width integer.
    static func numberText(_ value: Double) -> String {
        guard value.isFinite else { return "" }
        if value == 0 { return "0" }
        let described = String(describing: abs(value))
        let parts = described.split(separator: "e", maxSplits: 1)
        guard let significand = parts.first else { return "" }
        let mantissa = significand.split(separator: ".", maxSplits: 1, omittingEmptySubsequences: false)
        let whole = mantissa.first.map(String.init) ?? "", fraction = mantissa.count > 1 ? String(mantissa[1]) : ""
        var digits = Array(whole + fraction)
        var point = whole.count + (parts.count > 1 ? Int(parts[1]) ?? 0 : 0)
        while digits.first == "0" { digits.removeFirst(); point -= 1 }
        while digits.last == "0" { digits.removeLast() }
        guard let leading = digits.first else { return "0" }
        let sign = value < 0 ? "-" : ""
        let k = digits.count, n = point
        if k <= n, n <= 21 { return sign + String(digits) + String(repeating: "0", count: n - k) }
        if n > 0, n <= 21 { return sign + String(digits[..<n]) + "." + String(digits[n...]) }
        if n > -6, n <= 0 { return sign + "0." + String(repeating: "0", count: -n) + String(digits) }
        let exponent = n - 1
        let head = k == 1 ? String(leading) : String(leading) + "." + String(digits.dropFirst())
        return sign + head + "e" + (exponent < 0 ? "-" : "+") + String(abs(exponent))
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

    fileprivate static func isStrippedControl(_ unit: UInt16) -> Bool {
        unit <= 0x08 || unit == 0x0b || unit == 0x0c || (0x0e...0x1f).contains(unit) || unit == 0x7f
    }

    static func stripControls(_ text: String) -> String {
        String(String.UnicodeScalarView(text.unicodeScalars.filter { !($0.value < 0x80 && isStrippedControl(UInt16($0.value))) }))
    }

    private static func isKeyUnit(_ unit: UInt16) -> Bool {
        (48...57).contains(unit) || (65...90).contains(unit) || (97...122).contains(unit) || unit == 95 || unit == 46 || unit == 45
    }

    /// JavaScript's `\s` for one UTF-16 unit; every JavaScript whitespace character is in the BMP.
    private static func isJavaScriptWhitespace(_ unit: UInt16) -> Bool {
        Unicode.Scalar(unit).map(GenUiValidator.isJavaScriptWhitespace) ?? false
    }

    /// RN `interpolateGenUiTemplate` (runtime.ts:64-74): `{{key}}` plain-text interpolation, no evaluation, at most 8,192 UTF-16
    /// units. RN's pattern `/\{\{\s*([A-Za-z0-9_.-]{1,64})\s*\}\}/gu` is scanned by hand on UTF-16 units with JavaScript's
    /// whitespace: from each `{{`, whitespace, a key of 1 to 64 characters (a longer run cannot match), whitespace, `}}`;
    /// after a match the scan continues past it, after a miss at the next unit.
    static func interpolate(_ template: String, _ values: [String: GenUiStateValue]) -> String {
        let units = Array(template.utf16)
        let open: UInt16 = 0x7B, close: UInt16 = 0x7D
        // Built under the 8,192-unit limit with controls dropped as it goes, so a template that repeats a large value never
        // builds the whole text first (parity pass 18 P18G-10; RN builds it, runtime.ts:64-74).
        var rendered = BoundedText(limit: maxInterpolatedChars)
        var cursor = 0, index = 0
        while index + 1 < units.count, !rendered.isFull {
            guard units[index] == open, units[index + 1] == open else { index += 1; continue }
            var scan = index + 2
            while scan < units.count, isJavaScriptWhitespace(units[scan]) { scan += 1 }
            let keyStart = scan
            while scan < units.count, isKeyUnit(units[scan]), scan - keyStart <= 64 { scan += 1 }
            let keyLength = scan - keyStart
            guard (1...64).contains(keyLength) else { index += 1; continue }
            let keyEnd = scan
            while scan < units.count, isJavaScriptWhitespace(units[scan]) { scan += 1 }
            guard scan + 1 < units.count, units[scan] == close, units[scan + 1] == close else { index += 1; continue }
            rendered.append(String(decoding: units[cursor..<index], as: UTF16.self))
            rendered.append(scalarText(own(values, String(decoding: units[keyStart..<keyEnd], as: UTF16.self))))
            cursor = scan + 2
            index = cursor
        }
        rendered.append(String(decoding: units[cursor...], as: UTF16.self))
        return rendered.text
    }

    /// Text that keeps whole Unicode scalars up to a UTF-16 limit and drops ASCII controls (RN's sanitize, then `slice`).
    private struct BoundedText {
        let limit: Int
        private var scalars = String.UnicodeScalarView()
        private var units = 0
        private(set) var isFull = false
        init(limit: Int) { self.limit = limit }
        var text: String { String(scalars) }
        mutating func append(_ piece: String) {
            guard !isFull else { return }
            for scalar in piece.unicodeScalars where !(scalar.value < 0x80 && GenUiRuntime.isStrippedControl(UInt16(scalar.value))) {
                let width = scalar.utf16.count
                if units + width > limit { isFull = true; return }
                scalars.append(scalar)
                units += width
            }
        }
    }

    /// RN `text.slice(0, limit)` (runtime.ts:73) as close as a Swift String allows: every whole Unicode scalar that fits. Only a
    /// surrogate pair across the limit is left out, since a Swift String cannot hold half of one.
    static func prefix(_ text: String, utf16Units limit: Int) -> String {
        guard text.utf16.count > limit else { return text }
        var scalars = String.UnicodeScalarView()
        var units = 0
        for scalar in text.unicodeScalars {
            let width = scalar.utf16.count
            if units + width > limit { break }
            scalars.append(scalar)
            units += width
        }
        return String(scalars)
    }

    static func isTruthy(_ value: GenUiStateValue?) -> Bool {
        switch value {
        case nil, .null?, .bool(false)?: return false
        case .number(let number)?: return number != 0 && number.isFinite
        case .string(let string)?: return !GenUiValidator.jsTrimmed(string).isEmpty
        case .stringList(let list)?: return !list.isEmpty
        case .bool(true)?: return true
        }
    }

    /// JavaScript `===` on state values, with arrays compared item by item. Strings compare UTF-16 code units, as JavaScript
    /// does: Swift's `==` would also match canonically equivalent text such as a composed and a decomposed accent.
    static func equal(_ left: GenUiStateValue?, _ right: GenUiStateValue?) -> Bool {
        switch (left, right) {
        case (nil, nil): return true
        case (.number(let a)?, .number(let b)?): return a == b
        case (.string(let a)?, .string(let b)?): return a.utf16.elementsEqual(b.utf16)
        case (.stringList(let a)?, .stringList(let b)?):
            return a.count == b.count && zip(a, b).allSatisfy { $0.utf16.elementsEqual($1.utf16) }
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
        let trimmed = GenUiValidator.jsTrimmed(text)
        if trimmed.isEmpty { return 0 }
        switch trimmed {
        case "Infinity", "+Infinity": return .infinity
        case "-Infinity": return -.infinity
        default: break
        }
        let lower = GenUiValidator.asciiLowercased(trimmed)
        for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] where lower.hasPrefix(prefix) {
            return radixNumber(lower.dropFirst(2), bitsPerDigit: radix == 16 ? 4 : radix == 8 ? 3 : 1)
        }
        guard trimmed.allSatisfy({ "0123456789+-.eE".contains($0) }), let number = Double(trimmed) else { return .nan }
        return number
    }

    /// JavaScript's reading of hex, octal or binary digits of any length: the exact integer rounded to the nearest double,
    /// ties to even, Infinity past the largest double.
    private static func radixNumber(_ text: Substring, bitsPerDigit: Int) -> Double {
        guard !text.isEmpty else { return .nan }
        var bits: [Bool] = []
        for character in text {
            // ASCII only: `hexDigitValue` also reads full-width digits, which JavaScript's `Number()` refuses.
            guard character.isASCII, let digit = character.hexDigitValue, digit < 1 << bitsPerDigit else { return .nan }
            for shift in stride(from: bitsPerDigit - 1, through: 0, by: -1) {
                let bit = (digit >> shift) & 1 == 1
                if bit || !bits.isEmpty { bits.append(bit) }
            }
        }
        guard !bits.isEmpty else { return 0 }
        let significandBits = Double.significandBitCount + 1
        var top: UInt64 = 0
        for bit in bits.prefix(significandBits) { top = top << 1 | (bit ? 1 : 0) }
        guard bits.count > significandBits else { return Double(top) }
        let roundBit = bits[significandBits]
        let sticky = bits[(significandBits + 1)...].contains(true)
        if roundBit && (sticky || top & 1 == 1) { top += 1 }
        return Double(sign: .plus, exponent: bits.count - significandBits, significand: Double(top))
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
            return .string(boundedJoin(sources.map(scalarText).filter { !$0.isEmpty }, separator: separator ?? ", "))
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

    /// RN's join, stopped at the interpolation limit while it is built. RN has no bound here (runtime.ts:129-133), so a chain of
    /// joins that read the previous result grows a small card's state exponentially; every visible use of a value is cut to
    /// this many UTF-16 units anyway (`interpolate`).
    private static func boundedJoin(_ parts: [String], separator: String) -> String {
        var joined = String.UnicodeScalarView()
        var units = 0
        for (index, part) in parts.enumerated() {
            for piece in index == 0 ? [part] : [separator, part] {
                let width = piece.utf16.count
                guard units + width > maxInterpolatedChars else {
                    joined.append(contentsOf: piece.unicodeScalars)
                    units += width
                    continue
                }
                joined.append(contentsOf: prefix(piece, utf16Units: maxInterpolatedChars - units).unicodeScalars)
                return String(joined)
            }
        }
        return String(joined)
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
