import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Thrown when a redacted export cannot be proven clean (engine failure or residual credential).
public enum DiagnosticsRedactionError: Error, Sendable, Equatable, LocalizedError {
    case redactionFailed(reason: String)

    public var errorDescription: String? {
        switch self {
        case .redactionFailed(let reason): return reason
        }
    }
}

/// Fail-closed secret redactor for Diagnostics telemetry and exported support bundles.
/// Routes live scrubbing through ALREADY-EXPORTED Rust FFI:
/// - `GoatClientCore.redactDiagnosticText(rawText:)` (`crates/goat2-client-ffi/src/core_platform_ffi/handles.rs:39`)
/// - `GoatClientCore.wireRedactDiagnosticsJson(jsonStr:)` / `wireRedactDiagnosticsText(text:)` (`wire_rich_ffi.rs`)
/// layered with mobile-specific credential & residual rules for defense-in-depth (covering `tskey-*`,
/// `goat_*`, `pair_code`/`pairingUrl`, single-token URL userinfo in JSON, percent-encoded URLs, and
/// lowercase PEM keys not yet covered by both Rust engines).
public enum DiagnosticsRedactor {
    public static let redactionMarker = "[REDACTED]"
    public static let privateKeyRedactionMarker = "[REDACTED_PRIVATE_KEY]"
    public static let failClosedRedactionMarker = "[REDACTED_REDACTION_ENGINE_FAILURE]"
    public static let defaultExportFilename = "goat2-diagnostics-redacted.txt"
    internal static let maxDiagnosticsUTF8Bytes = 256 * 1024
    internal static let corePlatformChunkMaxUTF8Bytes = 60 * 1024
    internal static let wireTextChunkMaxUTF8Bytes = 240 * 1024

    public struct CompiledRedactionRule: @unchecked Sendable {
        public let pattern: String
        public let replacement: String
        public let options: NSRegularExpression.Options
        internal let regex: NSRegularExpression?

        public init(pattern: String, replacement: String, options: NSRegularExpression.Options = []) {
            self.pattern = pattern
            self.replacement = replacement
            self.options = options
            self.regex = try? NSRegularExpression(pattern: pattern, options: options)
        }

        public var isCompiled: Bool { regex != nil }
    }

    public struct CompiledResidualPattern: @unchecked Sendable {
        public let pattern: String
        public let options: NSRegularExpression.Options
        internal let regex: NSRegularExpression?

        public init(pattern: String, options: NSRegularExpression.Options = []) {
            self.pattern = pattern
            self.options = options
            self.regex = try? NSRegularExpression(pattern: pattern, options: options)
        }

        public var isCompiled: Bool { regex != nil }
    }

    private static let sensitiveNormalizedKeys: Set<String> = [
        "accesstoken", "refreshtoken", "authtoken", "idtoken", "pairingtoken", "pairingcode", "paircode",
        "pairingurl", "clientsecret", "apikey", "xapikey", "xauthtoken", "privatekey", "signingkey",
        "sessionid", "password", "passwd", "secret", "token", "cookie", "setcookie", "session", "sid",
        "credential", "dpop", "jwt", "authorization", "proxyauthorization", "auth", "pen", "signature", "sig", "code", "key",
    ]

    private static let benignNumericStatusCodeRegex = try? NSRegularExpression(
        pattern: #"(?i)\b(?:status|http|exit|error) code(?:\s*[:=]\s*)\d{1,5}\b"#
    )

    private static let secretKeys =
        "access[_-]?token|refresh[_-]?token|auth[_-]?token|id[_-]?token|pairing[_-]?token|pairing[_-]?code|pair[_-]?code|client[_-]?secret|api[_-]?key|x-api-key|x-auth-token|private[_-]?key|signing[_-]?key|session[_-]?id|password|passwd|secret|token|set-cookie|cookie|session|sid|credential|dpop|jwt|authorization|proxy-authorization|auth|pen|signature|sig|(?<!status )(?<!http )(?<!exit )(?<!error )code|key"

