package si.goat.mobile.features.diagnostics

import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

/**
 * Fail-closed secret redactor mirroring iOS SSOT `DiagnosticsRedactor`.
 *
 * Guarantees that raw bearer/basic/DPoP tokens, JWTs, cookies, API keys, passwords,
 * URL userinfo, wrapped/percent-encoded pairing links, and full or truncated PEM private
 * keys NEVER appear in displayed logs or copied/exported diagnostics bundles.
 */
object DiagnosticsRedactor {
    const val REDACTION_MARKER = "[REDACTED]"
    const val DEFAULT_EXPORT_FILENAME = "goat2-diagnostics-redacted.txt"

    private const val SECRET_KEY_ALTERNATION =
        "access[_-]?token|refresh[_-]?token|auth[_-]?token|id[_-]?token|pairing[_-]?token|pairing[_-]?code|client[_-]?secret|api[_-]?key|x-api-key|x-auth-token|private[_-]?key|signing[_-]?key|session[_-]?id|password|passwd|secret|token|cookie|session|sid|credential|dpop|jwt|authorization|proxy-authorization|auth|pen"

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
        // 2. URL userinfo credentials (scheme://user:pass@host)
        RedactionRule(
            regex = Regex("""([a-zA-Z][a-zA-Z0-9+.-]*://)([^/\s:@]+):([^/\s@]+)@"""),
            replacement = "$1[REDACTED]:[REDACTED]@",
        ),
        // 3. Wrapped pairingUrl at any percent-encoding depth (mirrors v1 fatal-error-log.ts)
        RedactionRule(
            regex = Regex(
                """((?:\b|%(?:25)*(?:3F|26|23|3B|20))pairing[_-]?url(?:=|%(?:25)*3D))[^\s&"'`]+""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1[REDACTED]",
        ),
        // 4. Authorization / Proxy-Authorization headers and JSON values (Bearer / Basic / DPoP)
        RedactionRule(
            regex = Regex(
                """(["']?(?:proxy-)?authorization["']?\s*[:=]\s*["']?)(?:bearer|basic|dpop)(?:\s+|%(?:25)*20)[^\r\n,;"']+""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1[REDACTED]",
        ),
        // 5. Standalone Bearer / Basic / DPoP credentials (including %20-encoded space)
        RedactionRule(
            regex = Regex(
                """\b(bearer|basic|dpop)(?:\s+|%(?:25)*20)[A-Za-z0-9._~+/=-]{4,}""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1 [REDACTED]",
        ),
        // 6a. Quoted Cookie / Set-Cookie fields
        RedactionRule(
            regex = Regex(
                """(["']?(?:set-)?cookie["']?\s*[:=]\s*)(["'])[^"'\r\n]*\2""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1$2[REDACTED]$2",
        ),
        // 6b. Unquoted Cookie / Set-Cookie headers
        RedactionRule(
            regex = Regex(
                """\b((?:set-)?cookie\s*[:=]\s*)[^\r\n]+""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1[REDACTED]",
        ),
        // 7. Quoted JSON / key-value secret fields (snake_case, camelCase, kebab-case)
        RedactionRule(
            regex = Regex(
                """(["']?(?:$SECRET_KEY_ALTERNATION)["']?\s*[:=]\s*)(["'])[^"'\r\n]*\2""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1$2[REDACTED]$2",
        ),
        // 8. Unquoted key-value & URL query params including multi-depth %3F/%26/%23/%3B/%20 & %3D
        RedactionRule(
            regex = Regex(
                """((?:\b|%(?:25)*(?:3F|26|23|3B|20))(?:$SECRET_KEY_ALTERNATION|key|code|sig|signature)(?:\s*[:=]\s*|%(?:25)*3D))(?:(?!%(?:25)*(?:26|23))[^\s&;,#"'\r\n])+""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1[REDACTED]",
        ),
        // 9. Vendor token prefixes (matched without fragile leading \b so %3D/%20 cannot bypass)
        RedactionRule(
            regex = Regex(
                """(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{10,}|github_pat_[A-Za-z0-9_]{12,}|sk-[A-Za-z0-9_-]{12,}|xox[bpa]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16}""",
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
            """\b(?:bearer|basic|dpop)(?:\s+|%(?:25)*20)(?!\[REDACTED\])[A-Za-z0-9._~+/=-]{4,}""",
            setOf(RegexOption.IGNORE_CASE),
        ),
        Regex("""(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{10,}"""),
        Regex("""github_pat_[A-Za-z0-9_]{12,}"""),
        Regex("""sk-[A-Za-z0-9_-]{12,}"""),
        Regex("""xox[bpa]-[A-Za-z0-9-]{10,}"""),
        Regex("""AKIA[0-9A-Z]{16}"""),
        Regex("""[a-zA-Z][a-zA-Z0-9+.-]*://(?!\[REDACTED\]:\[REDACTED\]@)[^/\s:@]+:[^/\s@]+@"""),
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
        val filtered = scrubbed.filter { ch ->
            (ch in 'A'..'Z') || (ch in 'a'..'z') || (ch in '0'..'9') || ch == '.' || ch == '_' || ch == '-'
        }
        if (filtered.isEmpty() || filtered.startsWith('.') || filtered.contains("..")) {
            return DEFAULT_EXPORT_FILENAME
        }
        return filtered.take(96)
    }
}
