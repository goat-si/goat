import Foundation

/// Fail-closed secret redactor for Diagnostics telemetry and exported support bundles.
///
/// Guarantees that raw bearer tokens, JWTs, cookies, API keys, passwords, pairing secrets,
/// and PEM private keys NEVER appear in displayed logs or copied/exported diagnostics bundles.
public enum DiagnosticsRedactor {
    public static let redactionMarker = "[REDACTED]"

    private struct RedactionRule: Sendable {
        let pattern: String
        let replacement: String
        let options: NSRegularExpression.Options
    }

    private static let rules: [RedactionRule] = [
        // 1. PEM private key blocks (multiline)
        RedactionRule(
            pattern: #"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----"#,
            replacement: "[REDACTED_PRIVATE_KEY]",
            options: [.caseInsensitive]
        ),
        // 2. Authorization / Proxy-Authorization headers
        RedactionRule(
            pattern: #"(?i)\b((?:proxy-)?authorization\s*[:=]\s*)(?:bearer|basic|dpop)\s+[^\r\n,;\"']+"#,
            replacement: "$1[REDACTED]",
            options: []
        ),
        // 3. Standalone Bearer / DPoP tokens
        RedactionRule(
            pattern: #"(?i)\b(bearer|dpop)\s+[A-Za-z0-9._~+/=-]{8,}"#,
            replacement: "$1 [REDACTED]",
            options: []
        ),
        // 4. Cookie / Set-Cookie headers
        RedactionRule(
            pattern: #"(?i)\b((?:set-)?cookie\s*[:=]\s*)[^\r\n]+"#,
            replacement: "$1[REDACTED]",
            options: []
        ),
        // 5. Quoted JSON / key-value secret fields
        RedactionRule(
            pattern: #"(?i)([\"']?(?:access_token|refresh_token|auth_token|id_token|pairing_token|pairing_code|client_secret|api_key|apikey|x-api-key|private_key|signing_key|password|passwd|secret|token|cookie|session_id|session|sid|credential|dpop|jwt)[\"']?\s*[:=]\s*)([\"'])[^\"'\r\n]*\2"#,
            replacement: "$1$2[REDACTED]$2",
            options: []
        ),
        // 6. Unquoted key-value secret fields and URL query params
        RedactionRule(
            pattern: #"(?i)(\b(?:access_token|refresh_token|auth_token|id_token|pairing_token|pairing_code|client_secret|api_key|apikey|x-api-key|private_key|signing_key|password|passwd|secret|token|cookie|session_id|session|sid|credential|dpop|jwt|sig|signature)\s*[:=]\s*)([^\s&;,\"'\r\n]+)"#,
            replacement: "$1[REDACTED]",
            options: []
        ),
        // 7. Known vendor token prefixes (GitHub, OpenAI/Anthropic, Slack, AWS)
        RedactionRule(
            pattern: #"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{10,}\b|\bgithub_pat_[A-Za-z0-9_]{12,}\b|\bsk-[A-Za-z0-9_-]{12,}\b|\bxox[bpa]-[A-Za-z0-9-]{10,}\b|\bAKIA[0-9A-Z]{16}\b"#,
            replacement: "[REDACTED]",
            options: []
        ),
        // 8. Three-part JWT tokens
        RedactionRule(
            pattern: #"\beyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\b"#,
            replacement: "[REDACTED]",
            options: []
        ),
    ]

    private static let residualSecretPatterns: [String] = [
        #"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----"#,
        #"\beyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\b"#,
        #"(?i)\b(?:bearer|dpop)\s+(?!\[REDACTED\])[A-Za-z0-9._~+/=-]{8,}"#,
        #"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{10,}\b"#,
        #"\bgithub_pat_[A-Za-z0-9_]{12,}\b"#,
        #"\bsk-[A-Za-z0-9_-]{12,}\b"#,
        #"\bxox[bpa]-[A-Za-z0-9-]{10,}\b"#,
        #"\bAKIA[0-9A-Z]{16}\b"#,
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
        for pattern in residualSecretPatterns {
            guard let regex = try? NSRegularExpression(pattern: pattern, options: []) else {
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
}
