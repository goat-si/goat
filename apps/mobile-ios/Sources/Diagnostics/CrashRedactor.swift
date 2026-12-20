import Foundation

/// Linear-time, fail-closed redaction-first scrubber for native iOS MetricKit payloads,
/// crash messages, and call-stack trees.
///
/// - Pre-compiles every regular expression once as a static constant; if any pattern fails
///   compilation, fails closed with `failClosedMarker` rather than leaking raw text.
/// - Handles both literal `/` and JSON-escaped `\/` (emitted by `NSJSONSerialization` in
///   `MXCallStackTree.jsonRepresentation()`) and recursively scrubs decoded JSON string leaves.
/// - Preserves crash stack frame module names, symbols, addresses, and offsets while scrubbing
///   PEM private keys, URL credentials, secret query/fragment parameters, auth/cookie headers,
///   JWTs, prefixed API keys, JSON/key-value secrets, email addresses, and local user/container paths.
public enum CrashRedactor {
    public static let redactedMarker = "[REDACTED]"
    public static let redactedCredentialsMarker = "[REDACTED_CREDENTIALS]"
    public static let redactedJWTMarker = "[REDACTED_JWT]"
    public static let redactedPrivateKeyMarker = "[REDACTED_PRIVATE_KEY]"
    public static let redactedEmailMarker = "[REDACTED_EMAIL]"
    public static let redactedPathMarker = "[REDACTED_PATH]"
    public static let failClosedMarker = "[REDACTED_REDACTION_ENGINE_FAILURE]"

    private static let knownRedactionMarkers: Set<String> = [
        redactedMarker,
        redactedCredentialsMarker,
        redactedJWTMarker,
        redactedPrivateKeyMarker,
        redactedEmailMarker,
        redactedPathMarker,
        failClosedMarker,
    ]

    private struct CompiledRule: @unchecked Sendable {
        let regex: NSRegularExpression?
        let replacement: String

        init(
            pattern: String,
            replacement: String,
            options: NSRegularExpression.Options = []
        ) {
            self.regex = try? NSRegularExpression(pattern: pattern, options: options)
            self.replacement = replacement
        }

        var isCompiled: Bool { regex != nil }
    }

    private static let secretKeyAlternation =
        "pen|noise_key|noiseKey|room_key|roomKey|device_code|deviceCode|" +
            "code_verifier|codeVerifier|pairing_code|pairingCode|pair_code|pairCode|" +
            "pairing_token|pairingToken|entitlement|assertion|proof|" +
            "access_token|accessToken|refresh_token|refreshToken|id_token|idToken|" +
            "auth_token|authToken|session_token|sessionToken|session_id|sessionId|" +
            "api_key|api-key|apikey|apiKey|x-api-key|x-auth-token|" +
            "secret_key|secretKey|client_secret|clientSecret|private_key|privateKey|" +
            "signing_key|signingKey|password|passwd|pwd|" +
            "proxy-authorization|authorization|auth|token|secret|signature|sig|" +
            "set-cookie|cookie|session|sid|credential|dpop|jwt|(?<!status )(?<!http )(?<!exit )(?<!error )code|key"

    private static let sensitiveNormalizedKeys: Set<String> = [
        "pen", "noisekey", "roomkey", "devicecode", "codeverifier",
        "pairingcode", "paircode", "pairingtoken", "pairingurl",
        "entitlement", "assertion", "proof",
        "accesstoken", "refreshtoken", "idtoken", "authtoken", "sessiontoken", "sessionid",
        "apikey", "xapikey", "xauthtoken",
        "secretkey", "clientsecret", "privatekey", "signingkey",
        "password", "passwd", "pwd",
        "proxyauthorization", "authorization", "auth", "token", "secret",
        "signature", "sig", "setcookie", "cookie", "session", "sid",
        "credential", "dpop", "jwt", "code", "key",
    ]