    private static let vendorTokens =
        #"(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{10,}|github_pat_[A-Za-z0-9_]{12,}|sk-[A-Za-z0-9_-]{12,}|AIza[0-9A-Za-z_-]{20,}|tskey-[A-Za-z0-9_-]{8,}|goat_(?:live|test|tok|pat|key|sec|auth|sess|pair)[A-Za-z0-9_-]{4,}|goat_[A-Za-z0-9_-]{12,}|xox[bpa]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16}"#

    private static let compiledRules: [CompiledRedactionRule] = [
        .init(pattern: #"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----"#, replacement: "[REDACTED_PRIVATE_KEY]", options: [.caseInsensitive]),
        .init(pattern: #"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*$"#, replacement: "[REDACTED_PRIVATE_KEY]", options: [.caseInsensitive]),
        .init(pattern: #"([a-zA-Z][a-zA-Z0-9+.-]*://)(?!\[REDACTED\]:\[REDACTED\]@)([^/\s:@]+):([^/\s@]+)@"#, replacement: "$1[REDACTED]:[REDACTED]@"),
        .init(pattern: #"([a-zA-Z][a-zA-Z0-9+.-]*://)(?!\[REDACTED\](?::\[REDACTED\])?@)([^/\s:@]+)@"#, replacement: "$1[REDACTED]@"),
        .init(pattern: #"((?:\b|%(?:25)*(?:3F|26|23|3B|20))pairing[_-]?url(?:=|%(?:25)*3D))(?!\[REDACTED\])[^\s&"'`]+"#, replacement: "$1[REDACTED]", options: [.caseInsensitive]),
        .init(pattern: #"(["']?(?:proxy-)?authorization["']?\s*[:=]\s*")(?!\[REDACTED\]")(?:\\.|[^"\\\r\n])*""#, replacement: #"$1[REDACTED]""#, options: [.caseInsensitive]),
        .init(pattern: #"(["']?(?:proxy-)?authorization["']?\s*[:=]\s*')(?!\[REDACTED\]')(?:\\.|[^'\\\r\n])*'"#, replacement: "$1[REDACTED]'", options: [.caseInsensitive]),
        .init(pattern: #"(\b(?:proxy-)?authorization[\t ]*+[:=][\t ]*+)(?!\[REDACTED\](?:[\t ]*$|[\r\n"',;}]))[^\r\n]+"#, replacement: "$1[REDACTED]", options: [.caseInsensitive]),
        .init(pattern: #"\b(bearer|basic|dpop|apikey)(?:\s+|%(?:25)*20)(?!\[REDACTED\])[A-Za-z0-9._~+/=-]{4,}"#, replacement: "$1 [REDACTED]", options: [.caseInsensitive]),
        .init(pattern: #"(["']?(?:set-)?cookie["']?\s*[:=]\s*")(?!\[REDACTED\]")(?:\\.|[^"\\\r\n])*""#, replacement: #"$1[REDACTED]""#, options: [.caseInsensitive]),
        .init(pattern: #"(["']?(?:set-)?cookie["']?\s*[:=]\s*')(?!\[REDACTED\]')(?:\\.|[^'\\\r\n])*'"#, replacement: "$1[REDACTED]'", options: [.caseInsensitive]),
        .init(pattern: #"\b((?:set-)?cookie[\t ]*+[:=][\t ]*+)(?!\[REDACTED\](?:[\t ]*$|[\r\n"',;}]))[^\r\n]+"#, replacement: "$1[REDACTED]", options: [.caseInsensitive]),
        .init(pattern: #"(["']?\b(?:\#(secretKeys))\b["']?\s*[:=]\s*")(?!\[REDACTED(?:_PRIVATE_KEY)?\]")(?:\\.|[^"\\\r\n])*""#, replacement: #"$1[REDACTED]""#, options: [.caseInsensitive]),
        .init(pattern: #"(["']?\b(?:\#(secretKeys))\b["']?\s*[:=]\s*')(?!\[REDACTED(?:_PRIVATE_KEY)?\]')(?:\\.|[^'\\\r\n])*'"#, replacement: "$1[REDACTED]'", options: [.caseInsensitive]),
        .init(pattern: #"((?:\b|["']|%(?:25)*(?:3F|26|23|3B|20))(?:\#(secretKeys))\b["']?(?:[\t ]*+[:=][\t ]*+|%(?:25)*3D))(?!\[REDACTED(?:_PRIVATE_KEY)?\])(?:(?!%(?:25)*(?:26|23))[^\s&;,#"'\r\n\}\]])+"#, replacement: "$1[REDACTED]", options: [.caseInsensitive]),
        .init(pattern: vendorTokens, replacement: "[REDACTED]"),
        .init(pattern: #"eyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}"#, replacement: "[REDACTED]"),
    ]

    private static let compiledResidualPatterns: [CompiledResidualPattern] = [
        .init(pattern: #"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----"#, options: [.caseInsensitive]),
        .init(pattern: #"eyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}"#),
        .init(pattern: #"\b(?:proxy-)?authorization["']?[\t ]*+[:=][\t ]*+["']?(?!\[REDACTED\])[^\s"'\r\n]+"#, options: [.caseInsensitive]),
        .init(pattern: #"\b(?:bearer|basic|dpop|apikey)(?:\s+|%(?:25)*20)(?!\[REDACTED\])[A-Za-z0-9._~+/=-]{4,}"#, options: [.caseInsensitive]),
        .init(pattern: vendorTokens),
        .init(pattern: #"[a-zA-Z][a-zA-Z0-9+.-]*://(?!\[REDACTED\](?::\[REDACTED\])?@)[^/\s@]+@"#),
        .init(pattern: #"["']?\b(?:\#(secretKeys))\b["']?\s*[:=]\s*"(?!\[REDACTED(?:_PRIVATE_KEY)?\]")(?!")(?:\\.|[^"\\\r\n])+""#, options: [.caseInsensitive]),
        .init(pattern: #"["']?\b(?:\#(secretKeys))\b["']?\s*[:=]\s*'(?!\[REDACTED(?:_PRIVATE_KEY)?\]')(?!')(?:\\.|[^'\\\r\n])+'"#, options: [.caseInsensitive]),
        .init(pattern: #"(?:\b|["']|%(?:25)*(?:3F|26|23|3B|20))(?:\#(secretKeys))\b["']?(?:[\t ]*+[:=][\t ]*+|%(?:25)*3D)(?!\[REDACTED(?:_PRIVATE_KEY)?\])(?!(?:null|true|false)(?:\b|[,}\]\s]))[^\s&;,#"'\r\n\}\]]+"#, options: [.caseInsensitive]),
    ]

    public static let hasCompilationFailure: Bool =
        compiledRules.contains(where: { !$0.isCompiled }) || compiledResidualPatterns.contains(where: { !$0.isCompiled })
    public static var compiledRuleCount: Int { compiledRules.count }
    public static var compiledResidualPatternCount: Int { compiledResidualPatterns.count }

    /// Splits large diagnostic text safely on UTF-8 `0x0A` (handling both `\r\n` and `\n` cleanly)
    /// and scalar boundaries so Rust `core_platform_ffi::redact_diagnostic_text` (64 KiB cap) and
    /// `wire_redact_diagnostics_text` (256 KiB cap) never truncate valid bundles.
    internal static func chunkForCorePlatformRedactor(_ text: String, maxBytes: Int = corePlatformChunkMaxUTF8Bytes) -> [String] {
        guard text.utf8.count > maxBytes, maxBytes > 0 else { return [text] }
        var chunks: [String] = []
        let utf8 = text.utf8
        var start = utf8.startIndex
        while start < utf8.endIndex {
            let remaining = utf8.distance(from: start, to: utf8.endIndex)
            if remaining <= maxBytes {
                chunks.append(String(text[start...]))
                break
            }
            var end = utf8.index(start, offsetBy: maxBytes)
            while end > start && end.samePosition(in: text) == nil {
                end = utf8.index(before: end)
            }
            if end == start { end = text.index(after: start) }
            // Scan raw UTF-8 bytes backwards for LF (`0x0A`), which cleanly terminates both `\n` and `\r\n`.
            var cursor = end
            while cursor > start {
                let prev = utf8.index(before: cursor)
                if utf8[prev] == 0x0A {
                    end = cursor
                    break
                }
                cursor = prev
            }
            chunks.append(String(text[start..<end]))
            start = end
        }
        return chunks
    }

    /// Preserves strictly numeric benign status/http/exit/error codes (e.g. `HTTP status code: 404`)
    /// across `core_platform_ffi::redact_diagnostic_text` (which treats bare `code` unconditionally as sensitive).
    internal static func preservingBenignStatusCodes(_ text: String, transform: (String) -> String) -> String {
        guard let regex = benignNumericStatusCodeRegex else { return transform(text) }
        let matches = regex.matches(in: text, range: NSRange(text.startIndex..<text.endIndex, in: text))
        guard !matches.isEmpty else { return transform(text) }
        let nonce = UUID().uuidString.replacingOccurrences(of: "-", with: "")
        var masked = text
        var tokens: [(placeholder: String, original: String)] = []
        for (idx, match) in matches.enumerated().reversed() {
            guard let range = Range(match.range, in: masked) else { continue }
            let placeholder = "GOATBENIGNSTATUS\(nonce)X\(idx)Z"
            tokens.append((placeholder, String(masked[range])))
            masked.replaceSubrange(range, with: placeholder)
        }
        var transformed = transform(masked)
        for entry in tokens {
            transformed = transformed.replacingOccurrences(of: entry.placeholder, with: entry.original)
        }
        return transformed
    }

    #if canImport(GoatClientCore)
    private static func redactViaCorePlatformFFI(_ text: String) -> String {
        guard !text.isEmpty else { return text }
        return preservingBenignStatusCodes(text) { safeInput in
            if safeInput.utf8.count <= corePlatformChunkMaxUTF8Bytes {
                return GoatClientCore.redactDiagnosticText(rawText: safeInput)
            }
            return chunkForCorePlatformRedactor(safeInput)
                .map { GoatClientCore.redactDiagnosticText(rawText: $0) }
                .joined()
        }
    }

    private static func redactViaWireTextFFI(_ text: String) -> String {
        guard !text.isEmpty else { return text }
        if text.utf8.count <= wireTextChunkMaxUTF8Bytes {
            return GoatClientCore.wireRedactDiagnosticsText(text: text)
        }
        return chunkForCorePlatformRedactor(text, maxBytes: wireTextChunkMaxUTF8Bytes)
            .map { GoatClientCore.wireRedactDiagnosticsText(text: $0) }
            .joined()
    }
    #endif

    /// Scrubs all sensitive values via Rust `wire_redact_diagnostics_json` / `wire_redact_diagnostics_text`
    /// + `redact_diagnostic_text` (`core_platform_ffi/handles.rs:39`) on iOS, layered with mobile credential
    /// rules for defense-in-depth across standalone JSON, percent-encoded URLs, and vendor tokens.
    public static func redact(_ rawText: String) -> String {
        #if canImport(GoatClientCore)
        let rustScrubbed: String
        if parseJSONContainer(rawText) != nil {
            rustScrubbed = rawText.utf8.count <= maxDiagnosticsUTF8Bytes
                ? GoatClientCore.wireRedactDiagnosticsJson(jsonStr: rawText)
                : rawText
        } else {
            rustScrubbed = redactViaCorePlatformFFI(redactViaWireTextFFI(rawText))
        }
        return redact(rustScrubbed, using: compiledRules)
        #else
        return redact(rawText, using: compiledRules)
        #endif
    }

    public static func redact(_ rawText: String, using rules: [CompiledRedactionRule]) -> String {
        guard !rules.contains(where: { !$0.isCompiled }) else { return failClosedRedactionMarker }
        if let jsonScrubbed = redactStructuredJSON(rawText, using: rules) { return jsonScrubbed }
        return applyRegexRules(rawText, using: rules)
    }

    public static func containsResidualSecret(_ text: String) -> Bool {
        #if canImport(GoatClientCore)
        if text.utf8.count > maxDiagnosticsUTF8Bytes { return true }
        if let origObj = parseJSONContainer(text) as? NSObject {
            let scrubbed = GoatClientCore.wireRedactDiagnosticsJson(jsonStr: text)
            guard let nextObj = parseJSONContainer(scrubbed) as? NSObject, origObj.isEqual(nextObj) else { return true }
        } else {
            if GoatClientCore.wireRedactDiagnosticsText(text: text) != text { return true }
            if redactViaCorePlatformFFI(text) != text { return true }
        }
        return containsResidualSecret(text, using: compiledResidualPatterns)
        #else
        return containsResidualSecret(text, using: compiledResidualPatterns)
        #endif
    }

    public static func containsResidualSecret(_ text: String, using patterns: [CompiledResidualPattern]) -> Bool {
        guard !patterns.contains(where: { !$0.isCompiled }) else { return true }
        if let parsed = parseJSONContainer(text), jsonHasUnredactedSecret(parsed, using: patterns) { return true }
        return matchesAnyResidual(text, using: patterns)
    }

    public static func safeRedactedExport(_ rawText: String) throws -> String {
        guard !hasCompilationFailure else {
            throw DiagnosticsRedactionError.redactionFailed(
                reason: "Diagnostics export blocked: redaction engine regex compilation failed (fail-closed)."
            )
        }
        guard rawText.utf8.count <= maxDiagnosticsUTF8Bytes else {
            throw DiagnosticsRedactionError.redactionFailed(
                reason: "Diagnostics export blocked: payload exceeds \(maxDiagnosticsUTF8Bytes)-byte fail-closed inspection budget."
            )
        }
        let scrubbed = redact(rawText)
        if scrubbed == failClosedRedactionMarker || containsResidualSecret(scrubbed) {
            throw DiagnosticsRedactionError.redactionFailed(
                reason: "Diagnostics export blocked: residual credential pattern detected after redaction."
            )
        }
        return scrubbed
    }

    public static func safeRedactedExport(
        _ rawText: String,
        usingRules rules: [CompiledRedactionRule],
        residualPatterns: [CompiledResidualPattern]
    ) throws -> String {
        guard !rules.contains(where: { !$0.isCompiled }),
              !residualPatterns.contains(where: { !$0.isCompiled }) else {
            throw DiagnosticsRedactionError.redactionFailed(
                reason: "Diagnostics export blocked: redaction engine regex compilation failed (fail-closed)."
            )
        }
        let scrubbed = redact(rawText, using: rules)
        if scrubbed == failClosedRedactionMarker || containsResidualSecret(scrubbed, using: residualPatterns) {
            throw DiagnosticsRedactionError.redactionFailed(
                reason: "Diagnostics export blocked: residual credential pattern detected after redaction."
            )
        }
        return scrubbed
    }

    public static func sanitizeFilename(_ rawFilename: String) -> String {
        guard !hasCompilationFailure else { return defaultExportFilename }
        let lowered = rawFilename.lowercased()
        if lowered.contains("%2e") || lowered.contains("%2f") || lowered.contains("%5c") { return defaultExportFilename }
        let base = (rawFilename.split(whereSeparator: { $0 == "?" || $0 == "#" }).first.map(String.init) ?? "")
            .replacingOccurrences(of: "\\", with: "/").split(separator: "/").last.map(String.init) ?? ""
        let scrubbed = redact(base)
        if scrubbed == failClosedRedactionMarker || containsResidualSecret(scrubbed) { return defaultExportFilename }
        let allowed = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._-")
        let filtered = String(scrubbed.unicodeScalars.filter { allowed.contains($0) })
        let trimmed = filtered.trimmingCharacters(in: CharacterSet(charactersIn: ".-"))
        if trimmed.isEmpty || filtered.hasPrefix(".") || filtered.contains("..") || filtered.hasSuffix(".") {
            return defaultExportFilename
        }
        return String(filtered.prefix(96))
    }

    private static func isLikelyJSONContainer(_ raw: String) -> Bool {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return (trimmed.hasPrefix("{") && trimmed.hasSuffix("}")) || (trimmed.hasPrefix("[") && trimmed.hasSuffix("]"))
    }

    private static func parseJSONContainer(_ raw: String) -> Any? {
        guard isLikelyJSONContainer(raw), let data = raw.trimmingCharacters(in: .whitespacesAndNewlines).data(using: .utf8) else { return nil }
        return try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])
    }

    private static func applyRegexRules(_ input: String, using rules: [CompiledRedactionRule]) -> String {
        var current = input
        for rule in rules {
            guard let regex = rule.regex else { return failClosedRedactionMarker }
            current = regex.stringByReplacingMatches(in: current, options: [], range: NSRange(current.startIndex..<current.endIndex, in: current), withTemplate: rule.replacement)
        }
        return current
    }

    private static func matchesAnyResidual(_ text: String, using patterns: [CompiledResidualPattern]) -> Bool {
        let range = NSRange(text.startIndex..<text.endIndex, in: text)
        return patterns.contains { entry in
            guard let regex = entry.regex else { return true }
            return regex.firstMatch(in: text, options: [], range: range) != nil
        }
    }

    private static func isSensitiveKey(_ key: String) -> Bool {
        sensitiveNormalizedKeys.contains(key.lowercased().filter { $0.isLetter || $0.isNumber })
    }

    private static func redactStructuredJSON(_ rawText: String, using rules: [CompiledRedactionRule]) -> String? {
        guard let parsed = parseJSONContainer(rawText) else { return nil }
        let sanitized = scrubJSONObject(parsed, using: rules)
        guard JSONSerialization.isValidJSONObject(sanitized),
              let data = try? JSONSerialization.data(withJSONObject: sanitized, options: [.sortedKeys, .withoutEscapingSlashes]) else { return nil }
        return String(data: data, encoding: .utf8)
    }

    private static func scrubJSONObject(_ value: Any, using rules: [CompiledRedactionRule]) -> Any {
        if let dict = value as? [String: Any] {
            return dict.reduce(into: [String: Any](minimumCapacity: dict.count)) { acc, pair in
                acc[pair.key] = isSensitiveKey(pair.key) ? (pair.value is NSNull ? pair.value : redactionMarker) : scrubJSONObject(pair.value, using: rules)
            }
        }
        if let array = value as? [Any] { return array.map { scrubJSONObject($0, using: rules) } }
        if let leaf = value as? String { return applyRegexRules(leaf, using: rules) }
        return value
    }

    private static func jsonHasUnredactedSecret(_ value: Any, using patterns: [CompiledResidualPattern]) -> Bool {
        if let dict = value as? [String: Any] {
            return dict.contains { key, val in
                if isSensitiveKey(key) {
                    if val is NSNull { return false }
                    if let s = val as? String, s.isEmpty || s == redactionMarker || s == privateKeyRedactionMarker { return false }
                    return true
                }
                return jsonHasUnredactedSecret(val, using: patterns)
            }
        }
        if let array = value as? [Any] { return array.contains { jsonHasUnredactedSecret($0, using: patterns) } }
        if let leaf = value as? String { return matchesAnyResidual(leaf, using: patterns) }
        return false
    }
}
