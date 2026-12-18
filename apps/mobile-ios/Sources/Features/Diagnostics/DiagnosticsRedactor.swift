import Foundation

/// Fail-closed secret redactor for Diagnostics telemetry and exported support bundles.
///
/// Guarantees that raw bearer/basic/DPoP tokens, JWTs, cookies, API keys, passwords,
/// URL userinfo, wrapped/percent-encoded pairing links, and full or truncated PEM private
/// keys NEVER appear in displayed logs or copied/exported diagnostics bundles.
public enum DiagnosticsRedactor {
    public static let redactionMarker = "[REDACTED]"
    public static let defaultExportFilename = "goat2-diagnostics-redacted.txt"

    private struct RedactionRule: Sendable {
        let pattern: String
        let replacement: String
        let options: NSRegularExpression.Options
    }

    private static let secretKeyAlternation =
        "access[_-]?token|refresh[_-]?token|auth[_-]?token|id[_-]?token|pairing[_-]?token|pairing[_-]?code|client[_-]?secret|api[_-]?key|x-api-key|x-auth-token|private[_-]?key|signing[_-]?key|session[_-]?id|password|passwd|secret|token|cookie|session|sid|credential|dpop|jwt|authorization|proxy-authorization|auth|pen"

    private static let rules: [RedactionRule] = [
        // 1a. Complete PEM private key blocks (multiline, case-insensitive)
        RedactionRule(
            pattern: #"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----"#,
            replacement: "[REDACTED_PRIVATE_KEY]",
            options: [.caseInsensitive]
        ),
        // 1b. Truncated PEM private key blocks missing an END marker
        RedactionRule(
            pattern: #"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*$"#,
            replacement: "[REDACTED_PRIVATE_KEY]",
            options: [.caseInsensitive]
        ),
        // 2. URL userinfo credentials (scheme://user:pass@host)
        RedactionRule(
            pattern: #"([a-zA-Z][a-zA-Z0-9+.-]*://)([^/\s:@]+):([^/\s@]+)@"#,
            replacement: "$1[REDACTED]:[REDACTED]@",
            options: []
        ),
        // 3. Wrapped pairingUrl at any percent-encoding depth (mirrors v1 fatal-error-log.ts)
        RedactionRule(
            pattern: #"((?:\b|%(?:25)*(?:3F|26|23|3B|20))pairing[_-]?url(?:=|%(?:25)*3D))[^\s&"'`]+"#,
            replacement: "$1[REDACTED]",
            options: [.caseInsensitive]
        ),
        // 4. Authorization / Proxy-Authorization headers and JSON values (Bearer / Basic / DPoP)
        RedactionRule(
            pattern: #"(["']?(?:proxy-)?authorization["']?\s*[:=]\s*["']?)(?:bearer|basic|dpop)(?:\s+|%(?:25)*20)[^\r\n,;"']+"#,
            replacement: "$1[REDACTED]",
            options: [.caseInsensitive]
        ),
        // 5. Standalone Bearer / Basic / DPoP credentials (including %20-encoded space)
        RedactionRule(
            pattern: #"\b(bearer|basic|dpop)(?:\s+|%(?:25)*20)[A-Za-z0-9._~+/=-]{4,}"#,
            replacement: "$1 [REDACTED]",
            options: [.caseInsensitive]
        ),
        // 6a. Quoted Cookie / Set-Cookie fields
        RedactionRule(
            pattern: #"(["']?(?:set-)?cookie["']?\s*[:=]\s*)(["'])[^"'\r\n]*\2"#,
            replacement: "$1$2[REDACTED]$2",
            options: [.caseInsensitive]
        ),
        // 6b. Unquoted Cookie / Set-Cookie headers
        RedactionRule(
            pattern: #"\b((?:set-)?cookie\s*[:=]\s*)[^\r\n]+"#,
            replacement: "$1[REDACTED]",
            options: [.caseInsensitive]
        ),
        // 7. Quoted JSON / key-value secret fields (snake_case, camelCase, kebab-case)
        RedactionRule(
            pattern: #"(["']?(?:\#(secretKeyAlternation))["']?\s*[:=]\s*)(["'])[^"'\r\n]*\2"#,
            replacement: "$1$2[REDACTED]$2",
            options: [.caseInsensitive]
        ),
        // 8. Unquoted key-value & URL query params including multi-depth %3F/%26/%23/%3B/%20 & %3D
        RedactionRule(
            pattern: #"((?:\b|%(?:25)*(?:3F|26|23|3B|20))(?:\#(secretKeyAlternation)|key|code|sig|signature)(?:\s*[:=]\s*|%(?:25)*3D))(?:(?!%(?:25)*(?:26|23))[^\s&;,#"'\r\n])+"#,
            replacement: "$1[REDACTED]",
            options: [.caseInsensitive]
        ),
        // 9. Vendor token prefixes (matched without fragile leading \b so %3D/%20 prefixes cannot bypass)
        RedactionRule(
            pattern: #"(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{10,}|github_pat_[A-Za-z0-9_]{12,}|sk-[A-Za-z0-9_-]{12,}|xox[bpa]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16}"#,
            replacement: "[REDACTED]",
            options: []
        ),
        // 10. Three-part JWT strings (matched without fragile leading \b)
        RedactionRule(
            pattern: #"eyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}"#,
            replacement: "[REDACTED]",
            options: []
        ),
    ]