    private static let compiledRules: [CompiledRule] = [
        // 1a. URL embedded user:pass credentials (supports both :// and :\/\/)
        CompiledRule(
            pattern: #"([A-Za-z][A-Za-z0-9+.-]{1,15}:(?://|\\\/\\\/))(?!\[REDACTED(?:_CREDENTIALS)?\](?::\[REDACTED\])?@)([^/\s\\@"'<>:]{1,256}):([^/\s\\@"'<>]{1,256})@"#,
            replacement: "$1[REDACTED_CREDENTIALS]@"
        ),
        // 1b. URL embedded single-token credentials (scheme://token@host)
        CompiledRule(
            pattern: #"([A-Za-z][A-Za-z0-9+.-]{1,15}:(?://|\\\/\\\/))(?!\[REDACTED(?:_CREDENTIALS)?\]@)([^/\s\\@"'<>:]{1,256})@"#,
            replacement: "$1[REDACTED_CREDENTIALS]@"
        ),
        // 2a. Wrapped/percent-encoded pairingUrl (bounded encoding depth for strict O(n) time)
        CompiledRule(
            pattern: #"((?:\b|%(?:25){0,4}(?:3F|26|23|3B|20))pairing[_-]?url(?:=|%(?:25){0,4}3D))(?!\[REDACTED\](?:[\s&"'<>`]|$))[^\s&"'<>`]+"#,
            replacement: "$1[REDACTED]",
            options: [.caseInsensitive]
        ),
        // 2b. URL query/fragment secret parameters (raw & percent-encoded, bounded O(n) lookahead)
        CompiledRule(
            pattern: #"((?:[?&#;]|%(?:25){0,4}(?:3F|26|23|3B))(?:\#(secretKeyAlternation))(?:=|%(?:25){0,4}3D))(?!\[REDACTED(?:_[A-Z_]+)?\](?:[\s&#;,"'<>\\]|%(?:25){0,4}(?:26|23)|$))(?:(?!%(?:25){0,4}(?:26|23))[^\s&#;,"'<>\\])+"#,
            replacement: "$1[REDACTED]",
            options: [.caseInsensitive]
        ),
        // 3a. Quoted Authorization / Proxy-Authorization / Cookie / Set-Cookie fields (escaped-quote safe, linear)
        CompiledRule(
            pattern: #"(["']?(?:proxy-)?authorization["']?[ \t]*[:=][ \t]*")(?!\[REDACTED\]")[^"\\\r\n]*(?:\\.[^"\\\r\n]*)*""#,
            replacement: #"$1[REDACTED]""#,
            options: [.caseInsensitive]
        ),
        CompiledRule(
            pattern: #"(["']?(?:proxy-)?authorization["']?[ \t]*[:=][ \t]*')(?!\[REDACTED\]')[^'\\\r\n]*(?:\\.[^'\\\r\n]*)*'"#,
            replacement: "$1[REDACTED]'",
            options: [.caseInsensitive]
        ),
        CompiledRule(
            pattern: #"(["']?(?:set-)?cookie["']?[ \t]*[:=][ \t]*")(?!\[REDACTED\]")[^"\\\r\n]*(?:\\.[^"\\\r\n]*)*""#,
            replacement: #"$1[REDACTED]""#,
            options: [.caseInsensitive]
        ),
        CompiledRule(
            pattern: #"(["']?(?:set-)?cookie["']?[ \t]*[:=][ \t]*')(?!\[REDACTED\]')[^'\\\r\n]*(?:\\.[^'\\\r\n]*)*'"#,
            replacement: "$1[REDACTED]'",
            options: [.caseInsensitive]
        ),
        // 3b. Full-line unquoted HTTP auth & cookie headers
        CompiledRule(
            pattern: #"\b(Authorization|Proxy-Authorization|X-Api-Key|X-Auth-Token|Set-Cookie|Cookie)[ \t]*:[ \t]*(?!\[REDACTED\](?:[ \t]*$|[\r\n"',;}]))[^\r\n]+"#,
            replacement: "$1: [REDACTED]",
            options: [.caseInsensitive]
        ),
        // 4. Standalone Bearer / Basic / Token / DPoP / ApiKey credentials (raw or %20-encoded space)
        CompiledRule(
            pattern: #"\b(Bearer|Basic|Token|DPoP|ApiKey)(?:[ \t]+|%(?:25){0,4}20)(?!\[REDACTED\](?:[\s,;}\]"')\r\n]|$))[A-Za-z0-9._~+/=\[\]-]{4,}"#,
            replacement: "$1 [REDACTED]",
            options: [.caseInsensitive]
        ),
        // 5. Compact JWS/JWT tokens
        CompiledRule(
            pattern: #"eyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]*"#,
            replacement: "[REDACTED_JWT]"
        ),
        // 6. Common prefixed API keys and platform tokens
        CompiledRule(
            pattern: #"(?:sk-[A-Za-z0-9_-]{12,}|pk_[A-Za-z0-9_-]{12,}|gh[pousr]_[A-Za-z0-9]{10,}|github_pat_[A-Za-z0-9_]{12,}|AIza[0-9A-Za-z_-]{20,}|AKIA[0-9A-Z]{16}|xox[baprs]-[A-Za-z0-9-]{10,}|tskey-[A-Za-z0-9_-]{8,}|goat_(?:live|test|tok|pat|key|sec|auth|sess|pair)[A-Za-z0-9_-]{4,}|goat_[A-Za-z0-9_-]{12,})"#,
            replacement: "[REDACTED]"
        ),
        // 7a. Double-quoted JSON/KV secret fields (escaped-quote safe, linear)
        CompiledRule(
            pattern: #"(["']?\b(?:\#(secretKeyAlternation))\b["']?[ \t]*[:=][ \t]*")(?!\[REDACTED(?:_[A-Z_]+)?\]")[^"\\\r\n]*(?:\\.[^"\\\r\n]*)*""#,
            replacement: #"$1[REDACTED]""#,
            options: [.caseInsensitive]
        ),
        // 7b. Single-quoted KV secret fields (escaped-quote safe, linear)
        CompiledRule(
            pattern: #"(["']?\b(?:\#(secretKeyAlternation))\b["']?[ \t]*[:=][ \t]*')(?!\[REDACTED(?:_[A-Z_]+)?\]')[^'\\\r\n]*(?:\\.[^'\\\r\n]*)*'"#,
            replacement: "$1[REDACTED]'",
            options: [.caseInsensitive]
        ),
        // 7c. Unquoted KV & embedded/truncated numeric JSON secret assignments on the same line
        //     (supports optional quotes around key, preserves Swift signatures like `refresh(code:)`,
        //     prevents `[REDACTED]spoof` prefix bypasses, and preserves URL `&`/`#` delimiters)
        CompiledRule(
            pattern: #"(["']?\b(?:\#(secretKeyAlternation))\b["']?[ \t]*[:=][ \t]*)(?!\[REDACTED(?:_[A-Z_]+)?\](?:[\s,;}\]"')&#\r\n]|$))(?:\[REDACTED(?:_[A-Z_]+)?\][^\s,;}\]"')&#\r\n]+|[^\s,;}\]"')&#\r\n]+)"#,
            replacement: "$1[REDACTED]",
            options: [.caseInsensitive]
        ),
        // 8. Email addresses
        CompiledRule(
            pattern: #"\b[A-Za-z0-9._%+-]{1,64}@[A-Za-z0-9.-]{1,253}\.[A-Za-z]{2,24}\b"#,
            replacement: "[REDACTED_EMAIL]"
        ),
        // 9a. file:// URIs (raw file:///... and JSON-escaped file:\/\/\/...)
        CompiledRule(
            pattern: #"\bfile:(?://|\\\/\\\/)(?!\[REDACTED_PATH\](?:[\s"',;\])}>\\\r\n]|$))(?:\\\/)?[^\s"',;\])}>\\\r\n]+(?:\\\/[^\s"',;\])}>\\\r\n]+)*"#,
            replacement: "file://[REDACTED_PATH]",
            options: [.caseInsensitive]
        ),
        // 9b. Local iOS / macOS / Unix / Android user & container paths (supports / and \/)
        CompiledRule(
            pattern: #"(?:(?:/|\\\/)(?:Users|home|Volumes|sdcard)|(?:/|\\\/)(?:private(?:/|\\\/))?var(?:/|\\\/)(?:mobile(?:/|\\\/))?(?:Containers|containers)|(?:/|\\\/)data(?:/|\\\/)(?:user_de(?:/|\\\/)\d+|user(?:/|\\\/)\d+|data)|(?:/|\\\/)storage(?:/|\\\/)(?:emulated(?:/|\\\/)\d+|[A-Za-z0-9-]+)|(?:/|\\\/)mnt(?:/|\\\/)(?:user(?:/|\\\/)\d+|sdcard))(?:/|\\\/)[^\s"',;:\])}>\\\r\n]+(?:\\\/[^\s"',;:\])}>\\\r\n]+)*"#,
            replacement: "[REDACTED_PATH]"
        ),
        // 9c. Windows user profile paths (single or JSON-escaped double backslashes)
        CompiledRule(
            pattern: #"\b[A-Za-z]:(?:\\|\\\\)Users(?:\\|\\\\)[^\s"',;:\])}>/\r\n]+"#,
            replacement: "[REDACTED_PATH]"
        ),
    ]

