import Foundation

/// A card the validator refused: RN's code and message (`validate.ts` `GenUiParseResult`). `incomplete` marks a streaming card
/// whose JSON is not finished yet.
struct GenUiParseFailure: Error, Equatable {
    let code: String
    let message: String
    var incomplete: Bool = false
}

/// The strict Zone-A validator for GenUI v1 cards, a port of RN `packages/goat2-client/src/genui/validate.ts`. Untrusted model
/// output: every string is checked for egress and script markers, every identifier and path is checked, and the limits are
/// fixed. JSON booleans never pass as numbers (Foundation bridges both to NSNumber).
enum GenUiValidator {
    static let protocolVersion = 1
    static let maxCardBytes = 65_536
    static let maxNodes = 256
    static let maxDepth = 8
    static let maxBindings = 128
    static let maxIntents = 64
    static let maxStateEntries = 128
    static let maxStringChars = 4_096
    static let maxCollectionItems = 100

    static let forbiddenKeys: Set<String> = ["__proto__", "constructor", "prototype", "tostring", "valueof", "hasownproperty"]
    static let egressAndScriptMarkers = [
        "http://", "https://", "javascript:", "vbscript:", "data:", "blob:", "file:", "about:", "url(", "@import",
        "<script", "<iframe", "<object", "<embed",
    ]