    private static let residualSecretPatterns: [(pattern: String, options: NSRegularExpression.Options)] = [
        (#"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----"#, [.caseInsensitive]),
        (#"eyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}"#, []),
        (#"\b(?:bearer|basic|dpop)(?:\s+|%(?:25)*20)(?!\[REDACTED\])[A-Za-z0-9._~+/=-]{4,}"#, [.caseInsensitive]),
        (#"(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{10,}"#, []),
        (#"github_pat_[A-Za-z0-9_]{12,}"#, []),
        (#"sk-[A-Za-z0-9_-]{12,}"#, []),
        (#"xox[bpa]-[A-Za-z0-9-]{10,}"#, []),
        (#"AKIA[0-9A-Z]{16}"#, []),
        (#"[a-zA-Z][a-zA-Z0-9+.-]*://(?!\[REDACTED\]:\[REDACTED\]@)[^/\s:@]+:[^/\s@]+@"#, []),
    ]

    /// Deterministically scrubs all sensitive values from arbitrary text.
    public static func redact(_ rawText: String) -> String {
        var current = rawText
        for rule in rules {
            guard let regex = try? NSRegularExpression(pattern: rule.pattern, options: rule.options) else {
                continue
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

    /// Returns `true` if `text` still contains a high-confidence unredacted credential pattern.
    public static func containsResidualSecret(_ text: String) -> Bool {
        for entry in residualSecretPatterns {
            guard let regex = try? NSRegularExpression(pattern: entry.pattern, options: entry.options) else {
                continue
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
        let scrubbed = redact(rawText)
        if containsResidualSecret(scrubbed) {
            throw M4CServiceError.redactionFailed(
                reason: "Diagnostics export blocked: residual credential pattern detected after redaction."
            )
        }
        return scrubbed
    }

    /// Sanitizes an export filename to strict safe ASCII characters with no path traversal.
    public static func sanitizeFilename(_ rawFilename: String) -> String {
        let base = rawFilename
            .replacingOccurrences(of: "\\", with: "/")
            .split(separator: "/")
            .last
            .map(String.init) ?? ""
        let scrubbed = redact(base)
        let allowed = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._-")
        let filtered = String(scrubbed.unicodeScalars.filter { allowed.contains($0) })
        if filtered.isEmpty || filtered.hasPrefix(".") || filtered.contains("..") {
            return defaultExportFilename
        }
        return String(filtered.prefix(96))
    }
}