    /// True if any pre-compiled static redaction pattern failed to compile.
    public static let hasCompilationFailure: Bool = compiledRules.contains { !$0.isCompiled }

    /// Scrubs PEM private keys, URL credentials, secret query/fragment params, auth/cookie headers,
    /// JWTs, prefixed API keys, JSON/key-value secrets, email addresses, and local user/container
    /// file paths in deterministic linear passes while preserving crash stack frames.
    public static func redactText(_ input: String) -> String {
        guard !input.isEmpty else { return input }
        guard !hasCompilationFailure else { return failClosedMarker }

        if let jsonScrubbed = redactStructuredJSONIfApplicable(input) {
            return jsonScrubbed
        }
        return applyLinearPasses(input)
    }

    /// Defense-in-depth re-redaction of an existing `CrashReport` before external export.
    public static func redactReport(_ report: CrashReport) -> CrashReport {
        report.updating(
            title: redactText(report.title),
            message: redactText(report.message),
            stackTrace: redactText(report.stackTrace),
            signalName: .some(report.signalName.map(redactText))
        )
    }

    /// Truncates `input` so its UTF-8 byte length is strictly `<= maxBytes` without ever
    /// splitting a multi-byte UTF-8 scalar.
    public static func truncateUTF8Safely(_ input: String, maxBytes: Int) -> String {
        guard maxBytes > 0, !input.isEmpty else { return "" }
        if input.utf8.count <= maxBytes { return input }
        var usedBytes = 0
        var scalars = String.UnicodeScalarView()
        for scalar in input.unicodeScalars {
            let scalarBytes = scalar.utf8.count
            if usedBytes + scalarBytes > maxBytes {
                break
            }
            scalars.append(scalar)
            usedBytes += scalarBytes
        }
        return String(scalars)
    }

