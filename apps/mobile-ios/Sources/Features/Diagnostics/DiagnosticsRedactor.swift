import Foundation

/// Thrown when a redacted export cannot be proven clean (regex compilation failed or a credential survived).
public enum DiagnosticsRedactionError: Error, Sendable, Equatable, LocalizedError {
    case redactionFailed(reason: String)

    public var errorDescription: String? {
        switch self {
        case .redactionFailed(let reason):
            return reason
        }
    }
}

/// Fail-closed secret redactor for Diagnostics telemetry and exported support bundles.
///
/// Guarantees that raw Authorization headers (Bearer, Basic, Token, Digest, ApiKey, DPoP, custom),
/// JWTs, cookies, API keys, pair codes, signatures, passwords, single-token and user:pass URL
/// userinfo, wrapped/percent-encoded pairing links, vendor/GOAT tokens (`tskey-`, `AIza`, `sk-`,
/// `ghp_`, `goat_`), escaped JSON string secrets, decoded JSON string leaves, and full or truncated
/// PEM private keys NEVER appear in displayed logs or copied/exported diagnostics bundles.
///
/// All regular expressions are pre-compiled once as static constants. If any pattern ever fails to
/// compile, the engine fails closed rather than leaking raw text.
public enum DiagnosticsRedactor {
    public static let redactionMarker = "[REDACTED]"
    public static let privateKeyRedactionMarker = "[REDACTED_PRIVATE_KEY]"
    public static let failClosedRedactionMarker = "[REDACTED_REDACTION_ENGINE_FAILURE]"
    public static let defaultExportFilename = "goat2-diagnostics-redacted.txt"

    /// Pre-compiled redaction rule that fails closed if `regex` is `nil`.
    public struct CompiledRedactionRule: @unchecked Sendable {
        public let pattern: String
        public let replacement: String
        public let options: NSRegularExpression.Options
        internal let regex: NSRegularExpression?

        public init(
            pattern: String,
            replacement: String,
            options: NSRegularExpression.Options = []
        ) {
            self.pattern = pattern
            self.replacement = replacement
            self.options = options
            self.regex = try? NSRegularExpression(pattern: pattern, options: options)
        }

        public var isCompiled: Bool { regex != nil }
    }

    /// Pre-compiled residual secret detector that fails closed if `regex` is `nil`.
    public struct CompiledResidualPattern: @unchecked Sendable {
        public let pattern: String
        public let options: NSRegularExpression.Options
        internal let regex: NSRegularExpression?

        public init(
            pattern: String,
            options: NSRegularExpression.Options = []
        ) {
            self.pattern = pattern
            self.options = options
            self.regex = try? NSRegularExpression(pattern: pattern, options: options)
        }

        public var isCompiled: Bool { regex != nil }
    }

    /// Sensitive key alternation; preserves benign diagnostic phrases like `HTTP status code: 404`,
    /// `status code: 200`, `exit code: 1`, and `error code: 500` via fixed-width negative lookbehinds.
    private static let secretKeyAlternation =
        "access[_-]?token|refresh[_-]?token|auth[_-]?token|id[_-]?token|pairing[_-]?token|pairing[_-]?code|pair[_-]?code|client[_-]?secret|api[_-]?key|x-api-key|x-auth-token|private[_-]?key|signing[_-]?key|session[_-]?id|password|passwd|secret|token|set-cookie|cookie|session|sid|credential|dpop|jwt|authorization|proxy-authorization|auth|pen|signature|sig|(?<!status )(?<!http )(?<!exit )(?<!error )code|key"

    private static let sensitiveNormalizedKeys: Set<String> = [
        "accesstoken", "refreshtoken", "authtoken", "idtoken", "pairingtoken",
        "pairingcode", "paircode", "pairingurl", "clientsecret", "apikey",
        "xapikey", "xauthtoken", "privatekey", "signingkey", "sessionid",
        "password", "passwd", "secret", "token", "cookie", "setcookie",
        "session", "sid", "credential", "dpop", "jwt", "authorization",
        "proxyauthorization", "auth", "pen", "signature", "sig", "code", "key",
    ]

    private static let vendorTokenAlternation =
        #"(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{10,}|github_pat_[A-Za-z0-9_]{12,}|sk-[A-Za-z0-9_-]{12,}|AIza[0-9A-Za-z_-]{20,}|tskey-[A-Za-z0-9_-]{8,}|goat_(?:live|test|tok|pat|key|sec|auth|sess|pair)[A-Za-z0-9_-]{4,}|goat_[A-Za-z0-9_-]{12,}|xox[bpa]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16}"#

