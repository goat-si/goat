import Foundation

/// A card the validator refused. `incomplete` marks a streaming card whose JSON is not finished yet.
struct GenUiParseFailure: Error, Equatable {
    let code: String
    let message: String
    var incomplete: Bool = false
}

/// Zone-A validator for GenUI v1 cards.
/// Routes live validation to Rust `wire_rich_ffi.rs::rich_validate_genui_card_json` (`canImport(GoatClientCore)`),
/// keeping a minimal pure-Swift fallback for SwiftPM tests when `GoatClientCore` is absent.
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
        #if canImport(GoatClientCore)
        return RustRichContentBridge.validateGenUiCard(raw, streaming: streaming)
        #else
        if raw.utf8.count > maxCardBytes {
            return .failure(GenUiParseFailure(code: "payload_too_large", message: "card exceeds \(maxCardBytes) UTF-8 bytes"))
        }
        let trimmed = jsTrimmed(raw)
        if trimmed.isEmpty { return .failure(GenUiParseFailure(code: "empty", message: "empty card payload", incomplete: streaming)) }
        let parsed: GenUiJSON.CardDocument
        do { parsed = try GenUiJSON.parseCard(trimmed) }
        catch { return .failure(GenUiParseFailure(code: "invalid_json", message: "invalid JSON", incomplete: streaming)) }
        do { return .success(try card(parsed.root, shadowed: parsed.shadowed)) }
        catch let failure as GenUiParseFailure { return .failure(failure) }
        catch { return .failure(GenUiParseFailure(code: "validation_error", message: String(describing: error))) }
        #endif
    }

    // MARK: Shared Unicode / Byte Primitives

    static func asciiLowercased(_ text: String) -> String { String(decoding: asciiLowercasedBytes(text), as: UTF8.self) }
    static func asciiLowercasedBytes(_ text: String) -> [UInt8] { text.utf8.map { (65...90).contains($0) ? $0 + 32 : $0 } }

    static func bytes(_ haystack: [UInt8], contain needle: String) -> Bool {
        let needle = Array(needle.utf8)
        guard let first = needle.first, haystack.count >= needle.count else { return needle.isEmpty }
        for start in 0...(haystack.count - needle.count) where haystack[start] == first
        && haystack[start..<(start + needle.count)].elementsEqual(needle) { return true }
        return false
    }

    static func isJavaScriptWhitespace(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.value {
        case 0x09...0x0D, 0x20, 0xA0, 0x1680, 0x2000...0x200A, 0x2028, 0x2029, 0x202F, 0x205F, 0x3000, 0xFEFF: return true
        default: return false
        }
    }

    static func jsTrimmed(_ text: String) -> String {
        let scalars = text.unicodeScalars
        guard let start = scalars.firstIndex(where: { !isJavaScriptWhitespace($0) }),
              let end = scalars.lastIndex(where: { !isJavaScriptWhitespace($0) }) else { return "" }
        return String(scalars[start...end])
    }

    #if !canImport(GoatClientCore)
    private static func card(_ parsed: Any, shadowed: [String: [Any]]) throws -> GenUiCardSpec {
        guard let object = parsed as? [String: Any] else { throw reject("invalid_root", "card must be a JSON object") }
        guard let version = integer(object["version"]), version == protocolVersion else {
            throw reject("unsupported_version", "expected version \(protocolVersion)")
        }
        let cardId = try identifier("cardId", object["cardId"])
        let title = try optionalSafeText("title", object["title"])
        let subtitle = try optionalSafeText("subtitle", object["subtitle"])
        let dismissible = try optionalBool("dismissible", object["dismissible"])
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
            for value in shadowed["initialState"] ?? [] { _ = try stateValue("initialState", value) }
        }

        var intents: [String: GenUiIntent] = [:]
        if let rawIntents = present(object["intents"]) {
            guard let entries = rawIntents as? [String: Any] else { throw reject("invalid_intents", "intents must be an object") }
            if entries.count > maxIntents { throw reject("too_many_intents", "intents exceeds limit") }
            for (key, value) in entries { intents[try identifier("intent.id", key)] = try intent(value) }
            for value in shadowed["intents"] ?? [] { _ = try intent(value) }
        }

        var bindings: [GenUiStateBinding] = []
        if let rawBindings = present(object["bindings"]) {
            guard let list = rawBindings as? [Any], list.count <= maxBindings else { throw reject("too_many_bindings", "bindings must be an array within bounds") }
            bindings = try list.map(binding)
        }

        var counter = 0
        let root = try node(object["root"], depth: 1, counter: &counter, intents: intents)
        return GenUiCardSpec(version: version, cardId: cardId, title: title, subtitle: subtitle, root: root,
                             initialState: initialState, bindings: bindings, intents: intents, dismissible: dismissible)
    }
    #endif

    static func reject(_ code: String, _ message: String) -> GenUiParseFailure { GenUiParseFailure(code: code, message: message) }
    static func present(_ value: Any?) -> Any? { guard let value, !(value is NSNull) else { return nil }; return value }
    static func isBool(_ value: Any?) -> Bool { (value as? NSNumber).map { CFGetTypeID($0) == CFBooleanGetTypeID() } ?? false }
    static func number(_ value: Any?) -> Double? { guard let n = value as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID() else { return nil }; return n.doubleValue }
    static func integer(_ value: Any?) -> Int? { guard let n = value as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID(), !CFNumberIsFloatType(n as CFNumber) else { return nil }; return n.intValue }

    static func isValidIdentifier(_ value: Any?) -> Bool {
        guard let s = value as? String, !s.utf16.isEmpty, s.utf16.count <= 64 else { return false }
        for u in s.utf16 where !((48...57).contains(u) || (65...90).contains(u) || (97...122).contains(u) || u == 95 || u == 45 || u == 46) { return false }
        return !forbiddenKeys.contains(asciiLowercased(s))
    }

    static func identifier(_ field: String, _ value: Any?) throws -> String {
        guard let s = value as? String, !s.isEmpty, s.utf16.count <= 64 else { throw reject("invalid_identifier", "\(field) must be 1..=64 ASCII characters") }
        if forbiddenKeys.contains(asciiLowercased(s)) { throw reject("forbidden_key", "\(field) uses a forbidden key") }
        if !isValidIdentifier(s) { throw reject("invalid_identifier", "\(field) contains disallowed characters") }
        return s
    }

    static func isProtocolRelativeBoundary(_ scalar: Unicode.Scalar) -> Bool {
        scalar.properties.isWhitespace || scalar == "\u{FEFF}" || "(\"'=".unicodeScalars.contains(scalar)
    }

    private static func isASCIIHostScalar(_ s: Unicode.Scalar) -> Bool {
        s.isASCII && (("a"..."z").contains(s) || ("A"..."Z").contains(s) || ("0"..."9").contains(s) || ".-[]:".unicodeScalars.contains(s))
    }
    private static func isHostDot(_ s: Unicode.Scalar) -> Bool { s == "." || s == "\u{3002}" || s == "\u{FF0E}" || s == "\u{FF61}" }

    static func hasProtocolRelativeURL(_ lower: String) -> Bool {
        let scalars = Array(lower.unicodeScalars)
        for index in 0..<max(0, scalars.count - 1) where scalars[index] == "/" && scalars[index + 1] == "/" {
            if index > 0, !isProtocolRelativeBoundary(scalars[index - 1]) { continue }
            let rest = scalars[(index + 2)...]
            let host = Array(rest.prefix(while: isASCIIHostScalar).map { UInt8($0.value) })
            if !host.isEmpty, host.contains(UInt8(ascii: ".")) || host.elementsEqual("localhost".utf8)
                || host.starts(with: "localhost:".utf8) || host.starts(with: "[::1]".utf8) { return true }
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
        guard let s = value as? String else { throw reject("invalid_string", "\(field) must be a string") }
        if s.unicodeScalars.count > maxStringChars { throw reject("string_too_long", "\(field) exceeds \(maxStringChars) chars") }
        if s.utf8.contains(0) { throw reject("invalid_control_char", "\(field) contains NUL byte") }
        let lower = asciiLowercasedBytes(s)
        for marker in egressAndScriptMarkers where bytes(lower, contain: marker) {
            throw reject("egress_or_script_blocked", "\(field) contains disallowed token \(marker)")
        }
        if hasProtocolRelativeURL(String(decoding: lower, as: UTF8.self)) {
            throw reject("egress_or_script_blocked", "\(field) contains protocol-relative URL marker")
        }
        return s
    }

    static func optionalSafeText(_ field: String, _ value: Any?) throws -> String? { try present(value).map { try safeText(field, $0) } }
    static func optionalBool(_ field: String, _ value: Any?) throws -> Bool? {
        guard let v = present(value) else { return nil }
        guard isBool(v), let n = v as? NSNumber else { throw reject("invalid_boolean", "\(field) must be boolean") }
        return n.boolValue
    }
    static func optionalEnum<T: RawRepresentable>(_ field: String, _ value: Any?, _ type: T.Type) throws -> T? where T.RawValue == String {
        guard let v = present(value) else { return nil }
        guard let s = v as? String, let parsed = T(rawValue: s) else { throw reject("invalid_enum", "\(field) has invalid value") }
        return parsed
    }

    static func relativePath(_ value: Any?) throws -> String {
        guard let raw = value as? String, !raw.isEmpty, raw.utf16.count <= 512, raw.utf8.count <= 512 else {
            throw reject("invalid_path", "relativePath must be 1..=512 bytes")
        }
        if raw.utf16.contains(where: { $0 < 0x20 || $0 == 0x7f }) { throw reject("invalid_path", "relativePath contains control characters") }
        let slash = UInt8(ascii: "/"), colon = UInt8(ascii: ":")
        let pathBytes = raw.utf8.map { $0 == UInt8(ascii: "\\") ? slash : $0 }
        let lower = pathBytes.map { (65...90).contains($0) ? $0 + 32 : $0 }
        let hasScheme: Bool = {
            var it = String(decoding: lower, as: UTF8.self).unicodeScalars.makeIterator()
            guard let first = it.next(), first == "\u{212A}" || ("a"..."z").contains(first) else { return false }
            while let sc = it.next() {
                if sc == ":" { return true }
                guard sc == "\u{212A}" || ("a"..."z").contains(sc) || ("0"..."9").contains(sc) || "+.-".unicodeScalars.contains(sc) else { return false }
            }
            return false
        }()
        if pathBytes.first == slash || lower.starts(with: "file:".utf8) || hasScheme
            || bytes(lower, contain: "%2e") || bytes(lower, contain: "%2f") || bytes(lower, contain: "%5c") {
            throw reject("unsafe_path", "relativePath must be workspace-relative")
        }
        if pathBytes.first == UInt8(ascii: "~") { throw reject("unsafe_path", "relativePath cannot start with ~") }
        if pathBytes.count >= 2, (97...122).contains(lower[0]), pathBytes[1] == colon { throw reject("unsafe_path", "relativePath cannot specify a drive letter") }
        for seg in pathBytes.split(separator: slash, omittingEmptySubsequences: false)
        where seg.isEmpty || seg.elementsEqual(".".utf8) || seg.elementsEqual("..".utf8) {
            throw reject("unsafe_path", "relativePath cannot contain empty, `.`, or `..` segments")
        }
        return String(decoding: pathBytes, as: UTF8.self)
    }

    static func stateValue(_ field: String, _ value: Any?) throws -> GenUiStateValue {
        guard let value else { throw reject("invalid_state_value", "\(field) must be null, boolean, number, string, or string[]") }
        if value is NSNull { return .null }
        if isBool(value), let n = value as? NSNumber { return .bool(n.boolValue) }
        if let d = number(value) { guard d.isFinite else { throw reject("invalid_number", "\(field) must be finite") }; return .number(d) }
        if value is String { return .string(try safeText(field, value)) }
        if let list = value as? [Any] {
            if list.count > maxCollectionItems { throw reject("collection_too_large", "\(field) exceeds limit") }
            return .stringList(try list.enumerated().map { try safeText("\(field)[\($0.offset)]", $0.element) })
        }
        throw reject("invalid_state_value", "\(field) must be null, boolean, number, string, or string[]")
    }
}
