import Foundation

/// A card the validator refused. `incomplete` marks a streaming card whose JSON is not finished yet.
struct GenUiParseFailure: Error, Equatable {
    let code: String
    let message: String
    var incomplete: Bool = false
}

/// The Rust core validates cards (`rich_validate_genui_card_json`). Here are only the call and the text helpers of the card runtime.
enum GenUiValidator {
    private static let forbiddenKeys: Set<String> = ["__proto__", "constructor", "prototype", "tostring", "valueof", "hasownproperty"]

    /// In a build without the core every card is refused, so it shows its source.
    static func parse(_ raw: String, streaming: Bool = false) -> Result<GenUiCardSpec, GenUiParseFailure> {
        #if canImport(GoatClientCore)
        return RustRichContentBridge.validateGenUiCard(raw, streaming: streaming)
        #else
        return .failure(GenUiParseFailure(code: "core_unavailable", message: "GenUI cards need the Rust core", incomplete: streaming))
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

    static func isValidIdentifier(_ value: Any?) -> Bool {
        guard let s = value as? String, !s.utf16.isEmpty, s.utf16.count <= 64 else { return false }
        for u in s.utf16 where !((48...57).contains(u) || (65...90).contains(u) || (97...122).contains(u) || u == 95 || u == 45 || u == 46) { return false }
        return !forbiddenKeys.contains(asciiLowercased(s))
    }

    private static func refused(_ code: String, _ message: String) -> GenUiParseFailure { GenUiParseFailure(code: code, message: message) }

    /// The path rules of the core. The core checks a card before its templates are filled in, so the app checks the final path again.
    static func relativePath(_ value: Any?) throws -> String {
        guard let raw = value as? String, !raw.isEmpty, raw.utf16.count <= 512, raw.utf8.count <= 512 else {
            throw refused("invalid_path", "relativePath must be 1..=512 bytes")
        }
        if raw.utf16.contains(where: { $0 < 0x20 || $0 == 0x7f }) { throw refused("invalid_path", "relativePath contains control characters") }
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
            throw refused("unsafe_path", "relativePath must be workspace-relative")
        }
        if pathBytes.first == UInt8(ascii: "~") { throw refused("unsafe_path", "relativePath cannot start with ~") }
        if pathBytes.count >= 2, (97...122).contains(lower[0]), pathBytes[1] == colon { throw refused("unsafe_path", "relativePath cannot specify a drive letter") }
        for seg in pathBytes.split(separator: slash, omittingEmptySubsequences: false)
        where seg.isEmpty || seg.elementsEqual(".".utf8) || seg.elementsEqual("..".utf8) {
            throw refused("unsafe_path", "relativePath cannot contain empty, `.`, or `..` segments")
        }
        return String(decoding: pathBytes, as: UTF8.self)
    }
}
