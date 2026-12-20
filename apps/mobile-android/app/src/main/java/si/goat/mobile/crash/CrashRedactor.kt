package si.goat.mobile.crash

import java.util.IdentityHashMap

/**
 * Formatted, already-redacted representation of a JVM [Throwable].
 */
data class RedactedThrowable(
    val exceptionClass: String,
    val message: String,
    val stackTrace: String,
    val truncated: Boolean,
)

/**
 * Linear-time redaction-first scrubber for crash messages, stack traces, and historical exit traces.
 *
 * All passes use single-pass linear scanners or non-backtracking character-class regexes so hostile
 * or massive payloads cannot trigger catastrophic backtracking during fatal crash handling.
 */
object CrashRedactor {

    private const val REDACTED = "[REDACTED]"
    private const val REDACTED_CREDENTIALS = "[REDACTED_CREDENTIALS]"
    private const val REDACTED_JWT = "[REDACTED_JWT]"
    private const val REDACTED_PRIVATE_KEY = "[REDACTED_PRIVATE_KEY]"
    private const val REDACTED_EMAIL = "[REDACTED_EMAIL]"
    private const val REDACTED_PATH = "[REDACTED_PATH]"

    private const val SECRET_KEY_NAMES =
        "pen|noiseKey|noise_key|room_key|roomKey|device_code|deviceCode|code_verifier|codeVerifier|" +
            "entitlement|assertion|proof|access_token|refresh_token|id_token|auth_token|session_token|" +
            "api_key|api-key|apikey|secret_key|client_secret|private_key|password|passwd|pwd|" +
            "authorization|auth|token|secret|signature|sig|cookie|session|jwt|key"

    // 1. URL embedded credentials: scheme://user:pass@host -> scheme://[REDACTED_CREDENTIALS]@host
    private val URL_CREDENTIALS_REGEX =
        Regex("""([A-Za-z][A-Za-z0-9+.-]{1,15}://)([^/\s@"']{1,256})@""")

    // 2. URL query/fragment secret parameters (?pen=..., &access_token=..., #code_verifier=...)
    private val URL_SECRET_PARAM_REGEX =
        Regex("""(?i)([?&#](?:$SECRET_KEY_NAMES)=)[^&#\s"'<>]+""")

    // 3. Full-line HTTP auth & cookie headers (may contain spaces and semicolons up to CR/LF)
    private val SENSITIVE_HEADER_REGEX =
        Regex("""(?i)\b(Authorization|Proxy-Authorization|X-Api-Key|X-Auth-Token|Set-Cookie|Cookie)[ \t]*:[ \t]*[^\r\n]+""")

    // 4. Standalone Bearer / Basic / Token credentials (same-line only)
    private val AUTH_SCHEME_TOKEN_REGEX =
        Regex("""(?i)\b(Bearer|Basic|Token)[ \t]+[A-Za-z0-9._~+/=-]{6,}""")

    // 5. Compact JWS/JWT tokens
    private val JWT_REGEX =
        Regex("""\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]*""")

    // 6. Common prefixed API keys and cloud credentials
    private val PREFIXED_API_KEY_REGEX =
        Regex(
            """\b(?:sk-[A-Za-z0-9_-]{12,}|pk_[A-Za-z0-9_-]{12,}|""" +
                """gh[pous]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|""" +
                """AIza[0-9A-Za-z_-]{30,}|AKIA[0-9A-Z]{16}|xox[baprs]-[A-Za-z0-9-]{10,})\b""",
        )

