package si.goat.mobile.features.diagnostics

import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

/**
 * Fail-closed, idempotent secret redactor mirroring iOS SSOT `DiagnosticsRedactor`.
 *
 * Guarantees that raw Authorization headers (Bearer, Basic, Token, Digest, ApiKey, DPoP),
 * JWTs, cookies, API keys, passwords, pairing codes/signatures, single- or two-part URL
 * userinfo, wrapped/percent-encoded pairing links, vendor tokens (GOAT, Gemini, OpenAI,
 * Anthropic, Tailscale, GitHub, Slack, AWS), and full or truncated PEM private keys NEVER
 * appear in displayed logs, filenames, or copied/exported diagnostics bundles, while keeping
 * valid JSON syntax, ordinary prose, and idempotent re-redaction intact.
 */
object DiagnosticsRedactor {
    const val REDACTION_MARKER = "[REDACTED]"
    const val DEFAULT_EXPORT_FILENAME = "goat2-diagnostics-redacted.txt"

    private const val SECRET_KEY_ALTERNATION =
        "access[_-]?token|refresh[_-]?token|auth[_-]?token|id[_-]?token|" +
            "pairing[_-]?token|pair[_-]?token|pairing[_-]?code|pair[_-]?code|" +
            "auth[_-]?code|verify[_-]?code|client[_-]?secret|secret[_-]?key|" +
            "x[_-]?api[_-]?key|x[_-]?auth[_-]?token|api[_-]?key|private[_-]?key|" +
            "signing[_-]?key|session[_-]?id|proxy[_-]?authorization|authorization|" +
            "password|passwd|signature|credential|secret|token|cookie|session|" +
            "sid|dpop|jwt|auth|code|sig|key|pen"

    private data class RedactionRule(
        val regex: Regex,
        val replacement: String,
    )

