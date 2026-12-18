package si.goat.mobile.features.diagnostics

import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

/**
 * Fail-closed secret redactor mirroring iOS SSOT `DiagnosticsRedactor`.
 *
 * Guarantees that raw bearer tokens, JWTs, cookies, API keys, passwords, pairing secrets,
 * and PEM private keys NEVER appear in displayed logs or copied/exported diagnostics bundles.
 */
object DiagnosticsRedactor {
    const val REDACTION_MARKER = "[REDACTED]"

    private data class RedactionRule(
        val regex: Regex,
        val replacement: String,
    )

    private val rules: List<RedactionRule> = listOf(
        // 1. PEM private key blocks (multiline)
        RedactionRule(
            regex = Regex(
                """-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "[REDACTED_PRIVATE_KEY]",
        ),
        // 2. Authorization / Proxy-Authorization headers
        RedactionRule(
            regex = Regex(
                """\b((?:proxy-)?authorization\s*[:=]\s*)(?:bearer|basic|dpop)\s+[^\r\n,;"']+""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1[REDACTED]",
        ),
        // 3. Standalone Bearer / DPoP tokens
        RedactionRule(
            regex = Regex(
                """\b(bearer|dpop)\s+[A-Za-z0-9._~+/=-]{8,}""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1 [REDACTED]",
        ),
        // 4. Cookie / Set-Cookie headers
        RedactionRule(
            regex = Regex(
                """\b((?:set-)?cookie\s*[:=]\s*)[^\r\n]+""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1[REDACTED]",
        ),
        // 5. Quoted JSON / key-value secret fields
        RedactionRule(
            regex = Regex(
                """(["']?(?:access_token|refresh_token|auth_token|id_token|pairing_token|pairing_code|client_secret|api_key|apikey|x-api-key|private_key|signing_key|password|passwd|secret|token|cookie|session_id|session|sid|credential|dpop|jwt)["']?\s*[:=]\s*)(["'])[^"'\r\n]*\2""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1$2[REDACTED]$2",
        ),
        // 6. Unquoted key-value secret fields and URL query params
        RedactionRule(
            regex = Regex(
                """(\b(?:access_token|refresh_token|auth_token|id_token|pairing_token|pairing_code|client_secret|api_key|apikey|x-api-key|private_key|signing_key|password|passwd|secret|token|cookie|session_id|session|sid|credential|dpop|jwt|sig|signature)\s*[:=]\s*)([^\s&;,"'\r\n]+)""",
                setOf(RegexOption.IGNORE_CASE),
            ),
            replacement = "$1[REDACTED]",
        ),
        // 7. Known vendor token prefixes (GitHub, OpenAI/Anthropic, Slack, AWS)
        RedactionRule(
            regex = Regex(
                """\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{10,}\b|\bgithub_pat_[A-Za-z0-9_]{12,}\b|\bsk-[A-Za-z0-9_-]{12,}\b|\bxox[bpa]-[A-Za-z0-9-]{10,}\b|\bAKIA[0-9A-Z]{16}\b""",
            ),
            replacement = "[REDACTED]",
        ),
        // 8. Three-part JWT tokens
        RedactionRule(
            regex = Regex("""\beyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\b"""),
            replacement = "[REDACTED]",
        ),
    )

    private val residualSecretPatterns: List<Regex> = listOf(
        Regex("""-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----""", setOf(RegexOption.IGNORE_CASE)),
        Regex("""\beyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\b"""),
        Regex("""\b(?:bearer|dpop)\s+(?!\[REDACTED\])[A-Za-z0-9._~+/=-]{8,}""", setOf(RegexOption.IGNORE_CASE)),
        Regex("""\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{10,}\b"""),
        Regex("""\bgithub_pat_[A-Za-z0-9_]{12,}\b"""),
        Regex("""\bsk-[A-Za-z0-9_-]{12,}\b"""),
        Regex("""\bxox[bpa]-[A-Za-z0-9-]{10,}\b"""),
        Regex("""\bAKIA[0-9A-Z]{16}\b"""),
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
}