    // 7a. Structured JSON secret fields ("access_token": "value")
    private val JSON_SECRET_FIELD_REGEX =
        Regex("""(?i)("(?:$SECRET_KEY_NAMES)"[ \t]*:[ \t]*)"[^"\r\n]*"""")

    // 7b. Key-value secret assignments on the same line (token=value, password: value)
    private val KV_SECRET_REGEX =
        Regex("""(?i)\b((?:$SECRET_KEY_NAMES)[ \t]*[:=][ \t]*)("[^"\r\n]*"|'[^'\r\n]*'|[^\s,;}\]"']+)""")

    // 8. Email addresses
    private val EMAIL_REGEX =
        Regex("""\b[A-Za-z0-9._%+-]{1,64}@[A-Za-z0-9.-]{1,253}\.[A-Za-z]{2,24}\b""")

    // 9a. file:// URIs
    private val FILE_URI_REGEX =
        Regex("""(?i)\bfile://[^\s"',;:\])>]+""")

    // 9b. Android / Unix / macOS user and app-private local paths
    private val UNIX_LOCAL_PATH_REGEX =
        Regex(
            """(?:/data/user_de/\d+/|/data/user/\d+/|/data/data/|/storage/emulated/\d+/|""" +
                """/storage/[A-Za-z0-9-]+/|/mnt/user/\d+/|/mnt/sdcard/|/sdcard/|/Users/|/home/)[^\s"',;:\])>]+""",
        )

    // 9c. Windows user profile paths (any drive letter)
    private val WINDOWS_LOCAL_PATH_REGEX =
        Regex("""\b[A-Za-z]:\\Users\\[^\s"',;:\])>]+""")

    /**
     * Scrubs PEM private keys, URL credentials, secret query parameters, auth/cookie headers,
     * JWTs, prefixed API keys, JSON/key-value secrets, email addresses, and local file paths
     * in deterministic linear passes while preserving Kotlin/Java stack frames.
     */
    fun redactText(input: String): String {
        if (input.isEmpty()) return input
        var text = redactPemPrivateKeyBlocks(input)
        text = URL_CREDENTIALS_REGEX.replace(text) { match ->
            "${match.groupValues[1]}$REDACTED_CREDENTIALS@"
        }
        text = URL_SECRET_PARAM_REGEX.replace(text) { match ->
            "${match.groupValues[1]}$REDACTED"
        }
        text = SENSITIVE_HEADER_REGEX.replace(text) { match ->
            "${match.groupValues[1]}: $REDACTED"
        }
        text = AUTH_SCHEME_TOKEN_REGEX.replace(text) { match ->
            "${match.groupValues[1]} $REDACTED"
        }
        text = JWT_REGEX.replace(text, REDACTED_JWT)
        text = PREFIXED_API_KEY_REGEX.replace(text, REDACTED)
        text = JSON_SECRET_FIELD_REGEX.replace(text) { match ->
            """${match.groupValues[1]}"$REDACTED""""
        }
        text = KV_SECRET_REGEX.replace(text) { match ->
            val valuePart = match.groupValues[2]
            if (valuePart.startsWith("[REDACTED")) match.value else "${match.groupValues[1]}$REDACTED"
        }
        text = EMAIL_REGEX.replace(text, REDACTED_EMAIL)
        text = FILE_URI_REGEX.replace(text, "file://$REDACTED_PATH")
        text = UNIX_LOCAL_PATH_REGEX.replace(text, REDACTED_PATH)
        text = WINDOWS_LOCAL_PATH_REGEX.replace(text, REDACTED_PATH)
        return text
    }

    /**
     * Defense-in-depth re-redaction of an existing [CrashReport] before external export.
     */
    fun redactReport(report: CrashReport): CrashReport = report.copy(
        threadName = redactText(report.threadName),
        exceptionClass = redactText(report.exceptionClass),
        message = redactText(report.message),
        stackTrace = redactText(report.stackTrace),
    )

    /**
     * Formats [throwable] into bounded, cycle-safe, redacted fields without ever throwing even on
     * hostile or self-referential [Throwable] instances.
     */
    fun formatThrowable(
        throwable: Throwable,
        maxFrames: Int = CrashCaptureConfig.DEFAULT_MAX_STACK_FRAMES,
        maxCauseDepth: Int = CrashCaptureConfig.DEFAULT_MAX_CAUSE_DEPTH,
        maxSuppressedPerNode: Int = CrashCaptureConfig.DEFAULT_MAX_SUPPRESSED_PER_NODE,
        maxTotalNodes: Int = CrashCaptureConfig.DEFAULT_MAX_TOTAL_THROWABLE_NODES,
        maxRawMessageChars: Int = CrashCaptureConfig.DEFAULT_MAX_RAW_MESSAGE_CHARS,
        maxRawStackChars: Int = CrashCaptureConfig.DEFAULT_MAX_RAW_STACK_CHARS,
    ): RedactedThrowable {
        val rawClass = runCatching { throwable::class.java.name }.getOrDefault("java.lang.Throwable")
        val rawMessage = runCatching { throwable.message.orEmpty() }.getOrDefault("")
        var truncated = false
        val cappedRawMessage = if (rawMessage.length > maxRawMessageChars) {
            truncated = true
            rawMessage.substring(0, maxRawMessageChars)
        } else {
            rawMessage
        }

        val visited = IdentityHashMap<Throwable, Boolean>()
        val builder = StringBuilder(minOf(4096, maxRawStackChars))
        var visitedNodes = 0

        fun appendBounded(s: String): Boolean {
            val remaining = maxRawStackChars - builder.length
            if (remaining <= 0) {
                truncated = true
                return false
            }
            if (s.length <= remaining) {
                builder.append(s)
                return true
            }
            builder.append(s, 0, remaining)
            truncated = true
            return false
        }

        fun renderNode(current: Throwable, prefix: String, depth: Int) {
            if (depth > maxCauseDepth || visitedNodes >= maxTotalNodes) {
                truncated = true
                appendBounded("$prefix... [cause depth or node cap reached]\n")
                return
            }
            if (visited.containsKey(current)) {
                appendBounded("$prefix[CIRCULAR REFERENCE: ${runCatching { current::class.java.name }.getOrDefault("Throwable")}]\n")
                return
            }
            visited[current] = true
            visitedNodes++

            val clsName = runCatching { current::class.java.name }.getOrDefault("java.lang.Throwable")
            val msgRaw = runCatching { current.message.orEmpty() }.getOrDefault("")
            val msgCapped = if (msgRaw.length > maxRawMessageChars) {
                truncated = true
                msgRaw.substring(0, maxRawMessageChars)
            } else {
                msgRaw
            }
            val header = if (msgCapped.isNotEmpty()) "$prefix$clsName: $msgCapped\n" else "$prefix$clsName\n"
            if (!appendBounded(header)) return

            val frames = runCatching { current.stackTrace }.getOrNull().orEmpty()
            val frameLimit = minOf(frames.size, maxFrames)
            for (i in 0 until frameLimit) {
                val frameStr = runCatching { frames[i].toString() }.getOrDefault("<frame unavailable>")
                if (!appendBounded("\tat $frameStr\n")) return
            }
            if (frames.size > frameLimit) {
                truncated = true
                if (!appendBounded("\t... ${frames.size - frameLimit} more\n")) return
            }

            val suppressed = runCatching { current.suppressed }.getOrNull().orEmpty()
            val supLimit = minOf(suppressed.size, maxSuppressedPerNode)
            for (i in 0 until supLimit) {
                renderNode(suppressed[i], "Suppressed: ", depth + 1)
                if (builder.length >= maxRawStackChars) return
            }
            if (suppressed.size > supLimit) {
                truncated = true
                if (!appendBounded("Suppressed: ... ${suppressed.size - supLimit} more\n")) return
            }

            val cause = runCatching { current.cause }.getOrNull()
            if (cause != null && cause !== current) {
                renderNode(cause, "Caused by: ", depth + 1)
            }
        }

        renderNode(throwable, "", 0)

        return RedactedThrowable(
            exceptionClass = redactText(rawClass),
            message = redactText(cappedRawMessage),
            stackTrace = redactText(builder.toString().trimEnd()),
            truncated = truncated,
        )
    }

    /**
     * Truncates [input] so its UTF-8 byte length is strictly `<= maxBytes` without ever splitting a
     * UTF-16 surrogate pair.
     */
    fun truncateUtf8Safely(input: String, maxBytes: Int): String {
        if (maxBytes <= 0 || input.isEmpty()) return ""
        val out = StringBuilder(minOf(input.length, maxBytes))
        var usedBytes = 0
        var i = 0
        while (i < input.length) {
            val codePoint = input.codePointAt(i)
            val charCount = Character.charCount(codePoint)
            val cpBytes = when {
                codePoint <= 0x7F -> 1
                codePoint <= 0x7FF -> 2
                codePoint <= 0xFFFF -> 3
                else -> 4
            }
            if (usedBytes + cpBytes > maxBytes) break
            out.appendCodePoint(codePoint)
            usedBytes += cpBytes
            i += charCount
        }
        return out.toString()
    }

    /**
     * Linear single-pass scanner for PEM private key blocks. Redacts both closed
     * `-----BEGIN ... PRIVATE KEY-----...-----END ... PRIVATE KEY-----` blocks and truncated/unclosed
     * blocks up to the end of input so partial traces never leak private key material.
     */
    internal fun redactPemPrivateKeyBlocks(input: String): String {
        val beginMarker = "-----BEGIN "
        if (!input.contains(beginMarker)) return input
        val out = StringBuilder(input.length)
        var cursor = 0
        while (cursor < input.length) {
            val start = input.indexOf(beginMarker, cursor)
            if (start < 0) {
                out.append(input, cursor, input.length)
                break
            }
            val headerEnd = input.indexOf("-----", start + beginMarker.length)
            if (headerEnd < 0) {
                out.append(input, cursor, input.length)
                break
            }
            val label = input.substring(start + beginMarker.length, headerEnd)
            // A real PEM header label stays on a single line; if CR/LF appears before closing "-----",
            // treat this as a malformed prefix so it cannot shadow a subsequent real PEM block.
            if (label.indexOf('\n') >= 0 || label.indexOf('\r') >= 0) {
                out.append(input, cursor, start + beginMarker.length)
                cursor = start + beginMarker.length
                continue
            }
            val isPrivateKey = label.contains("PRIVATE KEY", ignoreCase = true)
            if (!isPrivateKey) {
                out.append(input, cursor, headerEnd + 5)
                cursor = headerEnd + 5
                continue
            }
            out.append(input, cursor, start)
            out.append(REDACTED_PRIVATE_KEY)
            val endMarker = "-----END $label-----"
            val endIdx = input.indexOf(endMarker, headerEnd + 5)
            if (endIdx < 0) {
                // Truncated/unclosed PEM block: redact through end of input so key body never leaks.
                cursor = input.length
            } else {
                cursor = endIdx + endMarker.length
            }
        }
        return out.toString()
    }
}