    /// Linear single-pass scanner for PEM private key blocks. Redacts both closed
    /// `-----BEGIN ... PRIVATE KEY-----...-----END ... PRIVATE KEY-----` blocks and
    /// truncated/unclosed blocks through end of input. Rejects malformed multiline header
    /// labels so a broken prefix cannot shadow a subsequent real PEM block.
    internal static func redactPemPrivateKeyBlocks(_ input: String) -> String {
        let beginMarker = "-----BEGIN "
        guard input.range(of: beginMarker, options: [.caseInsensitive]) != nil else { return input }
        var out = ""
        out.reserveCapacity(input.count)
        var cursor = input.startIndex

        while cursor < input.endIndex {
            guard let startRange = input.range(
                of: beginMarker,
                options: [.caseInsensitive],
                range: cursor..<input.endIndex
            ) else {
                out.append(contentsOf: input[cursor..<input.endIndex])
                break
            }
            let afterBegin = startRange.upperBound
            guard let headerEndRange = input.range(of: "-----", range: afterBegin..<input.endIndex) else {
                out.append(contentsOf: input[cursor..<input.endIndex])
                break
            }
            let label = input[afterBegin..<headerEndRange.lowerBound]
            if label.contains("\n") || label.contains("\r") {
                out.append(contentsOf: input[cursor..<afterBegin])
                cursor = afterBegin
                continue
            }
            let isPrivateKey = label.range(of: "PRIVATE KEY", options: [.caseInsensitive]) != nil
            if !isPrivateKey {
                out.append(contentsOf: input[cursor..<headerEndRange.upperBound])
                cursor = headerEndRange.upperBound
                continue
            }
            out.append(contentsOf: input[cursor..<startRange.lowerBound])
            out.append(redactedPrivateKeyMarker)
            let endMarker = "-----END \(label)-----"
            if let endRange = input.range(
                of: endMarker,
                options: [.caseInsensitive],
                range: headerEndRange.upperBound..<input.endIndex
            ) {
                cursor = endRange.upperBound
            } else {
                // Truncated/unclosed PEM block: redact through end of input.
                cursor = input.endIndex
            }
        }
        return out
    }