    private static let compiledRules: [CompiledRedactionRule] = [
        // 1a. Complete PEM private key blocks (multiline, case-insensitive)
        CompiledRedactionRule(
            pattern: #"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----"#,
            replacement: "[REDACTED_PRIVATE_KEY]",
            options: [.caseInsensitive]
        ),
        // 1b. Truncated PEM private key blocks missing an END marker
        CompiledRedactionRule(
            pattern: #"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*$"#,
            replacement: "[REDACTED_PRIVATE_KEY]",
            options: [.caseInsensitive]
        ),
        // 2a. URL userinfo credentials with user:pass (scheme://user:pass@host)
        CompiledRedactionRule(
            pattern: #"([a-zA-Z][a-zA-Z0-9+.-]*://)(?!\[REDACTED\]:\[REDACTED\]@)([^/\s:@]+):([^/\s@]+)@"#,
            replacement: "$1[REDACTED]:[REDACTED]@",
            options: []
        ),
        // 2b. Single-token URL userinfo credentials (scheme://token@host)
        CompiledRedactionRule(
            pattern: #"([a-zA-Z][a-zA-Z0-9+.-]*://)(?!\[REDACTED\](?::\[REDACTED\])?@)([^/\s:@]+)@"#,
            replacement: "$1[REDACTED]@",
            options: []
        ),
        // 3. Wrapped pairingUrl at any percent-encoding depth (mirrors v1 fatal-error-log.ts)
        CompiledRedactionRule(
            pattern: #"((?:\b|%(?:25)*(?:3F|26|23|3B|20))pairing[_-]?url(?:=|%(?:25)*3D))(?!\[REDACTED\])[^\s&"'`]+"#,
            replacement: "$1[REDACTED]",
            options: [.caseInsensitive]
        ),
        // 4a. Double-quoted Authorization / Proxy-Authorization JSON or key-value fields (escaped-quote safe)
        CompiledRedactionRule(
            pattern: #"(["']?(?:proxy-)?authorization["']?\s*[:=]\s*")(?!\[REDACTED\]")(?:\\.|[^"\\\r\n])*""#,
            replacement: #"$1[REDACTED]""#,
            options: [.caseInsensitive]
        ),
        // 4b. Single-quoted Authorization / Proxy-Authorization fields (escaped-quote safe)
        CompiledRedactionRule(
            pattern: #"(["']?(?:proxy-)?authorization["']?\s*[:=]\s*')(?!\[REDACTED\]')(?:\\.|[^'\\\r\n])*'"#,
            replacement: "$1[REDACTED]'",
            options: [.caseInsensitive]
        ),
        // 4c. Unquoted Authorization / Proxy-Authorization headers (Bearer, Basic, Token, Digest, ApiKey, AWS4, custom)
        CompiledRedactionRule(
            pattern: #"(\b(?:proxy-)?authorization[\t ]*+[:=][\t ]*+)(?!\[REDACTED\](?:[\t ]*$|[\r\n"',;}]))[^\r\n]+"#,
            replacement: "$1[REDACTED]",
            options: [.caseInsensitive]
        ),
        // 5. Standalone Bearer / Basic / DPoP / ApiKey credentials (including %20-encoded space)
        CompiledRedactionRule(
            pattern: #"\b(bearer|basic|dpop|apikey)(?:\s+|%(?:25)*20)(?!\[REDACTED\])[A-Za-z0-9._~+/=-]{4,}"#,
            replacement: "$1 [REDACTED]",
            options: [.caseInsensitive]
        ),
        // 6a. Double-quoted Cookie / Set-Cookie fields (escaped-quote safe)
        CompiledRedactionRule(
            pattern: #"(["']?(?:set-)?cookie["']?\s*[:=]\s*")(?!\[REDACTED\]")(?:\\.|[^"\\\r\n])*""#,
            replacement: #"$1[REDACTED]""#,
            options: [.caseInsensitive]
        ),
        // 6b. Single-quoted Cookie / Set-Cookie fields (escaped-quote safe)
        CompiledRedactionRule(
            pattern: #"(["']?(?:set-)?cookie["']?\s*[:=]\s*')(?!\[REDACTED\]')(?:\\.|[^'\\\r\n])*'"#,
            replacement: "$1[REDACTED]'",
            options: [.caseInsensitive]
        ),
        // 6c. Unquoted Cookie / Set-Cookie headers
        CompiledRedactionRule(
            pattern: #"\b((?:set-)?cookie[\t ]*+[:=][\t ]*+)(?!\[REDACTED\](?:[\t ]*$|[\r\n"',;}]))[^\r\n]+"#,
            replacement: "$1[REDACTED]",
            options: [.caseInsensitive]
        ),
        // 7a. Double-quoted JSON / key-value secret fields (escaped-quote safe; includes code, pair_code, pairCode, sig, signature, key)
        CompiledRedactionRule(
            pattern: #"(["']?\b(?:\#(secretKeyAlternation))\b["']?\s*[:=]\s*")(?!\[REDACTED(?:_PRIVATE_KEY)?\]")(?:\\.|[^"\\\r\n])*""#,
            replacement: #"$1[REDACTED]""#,
            options: [.caseInsensitive]
        ),
        // 7b. Single-quoted key-value secret fields (escaped-quote safe)
        CompiledRedactionRule(
            pattern: #"(["']?\b(?:\#(secretKeyAlternation))\b["']?\s*[:=]\s*')(?!\[REDACTED(?:_PRIVATE_KEY)?\]')(?:\\.|[^'\\\r\n])*'"#,
            replacement: "$1[REDACTED]'",
            options: [.caseInsensitive]
        ),
        // 8. Unquoted key-value, JSON numbers, & URL query params including multi-depth %3F/%26/%23/%3B/%20 & %3D (idempotent)
        CompiledRedactionRule(
            pattern: #"((?:\b|["']|%(?:25)*(?:3F|26|23|3B|20))(?:\#(secretKeyAlternation))\b["']?(?:[\t ]*+[:=][\t ]*+|%(?:25)*3D))(?!\[REDACTED(?:_PRIVATE_KEY)?\])(?:(?!%(?:25)*(?:26|23))[^\s&;,#"'\r\n\}\]])+"#,
            replacement: "$1[REDACTED]",
            options: [.caseInsensitive]
        ),
        // 9. Vendor & platform token prefixes (matched without fragile leading \b so %3D/%20 prefixes cannot bypass)
        CompiledRedactionRule(
            pattern: vendorTokenAlternation,
            replacement: "[REDACTED]",
            options: []
        ),
        // 10. Three-part JWT strings (matched without fragile leading \b)
        CompiledRedactionRule(
            pattern: #"eyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}"#,
            replacement: "[REDACTED]",
            options: []
        ),
    ]