    private val rules: List<RedactionRule> = listOf(
        // 1a. Complete PEM private key blocks (multiline, case-insensitive)
        RedactionRule(
            regex = Regex(
                """-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "[REDACTED_PRIVATE_KEY]",
        ),
        // 1b. Truncated PEM private key blocks missing an END marker
        RedactionRule(
            regex = Regex(
                """-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*$""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "[REDACTED_PRIVATE_KEY]",
        ),
        // 2a. URL userinfo credentials with user:pass@host
        RedactionRule(
            regex = Regex("""([a-zA-Z][a-zA-Z0-9+.-]*://)(?!\[REDACTED\]:\[REDACTED\]@)([^/\s:@]+):([^/\s@]+)@"""),
            replacement = "$1[REDACTED]:[REDACTED]@",
        ),
        // 2b. Single-token URL userinfo credentials (scheme://token@host)
        RedactionRule(
            regex = Regex("""([a-zA-Z][a-zA-Z0-9+.-]*://)(?!\[REDACTED\](?::\[REDACTED\])?@)([^/\s@]+)@"""),
            replacement = "$1[REDACTED]@",
        ),
        // 3. Wrapped pairingUrl at any percent-encoding depth (mirrors v1 fatal-error-log.ts)
        RedactionRule(
            regex = Regex(
                """((?:\b|%(?:25)*(?:3F|26|23|3B|20))pairing[_-]?url(?:=|%(?:25)*3D))(?!\[REDACTED\](?:$|[\s&"'`]))[^\s&"'`]+""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1[REDACTED]",
        ),
        // 4a. Quoted JSON/KV Authorization / Proxy-Authorization values (full key name inside matching quotes)
        RedactionRule(
            regex = Regex(
                """((["'])(?:proxy[_-]?)?authorization\2\s*[:=]\s*)(["'])(?:[^"'\\\r\n]|\\.)*\3""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1$3[REDACTED]$3",
        ),
        // 4b. Unquoted HTTP Authorization / Proxy-Authorization header lines (all schemes, incl. multi-field Digest)
        RedactionRule(
            regex = Regex(
                """\b((?:proxy[_-]?)?authorization[ \t]*:[ \t]*)(?![ \t]*\[REDACTED\][ \t]*(?:$|\r|\n))[^\r\n]+""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1[REDACTED]",
        ),
        // 4c. Unquoted Authorization= query/text assignments with scheme + credential
        RedactionRule(
            regex = Regex(
                """\b((?:proxy[_-]?)?authorization[ \t]*=[ \t]*)(?:bearer|basic|token|digest|apikey|api-key|dpop|oauth|hmac)(?:[ \t]+|%(?:25)*20)[^\r\n&;"']+""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1[REDACTED]",
        ),
        // 5a. Standalone Bearer / DPoP / ApiKey credentials (including %20-encoded space)
        RedactionRule(
            regex = Regex(
                """\b(bearer|dpop|apikey|api-key)(?:[ \t]+|%(?:25)*20)(?!\[REDACTED\])[A-Za-z0-9._~+/=-]{4,}""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1 [REDACTED]",
        ),
        // 5b. Standalone Basic credentials (case-sensitive word exclusion preserves prose like "Basic connectivity")
        RedactionRule(
            regex = Regex(
                """\b([Bb][Aa][Ss][Ii][Cc])(?:[ \t]+|%(?:25)*20)(?!\[REDACTED\])(?!(?:[A-Z]?[a-z]+)(?:$|[\s.,;:!?)\]}]))[A-Za-z0-9._~+/=:-]{4,}""",
            ),
            replacement = "$1 [REDACTED]",
        ),
        // 5c. Standalone Digest credentials (key=value comma-separated list)
        RedactionRule(
            regex = Regex(
                """\b(digest)(?:[ \t]+|%(?:25)*20)(?!\[REDACTED\])(?:[A-Za-z0-9_-]+[ \t]*=[ \t]*(?:"(?:[^"\\\r\n]|\\.)*"|[^,\s\r\n]+)(?:,[ \t]*)?)+""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1 [REDACTED]",
        ),
        // 6a. Quoted Cookie / Set-Cookie fields (complete key name only)
        RedactionRule(
            regex = Regex(
                """((["'])(?:set[_-]?)?cookie\2[ \t]*[:=][ \t]*)(["'])(?:[^"'\\\r\n]|\\.)*\3""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1$3[REDACTED]$3",
        ),
        // 6b. Unquoted Cookie / Set-Cookie headers
        RedactionRule(
            regex = Regex(
                """\b((?:set[_-]?)?cookie[ \t]*:[ \t]*)(?![ \t]*\[REDACTED\][ \t]*(?:$|\r|\n))[^\r\n]+""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1[REDACTED]",
        ),
        // 7a. Quoted JSON secret fields (exact complete key inside matching quotes; preserves e.g. "statusCode")
        RedactionRule(
            regex = Regex(
                """((["'])(?:$SECRET_KEY_ALTERNATION)\2[ \t]*[:=][ \t]*)(["'])(?:[^"'\\\r\n]|\\.)*\3""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1$3[REDACTED]$3",
        ),
        // 7b. Unquoted JSON values (numeric/bare) for quoted secret keys — emit valid JSON string "[REDACTED]"
        RedactionRule(
            regex = Regex(
                """((["'])(?:$SECRET_KEY_ALTERNATION)\2[ \t]*:[ \t]*)(?!["'\[{])[^\s,\}\]\r\n]+""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1\"[REDACTED]\"",
        ),
        // 7c. Unquoted key with quoted value (e.g. token="abc", pair_code='123')
        RedactionRule(
            regex = Regex(
                """(\b(?:$SECRET_KEY_ALTERNATION)[ \t]*[:=][ \t]*)(["'])(?:[^"'\\\r\n]|\\.)*\2""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1$2[REDACTED]$2",
        ),
        // 8. Unquoted key-value & URL query/fragment params (idempotent on [REDACTED], blocks [REDACTED]suffix bypass)
        RedactionRule(
            regex = Regex(
                """((?:\b|%(?:25)*(?:3F|26|23|3B|20))(?:$SECRET_KEY_ALTERNATION)(?:[ \t]*[:=][ \t]*|%(?:25)*3D))(?![ \t]*\[REDACTED\](?:$|[\s&;,#"'\r\n\}\]]|%(?:25)*(?:26|23)))(?:(?!%(?:25)*(?:26|23))(?:\[REDACTED\]|[^\s&;,#"'\r\n\}\]]))+""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1[REDACTED]",
        ),
        // 9. Vendor token prefixes (matched without fragile leading \b so %3D/%20 cannot bypass)
        RedactionRule(
            regex = Regex(
                """(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{10,}|""" +
                    """github_pat_[A-Za-z0-9_]{12,}|""" +
                    """sk-[A-Za-z0-9_-]{12,}|""" +
                    """tskey-[A-Za-z0-9_-]{8,}|""" +
                    """AIza[0-9A-Za-z_-]{20,}|""" +
                    """goat_[A-Za-z0-9_-]{8,}|""" +
                    """xox[bpa]-[A-Za-z0-9-]{10,}|""" +
                    """AKIA[0-9A-Z]{16}""",
            ),
            replacement = "[REDACTED]",
        ),
        // 10. Three-part JWT strings (matched without fragile leading \b)
        RedactionRule(
            regex = Regex("""eyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}"""),
            replacement = "[REDACTED]",
        ),
    )

    private val residualSecretPatterns: List<Regex> = listOf(
        Regex("""-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----""", setOf(RegexOption.IGNORE_CASE)),
        Regex("""eyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}"""),
        Regex(
            """\b(?:proxy[_-]?)?authorization\s*[:=]\s*["']?(?!\[REDACTED\])(?:bearer|basic|token|digest|apikey|api-key|dpop)(?:\s+|%(?:25)*20)[^\s"'\r\n]+""",
            setOf(RegexOption.IGNORE_CASE),
        ),
        Regex(
            """\b(?:bearer|dpop|apikey|api-key)(?:\s+|%(?:25)*20)(?!\[REDACTED\])[A-Za-z0-9._~+/=-]{4,}""",
            setOf(RegexOption.IGNORE_CASE),
        ),
        Regex(
            """\b[Bb][Aa][Ss][Ii][Cc](?:[ \t]+|%(?:25)*20)(?!\[REDACTED\])(?!(?:[A-Z]?[a-z]+)(?:$|[\s.,;:!?)\]}]))[A-Za-z0-9._~+/=:-]{4,}""",
        ),
        Regex(
            """\bdigest(?:\s+|%(?:25)*20)(?!\[REDACTED\])[A-Za-z0-9_-]+\s*=""",
            setOf(RegexOption.IGNORE_CASE),
        ),
        Regex("""(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{10,}"""),
        Regex("""github_pat_[A-Za-z0-9_]{12,}"""),
        Regex("""sk-[A-Za-z0-9_-]{12,}"""),
        Regex("""tskey-[A-Za-z0-9_-]{8,}"""),
        Regex("""AIza[0-9A-Za-z_-]{20,}"""),
        Regex("""goat_[A-Za-z0-9_-]{8,}"""),
        Regex("""xox[bpa]-[A-Za-z0-9-]{10,}"""),
        Regex("""AKIA[0-9A-Z]{16}"""),
        Regex("""[a-zA-Z][a-zA-Z0-9+.-]*://(?!\[REDACTED\](?::\[REDACTED\])?@)[^/\s@]+@"""),
    )

    fun redact(rawText: String): String {
        var current = rawText
        for (rule in rules) {
            current = rule.regex.replace(current, rule.replacement)
        }
        return current
    }

    fun containsResidualSecret(text: String): Boolean =
        residualSecretPatterns.any { it.containsMatchIn(text) }

    fun safeRedactedExport(rawText: String): M4CResult<String> {
        val scrubbed = redact(rawText)
        if (containsResidualSecret(scrubbed)) {
            return M4CResult.Failure(
                M4CServiceError.RedactionFailed(
                    "Diagnostics export blocked: residual credential pattern detected after redaction.",
                ),
            )
        }
        return M4CResult.Success(scrubbed)
    }

    fun sanitizeFilename(rawFilename: String): String {
        val base = rawFilename.replace('\\', '/').substringAfterLast('/')
        val scrubbed = redact(base)
        if (containsResidualSecret(scrubbed)) {
            return DEFAULT_EXPORT_FILENAME
        }
        val filtered = scrubbed.filter { ch ->
            (ch in 'A'..'Z') || (ch in 'a'..'z') || (ch in '0'..'9') || ch == '.' || ch == '_' || ch == '-'
        }
        if (filtered.isEmpty() || filtered.startsWith('.') || filtered.contains("..")) {
            return DEFAULT_EXPORT_FILENAME
        }
        return filtered.take(96)
    }
}