    static func parse(_ raw: String, streaming: Bool = false) -> Result<GenUiCardSpec, GenUiParseFailure> {
        if raw.utf8.count > maxCardBytes {
            return .failure(GenUiParseFailure(code: "payload_too_large", message: "card exceeds \(maxCardBytes) UTF-8 bytes"))
        }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            return .failure(GenUiParseFailure(code: "empty", message: "empty card payload", incomplete: streaming))
        }
        let parsed: Any
        do {
            parsed = try JSONSerialization.jsonObject(with: Data(trimmed.utf8), options: [.fragmentsAllowed])
        } catch {
            return .failure(GenUiParseFailure(code: "invalid_json", message: "invalid JSON", incomplete: streaming))
        }
        do {
            return .success(try card(parsed))
        } catch let failure as GenUiParseFailure {
            return .failure(failure)
        } catch {
            return .failure(GenUiParseFailure(code: "validation_error", message: String(describing: error)))
        }
    }

    // MARK: Card

    private static func card(_ parsed: Any) throws -> GenUiCardSpec {
        guard let object = parsed as? [String: Any] else { throw reject("invalid_root", "card must be a JSON object") }
        guard let version = integer(object["version"]), version == protocolVersion else {
            throw reject("unsupported_version", "expected version \(protocolVersion)")
        }
        let cardId = try identifier("cardId", object["cardId"])
        let title = try optionalSafeText("title", object["title"])
        let subtitle = try optionalSafeText("subtitle", object["subtitle"])
        let dismissible = try optionalBool("dismissible", object["dismissible"])

        var initialState: [String: GenUiStateValue] = [:]
        if let rawState = present(object["initialState"]) {
            guard let entries = rawState as? [String: Any] else { throw reject("invalid_state", "initialState must be an object") }
            if entries.count > maxStateEntries { throw reject("too_many_state_entries", "initialState exceeds limit") }
            for (key, value) in entries {
                let safeKey = try identifier("initialState.key", key)
                initialState[safeKey] = try stateValue("initialState.\(safeKey)", value)
            }
        }

        var intents: [String: GenUiIntent] = [:]
        if let rawIntents = present(object["intents"]) {
            guard let entries = rawIntents as? [String: Any] else { throw reject("invalid_intents", "intents must be an object") }
            if entries.count > maxIntents { throw reject("too_many_intents", "intents exceeds limit") }
            for (key, value) in entries {
                let safeID = try identifier("intent.id", key)
                intents[safeID] = try intent(value)
            }
        }

        var bindings: [GenUiStateBinding] = []
        if let rawBindings = present(object["bindings"]) {
            guard let list = rawBindings as? [Any], list.count <= maxBindings else {
                throw reject("too_many_bindings", "bindings must be an array within bounds")
            }
            for entry in list { bindings.append(try binding(entry)) }
        }

        var counter = 0
        let root = try node(object["root"], depth: 1, counter: &counter, intents: intents)
        return GenUiCardSpec(version: version, cardId: cardId, title: title, subtitle: subtitle, root: root,
                             initialState: initialState, bindings: bindings, intents: intents, dismissible: dismissible)
    }

    // MARK: Primitives

    static func reject(_ code: String, _ message: String) -> GenUiParseFailure {
        GenUiParseFailure(code: code, message: message)
    }

    /// `undefined` and `null` are both absent, as RN's `!= null` checks.
    static func present(_ value: Any?) -> Any? {
        guard let value, !(value is NSNull) else { return nil }
        return value
    }

    static func isBool(_ value: Any?) -> Bool {
        guard let number = value as? NSNumber else { return false }
        return CFGetTypeID(number) == CFBooleanGetTypeID()
    }

    /// A JSON number (never a boolean).
    static func number(_ value: Any?) -> Double? {
        guard let number = value as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID() else { return nil }
        return number.doubleValue
    }

    /// A JSON number with an integral value (`Number.isInteger`).
    static func integer(_ value: Any?) -> Int? {
        guard let double = number(value), double.isFinite, double.rounded() == double,
              abs(double) < 9_007_199_254_740_992 else { return nil }
        return Int(double)
    }

    static func isValidIdentifier(_ value: Any?) -> Bool {
        guard let string = value as? String else { return false }
        let units = string.utf16
        guard !units.isEmpty, units.count <= 64 else { return false }
        for unit in units {
            let ok = (48...57).contains(unit) || (65...90).contains(unit) || (97...122).contains(unit) || unit == 95 || unit == 45 || unit == 46
            if !ok { return false }
        }
        return !forbiddenKeys.contains(asciiLowercased(string))
    }

    /// Lowercases A-Z only, as the contract's `to_ascii_lowercase` (validate.rs:125). A Unicode or locale-aware fold could turn
    /// U+0130 or U+212A into ASCII letters and change what a marker or host check sees.
    static func asciiLowercased(_ text: String) -> String {
        String(String.UnicodeScalarView(text.unicodeScalars.map { scalar in
            (65...90).contains(scalar.value) ? Unicode.Scalar(UInt8(scalar.value + 32)) : scalar
        }))
    }

    static func identifier(_ field: String, _ value: Any?) throws -> String {
        guard let string = value as? String, !string.isEmpty, string.utf16.count <= 64 else {
            throw reject("invalid_identifier", "\(field) must be 1..=64 ASCII characters")
        }
        if forbiddenKeys.contains(asciiLowercased(string)) { throw reject("forbidden_key", "\(field) uses a forbidden key") }
        if !isValidIdentifier(string) { throw reject("invalid_identifier", "\(field) contains disallowed characters") }
        return string
    }

    /// The contract's `has_protocol_relative_url` (validate.rs:79-110) on ASCII-lowercased text: `//` at the start or after
    /// whitespace, `(`, a quote or `=`, then the ASCII host characters; a host with a dot, `localhost`, `localhost:` or `[::1]`
    /// is refused. It refuses every host RN's pattern (validate.ts:137) refuses, plus hosts RN misses, such as `//a.b c`.
    static func hasProtocolRelativeURL(_ lower: String) -> Bool {
        let bytes = Array(lower.utf8)
        var index = 0
        while index + 2 < bytes.count {
            defer { index += 1 }
            guard bytes[index] == UInt8(ascii: "/"), bytes[index + 1] == UInt8(ascii: "/") else { continue }
            let boundary = index == 0 || [UInt8(ascii: " "), 9, 10, 13, UInt8(ascii: "("), UInt8(ascii: "\""), UInt8(ascii: "'"),
                                          UInt8(ascii: "=")].contains(bytes[index - 1])
            guard boundary else { continue }
            let hostBytes = bytes[(index + 2)...].prefix { byte in
                (48...57).contains(byte) || (97...122).contains(byte) || (65...90).contains(byte)
                    || [UInt8(ascii: "."), UInt8(ascii: "-"), UInt8(ascii: "["), UInt8(ascii: "]"), UInt8(ascii: ":")].contains(byte)
            }
            let host = String(decoding: hostBytes, as: UTF8.self)
            if !host.isEmpty, host.contains(".") || host == "localhost" || host.hasPrefix("localhost:") || host.hasPrefix("[::1]") {
                return true
            }
        }
        return false
    }

    static func safeText(_ field: String, _ value: Any?) throws -> String {
        guard let string = value as? String else { throw reject("invalid_string", "\(field) must be a string") }
        if string.utf16.count > maxStringChars { throw reject("string_too_long", "\(field) exceeds \(maxStringChars) chars") }
        if string.contains("\u{0}") { throw reject("invalid_control_char", "\(field) contains NUL byte") }
        let lower = asciiLowercased(string)
        for marker in egressAndScriptMarkers where lower.contains(marker) {
            throw reject("egress_or_script_blocked", "\(field) contains disallowed token \(marker)")
        }
        if hasProtocolRelativeURL(lower) {
            throw reject("egress_or_script_blocked", "\(field) contains protocol-relative URL marker")
        }
        return string
    }

    static func optionalSafeText(_ field: String, _ value: Any?) throws -> String? {
        guard let value = present(value) else { return nil }
        return try safeText(field, value)
    }

    static func optionalBool(_ field: String, _ value: Any?) throws -> Bool? {
        guard let value = present(value) else { return nil }
        guard isBool(value), let number = value as? NSNumber else { throw reject("invalid_boolean", "\(field) must be boolean") }
        return number.boolValue
    }

    static func optionalEnum<T: RawRepresentable>(_ field: String, _ value: Any?, _ type: T.Type) throws -> T? where T.RawValue == String {
        guard let value = present(value) else { return nil }
        guard let string = value as? String, let parsed = T(rawValue: string) else {
            throw reject("invalid_enum", "\(field) has invalid value")
        }
        return parsed
    }

    /// The workspace-relative path of an `open_file` intent: no traversal, scheme, drive, home or encoded separator
    /// (RN `validateGenUiRelativePath`).
    static func relativePath(_ value: Any?) throws -> String {
        // RN counts UTF-16 units (validate.ts:168), the contract UTF-8 bytes (validate.rs:153); UTF-8 is never shorter.
        guard let raw = value as? String, !raw.isEmpty, raw.utf16.count <= 512, raw.utf8.count <= 512 else {
            throw reject("invalid_path", "relativePath must be 1..=512 bytes")
        }
        if raw.utf16.contains(where: { $0 < 0x20 || $0 == 0x7f }) {
            throw reject("invalid_path", "relativePath contains control characters")
        }
        let normalized = raw.replacingOccurrences(of: "\\", with: "/")
        let lower = asciiLowercased(normalized)
        let hasScheme = lower.range(of: #"^[a-z][a-z0-9+.-]*:"#, options: .regularExpression) != nil
        if normalized.hasPrefix("/") || lower.hasPrefix("file:") || hasScheme
            || lower.contains("%2e") || lower.contains("%2f") || lower.contains("%5c") {
            throw reject("unsafe_path", "relativePath must be workspace-relative")
        }
        if normalized.hasPrefix("~") { throw reject("unsafe_path", "relativePath cannot start with ~") }
        if normalized.utf16.count >= 2, normalized.range(of: #"^[A-Za-z]:"#, options: .regularExpression) != nil {
            throw reject("unsafe_path", "relativePath cannot specify a drive letter")
        }
        for segment in normalized.split(separator: "/", omittingEmptySubsequences: false)
        where segment.isEmpty || segment == "." || segment == ".." {
            throw reject("unsafe_path", "relativePath cannot contain empty, `.`, or `..` segments")
        }
        return normalized
    }

    static func stateValue(_ field: String, _ value: Any?) throws -> GenUiStateValue {
        // A missing value is refused; only JSON `null` is the null state (RN `parseStateValue`).
        guard let value else { throw reject("invalid_state_value", "\(field) must be null, boolean, number, string, or string[]") }
        if value is NSNull { return .null }
        if isBool(value), let number = value as? NSNumber { return .bool(number.boolValue) }
        if let double = number(value) {
            guard double.isFinite else { throw reject("invalid_number", "\(field) must be finite") }
            return .number(double)
        }
        if value is String { return .string(try safeText(field, value)) }
        if let list = value as? [Any] {
            if list.count > maxCollectionItems { throw reject("collection_too_large", "\(field) exceeds limit") }
            return .stringList(try list.enumerated().map { try safeText("\(field)[\($0.offset)]", $0.element) })
        }
        throw reject("invalid_state_value", "\(field) must be null, boolean, number, string, or string[]")
    }
}