    private static let compiledResidualPatterns: [CompiledResidualPattern] = [
        CompiledResidualPattern(pattern: #"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----"#, options: [.caseInsensitive]),
        CompiledResidualPattern(pattern: #"eyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}"#, options: []),
        CompiledResidualPattern(
            pattern: #"\b(?:proxy-)?authorization["']?[\t ]*+[:=][\t ]*+["']?(?!\[REDACTED\])[^\s"'\r\n]+"#,
            options: [.caseInsensitive]
        ),
        CompiledResidualPattern(
            pattern: #"\b(?:bearer|basic|dpop|apikey)(?:\s+|%(?:25)*20)(?!\[REDACTED\])[A-Za-z0-9._~+/=-]{4,}"#,
            options: [.caseInsensitive]
        ),
        CompiledResidualPattern(pattern: #"(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{10,}"#, options: []),
        CompiledResidualPattern(pattern: #"github_pat_[A-Za-z0-9_]{12,}"#, options: []),
        CompiledResidualPattern(pattern: #"sk-[A-Za-z0-9_-]{12,}"#, options: []),
        CompiledResidualPattern(pattern: #"AIza[0-9A-Za-z_-]{20,}"#, options: []),
        CompiledResidualPattern(pattern: #"tskey-[A-Za-z0-9_-]{8,}"#, options: []),
        CompiledResidualPattern(
            pattern: #"goat_(?:live|test|tok|pat|key|sec|auth|sess|pair)[A-Za-z0-9_-]{4,}|goat_[A-Za-z0-9_-]{12,}"#,
            options: []
        ),
        CompiledResidualPattern(pattern: #"xox[bpa]-[A-Za-z0-9-]{10,}"#, options: []),
        CompiledResidualPattern(pattern: #"AKIA[0-9A-Z]{16}"#, options: []),
        CompiledResidualPattern(
            pattern: #"[a-zA-Z][a-zA-Z0-9+.-]*://(?!\[REDACTED\](?::\[REDACTED\])?@)[^/\s@]+@"#,
            options: []
        ),
        // Independent residual check for quoted sensitive JSON/KV fields (escaped-quote safe)
        CompiledResidualPattern(
            pattern: #"["']?\b(?:\#(secretKeyAlternation))\b["']?\s*[:=]\s*"(?!\[REDACTED(?:_PRIVATE_KEY)?\]")(?!")(?:\\.|[^"\\\r\n])+""#,
            options: [.caseInsensitive]
        ),
        CompiledResidualPattern(
            pattern: #"["']?\b(?:\#(secretKeyAlternation))\b["']?\s*[:=]\s*'(?!\[REDACTED(?:_PRIVATE_KEY)?\]')(?!')(?:\\.|[^'\\\r\n])+'"#,
            options: [.caseInsensitive]
        ),
        // Independent residual check for unquoted sensitive KV, numeric JSON, & percent-encoded query params
        CompiledResidualPattern(
            pattern: #"(?:\b|["']|%(?:25)*(?:3F|26|23|3B|20))(?:\#(secretKeyAlternation))\b["']?(?:[\t ]*+[:=][\t ]*+|%(?:25)*3D)(?!\[REDACTED(?:_PRIVATE_KEY)?\])(?!(?:null|true|false)(?:\b|[,}\]\s]))[^\s&;,#"'\r\n\}\]]+"#,
            options: [.caseInsensitive]
        ),
    ]

    /// True if any pre-compiled static redaction or residual pattern failed to compile.
    public static let hasCompilationFailure: Bool =
        compiledRules.contains(where: { !$0.isCompiled })
            || compiledResidualPatterns.contains(where: { !$0.isCompiled })

    public static var compiledRuleCount: Int { compiledRules.count }
    public static var compiledResidualPatternCount: Int { compiledResidualPatterns.count }

    /// Deterministically scrubs all sensitive values from arbitrary text (including structured JSON,
    /// decoded JSON string leaves, and escaped JSON strings). Fails closed if any pre-compiled
    /// pattern failed to compile.
    public static func redact(_ rawText: String) -> String {
        redact(rawText, using: compiledRules)
    }

    /// Evaluates redaction using an explicit pre-compiled rule set; fails closed if any rule failed compilation.
    public static func redact(_ rawText: String, using rules: [CompiledRedactionRule]) -> String {
        guard !rules.contains(where: { !$0.isCompiled }) else {
            return failClosedRedactionMarker
        }
        if let jsonScrubbed = redactStructuredJSONIfApplicable(rawText, using: rules) {
            return jsonScrubbed
        }
        return applyRegexRules(rawText, using: rules)
    }

    private static func applyRegexRules(_ input: String, using rules: [CompiledRedactionRule]) -> String {
        var current = input
        for rule in rules {
            guard let regex = rule.regex else {
                return failClosedRedactionMarker
            }
            let range = NSRange(current.startIndex..<current.endIndex, in: current)
            current = regex.stringByReplacingMatches(
                in: current,
                options: [],
                range: range,
                withTemplate: rule.replacement
            )
        }
        return current
    }

    /// Returns `true` if `text` still contains a high-confidence unredacted credential pattern
    /// (including inside decoded JSON string leaves), or if any residual pattern failed to compile (fail-closed).
    public static func containsResidualSecret(_ text: String) -> Bool {
        containsResidualSecret(text, using: compiledResidualPatterns)
    }

    /// Evaluates residual secret detection using an explicit pattern set; fails closed if any pattern failed compilation.
    public static func containsResidualSecret(
        _ text: String,
        using patterns: [CompiledResidualPattern]
    ) -> Bool {
        guard !patterns.contains(where: { !$0.isCompiled }) else {
            return true
        }
        if structuredJSONContainsUnredactedSecret(text, using: patterns) {
            return true
        }
        return matchesAnyResidualPattern(text, using: patterns)
    }

    private static func matchesAnyResidualPattern(
        _ text: String,
        using patterns: [CompiledResidualPattern]
    ) -> Bool {
        for entry in patterns {
            guard let regex = entry.regex else {
                return true
            }
            let range = NSRange(text.startIndex..<text.endIndex, in: text)
            if regex.firstMatch(in: text, options: [], range: range) != nil {
                return true
            }
        }
        return false
    }

    /// Redacts and verifies that zero high-confidence raw secrets survive; fails closed otherwise.
    public static func safeRedactedExport(_ rawText: String) throws -> String {
        try safeRedactedExport(
            rawText,
            usingRules: compiledRules,
            residualPatterns: compiledResidualPatterns
        )
    }

    /// Testable fail-closed export pipeline verifying compilation health, redaction, and residual scan.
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

    /// Sanitizes an export filename to strict safe ASCII characters with no path traversal,
    /// percent-encoded traversal, query/fragment smuggling, or embedded credentials.
    public static func sanitizeFilename(_ rawFilename: String) -> String {
        guard !hasCompilationFailure else {
            return defaultExportFilename
        }
        let lowered = rawFilename.lowercased()
        if lowered.contains("%2e") || lowered.contains("%2f") || lowered.contains("%5c") {
            return defaultExportFilename
        }
        // Strip query/fragment before taking filename component so ?token=... never leaks into filename
        let withoutQuery = rawFilename
            .split(whereSeparator: { $0 == "?" || $0 == "#" })
            .first
            .map(String.init) ?? ""
        let base = withoutQuery
            .replacingOccurrences(of: "\\", with: "/")
            .split(separator: "/")
            .last
            .map(String.init) ?? ""
        let scrubbed = redact(base)
        if scrubbed == failClosedRedactionMarker || containsResidualSecret(scrubbed) {
            return defaultExportFilename
        }
        let allowed = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._-")
        let filtered = String(scrubbed.unicodeScalars.filter { allowed.contains($0) })
        let trimmed = filtered.trimmingCharacters(in: CharacterSet(charactersIn: ".-"))
        if trimmed.isEmpty
            || filtered.hasPrefix(".")
            || filtered.contains("..")
            || filtered.hasSuffix(".") {
            return defaultExportFilename
        }
        return String(filtered.prefix(96))
    }

    // MARK: - Structured JSON Helpers

    private static func isSensitiveKey(_ key: String) -> Bool {
        let normalized = key
            .lowercased()
            .filter { $0.isLetter || $0.isNumber }
        return sensitiveNormalizedKeys.contains(normalized)
    }

    private static func redactStructuredJSONIfApplicable(
        _ rawText: String,
        using rules: [CompiledRedactionRule]
    ) -> String? {
        let trimmed = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (trimmed.hasPrefix("{") && trimmed.hasSuffix("}"))
            || (trimmed.hasPrefix("[") && trimmed.hasSuffix("]")),
              let data = trimmed.data(using: .utf8),
              let parsed = try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]) else {
            return nil
        }
        let sanitized = scrubJSONObject(parsed, using: rules)
        guard JSONSerialization.isValidJSONObject(sanitized),
              let outData = try? JSONSerialization.data(
                withJSONObject: sanitized,
                options: [.sortedKeys, .withoutEscapingSlashes]
              ),
              let outString = String(data: outData, encoding: .utf8) else {
            return nil
        }
        return outString
    }

    /// Recursively redacts sensitive keys AND applies regex rules to every decoded string leaf
    /// before JSON serialization (preventing escaped-slash or escaped-quote URL/token bypasses).
    private static func scrubJSONObject(
        _ value: Any,
        using rules: [CompiledRedactionRule]
    ) -> Any {
        if let dict = value as? [String: Any] {
            var next: [String: Any] = [:]
            next.reserveCapacity(dict.count)
            for (k, v) in dict {
                if isSensitiveKey(k) {
                    if v is NSNull {
                        next[k] = v
                    } else {
                        next[k] = redactionMarker
                    }
                } else {
                    next[k] = scrubJSONObject(v, using: rules)
                }
            }
            return next
        }
        if let array = value as? [Any] {
            return array.map { scrubJSONObject($0, using: rules) }
        }
        if let leafString = value as? String {
            return applyRegexRules(leafString, using: rules)
        }
        return value
    }

    private static func structuredJSONContainsUnredactedSecret(
        _ rawText: String,
        using patterns: [CompiledResidualPattern]
    ) -> Bool {
        let trimmed = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (trimmed.hasPrefix("{") && trimmed.hasSuffix("}"))
            || (trimmed.hasPrefix("[") && trimmed.hasSuffix("]")),
              let data = trimmed.data(using: .utf8),
              let parsed = try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]) else {
            return false
        }
        return jsonObjectHasUnredactedSensitiveValue(parsed, using: patterns)
    }

    /// Validates both sensitive keys AND decoded string leaves against residual secret patterns.
    private static func jsonObjectHasUnredactedSensitiveValue(
        _ value: Any,
        using patterns: [CompiledResidualPattern]
    ) -> Bool {
        if let dict = value as? [String: Any] {
            for (k, v) in dict {
                if isSensitiveKey(k) {
                    if v is NSNull { continue }
                    if let s = v as? String,
                       s.isEmpty || s == redactionMarker || s == privateKeyRedactionMarker {
                        continue
                    }
                    return true
                }
                if jsonObjectHasUnredactedSensitiveValue(v, using: patterns) {
                    return true
                }
            }
            return false
        }
        if let array = value as? [Any] {
            return array.contains(where: { jsonObjectHasUnredactedSensitiveValue($0, using: patterns) })
        }
        if let leafString = value as? String {
            return matchesAnyResidualPattern(leafString, using: patterns)
        }
        return false
    }
}
