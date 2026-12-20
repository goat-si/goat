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
        // JavaScript's trim (RN `raw.trim()`): Foundation's set also removes U+0085, which JSON.parse would refuse.
        let trimmed = jsTrimmed(raw)
        if trimmed.isEmpty {
            return .failure(GenUiParseFailure(code: "empty", message: "empty card payload", incomplete: streaming))
        }
        let parsed: GenUiJSON.CardDocument
        do {
            // serde_json's reading of a card, not Foundation's (GenUiJSON): duplicate fields, integer literals, exact keys.
            parsed = try GenUiJSON.parseCard(trimmed)
        } catch {
            return .failure(GenUiParseFailure(code: "invalid_json", message: "invalid JSON", incomplete: streaming))
        }
        do {
            return .success(try card(parsed.root, shadowed: parsed.shadowed))
        } catch let failure as GenUiParseFailure {
            return .failure(failure)
        } catch {
            return .failure(GenUiParseFailure(code: "validation_error", message: String(describing: error)))
        }
    }

    // MARK: Card


    private static func card(_ parsed: Any, shadowed: [String: [Any]]) throws -> GenUiCardSpec {
        guard let object = parsed as? [String: Any] else { throw reject("invalid_root", "card must be a JSON object") }
        guard let version = integer(object["version"]), version == protocolVersion else {
            throw reject("unsupported_version", "expected version \(protocolVersion)")
        }
        let cardId = try identifier("cardId", object["cardId"])
        let title = try optionalSafeText("title", object["title"])
        let subtitle = try optionalSafeText("subtitle", object["subtitle"])
        let dismissible = try optionalBool("dismissible", object["dismissible"])
        // serde `default` without `Option`: absent is empty, null is refused (parity pass 18 P18G-06).
        for field in ["initialState", "bindings", "intents"] where object[field] is NSNull {
            throw reject("invalid_\(field)", "\(field) cannot be null")
        }

        var initialState: [String: GenUiStateValue] = [:]
        if let rawState = present(object["initialState"]) {
            guard let entries = rawState as? [String: Any] else { throw reject("invalid_state", "initialState must be an object") }
            if entries.count > maxStateEntries { throw reject("too_many_state_entries", "initialState exceeds limit") }
            for (key, value) in entries {
                let safeKey = try identifier("initialState.key", key)
                initialState[safeKey] = try stateValue("initialState.\(safeKey)", value)
            }
            // An earlier duplicate must be a state value too (serde reads every entry); native applies the full rules to it.
            for value in shadowed["initialState"] ?? [] { _ = try stateValue("initialState", value) }
        }

        var intents: [String: GenUiIntent] = [:]
        if let rawIntents = present(object["intents"]) {
            guard let entries = rawIntents as? [String: Any] else { throw reject("invalid_intents", "intents must be an object") }
            if entries.count > maxIntents { throw reject("too_many_intents", "intents exceeds limit") }
            for (key, value) in entries {
                let safeID = try identifier("intent.id", key)
                intents[safeID] = try intent(value)
            }
            for value in shadowed["intents"] ?? [] { _ = try intent(value) }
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

    /// An integer literal (serde u8/u32): `1.0` and `1e0` are floats there, though RN's `Number.isInteger` takes them
    /// (parity pass 18 P18G-05). `GenUiJSON` keeps an integer literal as an integer NSNumber.
    static func integer(_ value: Any?) -> Int? {
        guard let number = value as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID(),
              !CFNumberIsFloatType(number as CFNumber) else { return nil }
        return number.intValue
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
        String(decoding: asciiLowercasedBytes(text), as: UTF8.self)
    }

    /// Every check on card text works on these UTF-8 bytes, as the contract does. Swift's String `contains`, `hasPrefix`,
    /// `split` and `==` compare whole graphemes, so a combining mark after `/`, `.` or a marker's last character would hide
    /// it from them while RN (UTF-16 units) and the contract (bytes) still see it.
    static func asciiLowercasedBytes(_ text: String) -> [UInt8] {
        text.utf8.map { (65...90).contains($0) ? $0 + 32 : $0 }
    }

    static func bytes(_ haystack: [UInt8], contain needle: String) -> Bool {
        let needle = Array(needle.utf8)
        guard let first = needle.first, haystack.count >= needle.count else { return needle.isEmpty }
        for start in 0...(haystack.count - needle.count) where haystack[start] == first
        && haystack[start..<(start + needle.count)].elementsEqual(needle) {
            return true
        }
        return false
    }

    static func identifier(_ field: String, _ value: Any?) throws -> String {
        guard let string = value as? String, !string.isEmpty, string.utf16.count <= 64 else {
            throw reject("invalid_identifier", "\(field) must be 1..=64 ASCII characters")
        }
        if forbiddenKeys.contains(asciiLowercased(string)) { throw reject("forbidden_key", "\(field) uses a forbidden key") }
        if !isValidIdentifier(string) { throw reject("invalid_identifier", "\(field) contains disallowed characters") }
        return string
    }

    /// JavaScript's `\s` and `trim` set (ECMAScript WhiteSpace and LineTerminator). It differs from Foundation's
    /// `whitespacesAndNewlines` and `Character.isWhitespace`, which include U+0085 and leave out U+FEFF.
    static func isJavaScriptWhitespace(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.value {
        case 0x09...0x0D, 0x20, 0xA0, 0x1680, 0x2000...0x200A, 0x2028, 0x2029, 0x202F, 0x205F, 0x3000, 0xFEFF: return true
        default: return false
        }
    }

    /// JavaScript `String.prototype.trim`.
    static func jsTrimmed(_ text: String) -> String {
        let scalars = text.unicodeScalars
        guard let start = scalars.firstIndex(where: { !isJavaScriptWhitespace($0) }),
              let end = scalars.lastIndex(where: { !isJavaScriptWhitespace($0) }) else { return "" }
        return String(scalars[start...end])
    }

    /// The contract's boundary before `//` (validate.rs, goat2 6c9e189b4f): Unicode White_Space (`char::is_whitespace`),
    /// U+FEFF and `( " ' =`.
    static func isProtocolRelativeBoundary(_ scalar: Unicode.Scalar) -> Bool {
        scalar.properties.isWhitespace || scalar == "\u{FEFF}" || "(\"'=".unicodeScalars.contains(scalar)
    }

    private static func isASCIIHostScalar(_ scalar: Unicode.Scalar) -> Bool {
        scalar.isASCII && (("a"..."z").contains(scalar) || ("A"..."Z").contains(scalar) || ("0"..."9").contains(scalar)
            || ".-[]:".unicodeScalars.contains(scalar))
    }

    /// A dot, or a full stop that hostnames treat as a dot (U+3002, U+FF0E, U+FF61).
    private static func isHostDot(_ scalar: Unicode.Scalar) -> Bool {
        scalar == "." || scalar == "\u{3002}" || scalar == "\u{FF0E}" || scalar == "\u{FF61}"
    }

    /// The contract's `has_protocol_relative_url` (validate.rs, goat2 6c9e189b4f; the same scan as RN validate.ts since #6768),
    /// over the scalars of ASCII-lowercased text. After a boundary `//`, the ASCII host token is refused when it has a dot or is
    /// `localhost`, starts with `localhost:` or `[::1]`; the wider token that also takes non-ASCII scalars (up to White_Space)
    /// is refused when it has a non-ASCII scalar and a dot. Each scalar is read a bounded number of times per `//`.
    static func hasProtocolRelativeURL(_ lower: String) -> Bool {
        let scalars = Array(lower.unicodeScalars)
        var index = 0
        while index + 1 < scalars.count {
            defer { index += 1 }
            guard scalars[index] == "/", scalars[index + 1] == "/" else { continue }
            if index > 0, !isProtocolRelativeBoundary(scalars[index - 1]) { continue }
            let rest = scalars[(index + 2)...]
            let host = Array(rest.prefix(while: isASCIIHostScalar).map { UInt8($0.value) })
            if !host.isEmpty, host.contains(UInt8(ascii: ".")) || host.elementsEqual("localhost".utf8)
                || host.starts(with: "localhost:".utf8) || host.starts(with: "[::1]".utf8) {
                return true
            }
            var nonASCII = false, dot = false
            for scalar in rest {
                guard isASCIIHostScalar(scalar) || (!scalar.isASCII && !scalar.properties.isWhitespace) else { break }
                if !scalar.isASCII { nonASCII = true }
                if isHostDot(scalar) { dot = true }
            }
            if nonASCII && dot { return true }
        }
        return false
    }

    static func safeText(_ field: String, _ value: Any?) throws -> String {
        guard let string = value as? String else { throw reject("invalid_string", "\(field) must be a string") }
        // The contract counts Unicode scalars (validate.rs:115); RN counts UTF-16 units (parity pass 18 P18G-08).
        if string.unicodeScalars.count > maxStringChars { throw reject("string_too_long", "\(field) exceeds \(maxStringChars) chars") }
        if string.utf8.contains(0) { throw reject("invalid_control_char", "\(field) contains NUL byte") }
        let lower = asciiLowercasedBytes(string)
        for marker in egressAndScriptMarkers where bytes(lower, contain: marker) {
            throw reject("egress_or_script_blocked", "\(field) contains disallowed token \(marker)")
        }
        if hasProtocolRelativeURL(String(decoding: lower, as: UTF8.self)) {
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
        let slash = UInt8(ascii: "/"), colon = UInt8(ascii: ":")
        let pathBytes = raw.utf8.map { $0 == UInt8(ascii: "\\") ? slash : $0 }
        let normalized = String(decoding: pathBytes, as: UTF8.self)
        let lower = pathBytes.map { (65...90).contains($0) ? $0 + 32 : $0 }
        // The contract's has_uri_scheme (goat2 6c9e189b4f): [a-z][a-z0-9+.-]*: on the ASCII-lowercased path, with U+212A
        // counted as k (Unicode lowercasing turned it into one in RN).
        let hasScheme: Bool = {
            var scalars = String(decoding: lower, as: UTF8.self).unicodeScalars.makeIterator()
            guard let first = scalars.next(), first == "\u{212A}" || ("a"..."z").contains(first) else { return false }
            while let scalar = scalars.next() {
                if scalar == ":" { return true }
                guard scalar == "\u{212A}" || ("a"..."z").contains(scalar) || ("0"..."9").contains(scalar)
                        || "+.-".unicodeScalars.contains(scalar) else { return false }
            }
            return false
        }()
        if pathBytes.first == slash || lower.starts(with: "file:".utf8) || hasScheme
            || bytes(lower, contain: "%2e") || bytes(lower, contain: "%2f") || bytes(lower, contain: "%5c") {
            throw reject("unsafe_path", "relativePath must be workspace-relative")
        }
        if pathBytes.first == UInt8(ascii: "~") { throw reject("unsafe_path", "relativePath cannot start with ~") }
        if pathBytes.count >= 2, (97...122).contains(lower[0]), pathBytes[1] == colon {
            throw reject("unsafe_path", "relativePath cannot specify a drive letter")
        }
        for segment in pathBytes.split(separator: slash, omittingEmptySubsequences: false)
        where segment.isEmpty || segment.elementsEqual(".".utf8) || segment.elementsEqual("..".utf8) {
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