    private static func applyLinearPasses(_ input: String) -> String {
        var current = redactPemPrivateKeyBlocks(input)
        for rule in compiledRules {
            guard let regex = rule.regex else {
                return failClosedMarker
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

    // MARK: - Structured JSON Leaf Scrubbing (handles MetricKit `\/` escapes cleanly)

    private static func isSensitiveKey(_ key: String) -> Bool {
        let normalized = key
            .lowercased()
            .filter { $0.isLetter || $0.isNumber }
        return sensitiveNormalizedKeys.contains(normalized)
    }

    private static func redactStructuredJSONIfApplicable(_ rawText: String) -> String? {
        let trimmed = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (trimmed.hasPrefix("{") && trimmed.hasSuffix("}"))
            || (trimmed.hasPrefix("[") && trimmed.hasSuffix("]")),
              let data = trimmed.data(using: .utf8),
              let parsed = try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]) else {
            return nil
        }
        let scrubbed = scrubJSONValue(parsed)
        guard JSONSerialization.isValidJSONObject(scrubbed),
              let outData = try? JSONSerialization.data(
                withJSONObject: scrubbed,
                options: [.sortedKeys, .withoutEscapingSlashes]
              ),
              let outString = String(data: outData, encoding: .utf8) else {
            return nil
        }
        return outString
    }

    private static func scrubJSONValue(_ value: Any) -> Any {
        if let dict = value as? [String: Any] {
            var next: [String: Any] = [:]
            next.reserveCapacity(dict.count)
            for (k, v) in dict {
                if isSensitiveKey(k) {
                    if v is NSNull {
                        next[k] = v
                    } else if let str = v as? String, knownRedactionMarkers.contains(str) {
                        next[k] = str
                    } else {
                        next[k] = redactedMarker
                    }
                } else {
                    next[k] = scrubJSONValue(v)
                }
            }
            return next
        }
        if let array = value as? [Any] {
            return array.map(scrubJSONValue)
        }
        if let leafString = value as? String {
            return applyLinearPasses(leafString)
        }
        return value
    }
}
