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
/// Routes live scrubbing through Rust `wire_redact_diagnostics_text` / `wire_redact_diagnostics_json`
/// (`crates/goat2-client-ffi/src/wire_rich_ffi.rs`), keeping a compact SwiftPM fallback when `GoatClientCore` is absent.
public enum DiagnosticsRedactor {
    public static let redactionMarker = "[REDACTED]"
    public static let privateKeyRedactionMarker = "[REDACTED_PRIVATE_KEY]"
    public static let failClosedRedactionMarker = "[REDACTED_REDACTION_ENGINE_FAILURE]"
    public static let defaultExportFilename = "goat2-diagnostics-redacted.txt"
    #if canImport(GoatClientCore)
    private static let maxDiagnosticsUTF8Bytes = 256 * 1024
    #endif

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

    private static let secretKeys =
        "access[_-]?token|refresh[_-]?token|auth[_-]?token|id[_-]?token|pairing[_-]?token|pairing[_-]?code|pair[_-]?code|client[_-]?secret|api[_-]?key|x-api-key|x-auth-token|private[_-]?key|signing[_-]?key|session[_-]?id|password|passwd|secret|token|set-cookie|cookie|session|sid|credential|dpop|jwt|authorization|proxy-authorization|auth|pen|signature|sig|(?<!status )(?<!http )(?<!exit )(?<!error )code|key"

    private static let sensitiveNormalizedKeys: Set<String> = [
        "accesstoken", "refreshtoken", "authtoken", "idtoken", "pairingtoken", "pairingcode", "paircode",
        "pairingurl", "clientsecret", "apikey", "xapikey", "xauthtoken", "privatekey", "signingkey",
        "sessionid", "password", "passwd", "secret", "token", "cookie", "setcookie", "session", "sid",
        "credential", "dpop", "jwt", "authorization", "proxyauthorization", "auth", "pen", "signature", "sig", "code", "key",
    ]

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

    /// Scrubs all sensitive values via Rust `wire_redact_diagnostics_json` / `wire_redact_diagnostics_text`
    /// when `GoatClientCore` is linked, layered with mobile-specific credential rules for defense-in-depth.
    public static func redact(_ rawText: String) -> String {
        #if canImport(GoatClientCore)
        let rustScrubbed = isLikelyJSONContainer(rawText)
            ? GoatClientCore.wireRedactDiagnosticsJson(jsonStr: rawText)
            : GoatClientCore.wireRedactDiagnosticsText(text: rawText)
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
        if isLikelyJSONContainer(text) {
            if let origObj = parseJSONContainer(text) as? NSObject {
                let scrubbed = GoatClientCore.wireRedactDiagnosticsJson(jsonStr: text)
                guard let nextObj = parseJSONContainer(scrubbed) as? NSObject,
                      origObj.isEqual(nextObj) else { return true }
            } else if GoatClientCore.wireRedactDiagnosticsText(text: text) != text {
                return true
            }
        } else if GoatClientCore.wireRedactDiagnosticsText(text: text) != text {
            return true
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
