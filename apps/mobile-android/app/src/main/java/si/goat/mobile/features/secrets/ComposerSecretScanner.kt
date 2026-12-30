package si.goat.mobile.features.secrets
/** A secret span. Its diagnostic representation deliberately omits the secret value. */
class DetectedSecret(
    val start: Int,
    val end: Int,
    val value: String,
    val name: String,
    val ruleId: String,
) {
    override fun toString(): String =
        "DetectedSecret(start=$start, end=$end, [REDACTED])"
}
object ComposerSecretScanner {
    private const val MASK = "••••"
    private const val MAX_NAME_LENGTH = 64

    /** Shorter values are found inside ordinary names by chance, for example while the value is still being typed. */
    private const val MIN_COMPARED_VALUE = 6

    /** The first characters of every rule. Most text is skipped on this check alone. */
    private const val FIRST_CHARS = "-ABbeghlnprsxy"

    /** Which characters besides letters and digits may not stand right before a key. */
    private enum class Boundary { ALNUM, UNDERSCORE, UNDERSCORE_HYPHEN }
    private enum class Alphabet { ALNUM, UPPER_ALNUM, ALNUM_UNDERSCORE, ALNUM_UNDERSCORE_HYPHEN }

    private data class SimpleRule(
        val prefix: String,
        val id: String,
        val minimumTail: Int,
        val boundary: Boundary,
        val alphabet: Alphabet,
        val fallbackName: String,
    )

    private data class Span(val start: Int, val end: Int, val ruleId: String)
    private data class Assignment(val name: String, val valueStart: Int)

    private val simpleRules = listOf(
        SimpleRule("github_pat_", "github-pat", 20, Boundary.UNDERSCORE, Alphabet.ALNUM_UNDERSCORE, "GITHUB_TOKEN"),
        SimpleRule("ghp_", "github-token", 20, Boundary.UNDERSCORE, Alphabet.ALNUM, "GITHUB_TOKEN"),
        SimpleRule("gho_", "github-token", 20, Boundary.UNDERSCORE, Alphabet.ALNUM, "GITHUB_TOKEN"),
        SimpleRule("ghu_", "github-token", 20, Boundary.UNDERSCORE, Alphabet.ALNUM, "GITHUB_TOKEN"),
        SimpleRule("ghs_", "github-token", 20, Boundary.UNDERSCORE, Alphabet.ALNUM, "GITHUB_TOKEN"),
        SimpleRule("ghr_", "github-token", 20, Boundary.UNDERSCORE, Alphabet.ALNUM, "GITHUB_TOKEN"),
        SimpleRule("glpat-", "gitlab-token", 20, Boundary.UNDERSCORE_HYPHEN, Alphabet.ALNUM_UNDERSCORE_HYPHEN, "GITLAB_TOKEN"),
        SimpleRule("gldt-", "gitlab-token", 20, Boundary.UNDERSCORE_HYPHEN, Alphabet.ALNUM_UNDERSCORE_HYPHEN, "GITLAB_TOKEN"),
        SimpleRule("glrt-", "gitlab-token", 20, Boundary.UNDERSCORE_HYPHEN, Alphabet.ALNUM_UNDERSCORE_HYPHEN, "GITLAB_TOKEN"),
        SimpleRule("glcbt-", "gitlab-token", 20, Boundary.UNDERSCORE_HYPHEN, Alphabet.ALNUM_UNDERSCORE_HYPHEN, "GITLAB_TOKEN"),
        SimpleRule("gloas-", "gitlab-token", 20, Boundary.UNDERSCORE_HYPHEN, Alphabet.ALNUM_UNDERSCORE_HYPHEN, "GITLAB_TOKEN"),
        SimpleRule("glptt-", "gitlab-token", 20, Boundary.UNDERSCORE_HYPHEN, Alphabet.ALNUM_UNDERSCORE_HYPHEN, "GITLAB_TOKEN"),
        SimpleRule("xai-", "xai-api-key", 20, Boundary.UNDERSCORE_HYPHEN, Alphabet.ALNUM_UNDERSCORE_HYPHEN, "XAI_API_KEY"),
        SimpleRule("AIza", "google-api-key", 35, Boundary.UNDERSCORE_HYPHEN, Alphabet.ALNUM_UNDERSCORE_HYPHEN, "GOOGLE_API_KEY"),
        SimpleRule("goat_mcp_", "goat-mcp-token", 20, Boundary.UNDERSCORE, Alphabet.ALNUM_UNDERSCORE_HYPHEN, "GOAT_MCP_TOKEN"),
        SimpleRule("AKIA", "aws-access-key", 16, Boundary.ALNUM, Alphabet.UPPER_ALNUM, "AWS_ACCESS_KEY_ID"),
        SimpleRule("ASIA", "aws-access-key", 16, Boundary.ALNUM, Alphabet.UPPER_ALNUM, "AWS_ACCESS_KEY_ID"),
        SimpleRule("sk_live_", "stripe-key", 20, Boundary.UNDERSCORE, Alphabet.ALNUM, "STRIPE_SECRET_KEY"),
        SimpleRule("rk_live_", "stripe-key", 20, Boundary.UNDERSCORE, Alphabet.ALNUM, "STRIPE_SECRET_KEY"),
        SimpleRule("hf_", "huggingface-token", 20, Boundary.UNDERSCORE, Alphabet.ALNUM, "HF_TOKEN"),
        SimpleRule("npm_", "npm-token", 20, Boundary.UNDERSCORE, Alphabet.ALNUM, "NPM_TOKEN"),
        SimpleRule("pypi-", "pypi-token", 20, Boundary.UNDERSCORE_HYPHEN, Alphabet.ALNUM_UNDERSCORE_HYPHEN, "PYPI_TOKEN"),
        SimpleRule("gsk_", "groq-api-key", 20, Boundary.UNDERSCORE, Alphabet.ALNUM, "GROQ_API_KEY"),
        SimpleRule("pplx-", "perplexity-api-key", 20, Boundary.UNDERSCORE_HYPHEN, Alphabet.ALNUM, "PERPLEXITY_API_KEY"),
        SimpleRule("lin_api_", "linear-api-key", 20, Boundary.UNDERSCORE, Alphabet.ALNUM, "LINEAR_API_KEY"),
        SimpleRule("sk-", "openai-style-key", 16, Boundary.UNDERSCORE_HYPHEN, Alphabet.ALNUM_UNDERSCORE_HYPHEN, "OPENAI_API_KEY"),
    )
    private val publicPrefixes = arrayOf(
        "NEXT_PUBLIC_", "NUXT_PUBLIC_", "EXPO_PUBLIC_", "PUBLIC_", "VITE_",
        "REACT_APP_", "VUE_APP_", "GATSBY_", "STORYBOOK_",
    )
    fun detect(text: CharSequence): List<DetectedSecret> {
        if (text.isEmpty()) return emptyList()
        val input = text.toString()
        val found = ArrayList<DetectedSecret>()
        var i = 0
        var lineStart = 0
        var assignment: Assignment? = parseAssignment(input, 0)
        while (i < input.length) {
            if (i == lineStart) assignment = parseAssignment(input, lineStart)
            val span = matchAt(input, i)
            if (span != null) {
                // A front-end build ships these variables to every browser, so the owner already publishes the value.
                if (assignedName(input, span, assignment)?.let(::isPublicName) != true) {
                    val name = inferredName(input, span, assignment)
                    found += DetectedSecret(span.start, span.end, input.substring(span.start, span.end), name, span.ruleId)
                }
                i = span.end
                continue
            }
            if (input[i] == '\r' || input[i] == '\n') lineStart = i + 1
            i++
        }
        return found
    }

    /** Strips detected API keys/tokens from [text] (parity with iOS `SecretAnswerText.withoutKeys`). */
    fun redactDetected(text: String): String {
        val found = detect(text)
        if (found.isEmpty()) return text
        val out = StringBuilder(text.length)
        var cursor = 0
        for (secret in found) {
            if (secret.start > cursor) out.append(text, cursor, secret.start)
            cursor = maxOf(cursor, secret.end)
        }
        if (cursor < text.length) out.append(text, cursor, text.length)
        return out.toString()
    }

    fun isValidSecretName(name: String, value: CharSequence? = null): Boolean {
        if (name.isEmpty() || name.length > MAX_NAME_LENGTH || !isNameStart(name[0])) return false
        for (i in 1 until name.length) if (!isNamePart(name[i])) return false
        if (value != null && value.length >= MIN_COMPARED_VALUE && name.contains(value)) return false
        return !containsKeyShape(name)
    }

    fun uniqueName(name: String, taken: Set<String>): String {
        val base = if (isValidSecretName(name)) name else "SECRET_TOKEN"
        if (base !in taken) return base
        var suffix = 2
        while (true) {
            val tail = "_$suffix"
            val candidate = base.take(MAX_NAME_LENGTH - tail.length) + tail
            if (candidate !in taken) return candidate
            suffix++
        }
    }

    fun mask(value: CharSequence): String {
        val raw = value.toString()
        val prefix = knownPrefix(raw)
        val hidden = raw.length - prefix.length - 4
        if (hidden < 12) return MASK
        return prefix + MASK + raw.takeLast(4)
    }

    private fun matchAt(text: CharSequence, index: Int): Span? {
        if (text[index] !in FIRST_CHARS) return null
        pemAt(text, index)?.let { return it }
        matchSpecific(text, index, true)?.let { return it }
        bearerAt(text, index)?.let { return it }
        return null
    }

    private fun matchSpecific(text: CharSequence, index: Int, boundary: Boolean): Span? {
        for (rule in simpleRules) {
            if (!text.regionMatches(index, rule.prefix, 0, rule.prefix.length, ignoreCase = false)) continue
            if (boundary && !hasBoundary(text, index, rule.boundary)) continue
            val end = consume(text, index + rule.prefix.length, rule.alphabet)
            if (end - index - rule.prefix.length < rule.minimumTail) continue
            return Span(index, if (rule.id == "gitlab-token") consumeSegments(text, end) else end, rule.id)
        }
        if (text.regionMatches(index, "AQ.", 0, 3, false) && (!boundary || hasBoundary(text, index, Boundary.UNDERSCORE_HYPHEN))) {
            val end = consume(text, index + 3, Alphabet.ALNUM_UNDERSCORE_HYPHEN)
            if (end - index - 3 >= 20) return Span(index, end, "google-api-key")
        }
        if (text.regionMatches(index, "ya29.", 0, 5, false) && (!boundary || hasBoundary(text, index, Boundary.UNDERSCORE_HYPHEN))) {
            googleOAuthEnd(text, index + 5)?.let { return Span(index, it, "google-oauth-token") }
        }
        if (text.regionMatches(index, "g2s1.", 0, 5, false) && (!boundary || hasBoundary(text, index, Boundary.UNDERSCORE_HYPHEN))) {
            val first = consume(text, index + 5, Alphabet.ALNUM_UNDERSCORE_HYPHEN)
            if (first < text.length && text[first] == '.') {
                val end = consume(text, first + 1, Alphabet.ALNUM_UNDERSCORE_HYPHEN)
                if (first > index + 5 && end > first + 1) return Span(index, end, "goat-share-token")
            }
        }
        if (text.regionMatches(index, "xapp-", 0, 5, false) || slackPrefixLength(text, index) > 0) {
            val prefixLength = if (text.regionMatches(index, "xapp-", 0, 5, false)) 5 else slackPrefixLength(text, index)
            if (!boundary || hasBoundary(text, index, Boundary.UNDERSCORE)) {
                val end = consume(text, index + prefixLength, Alphabet.ALNUM_UNDERSCORE_HYPHEN)
                if (end - index - prefixLength >= 10) return Span(index, end, "slack-token")
            }
        }
        jwtAt(text, index, boundary)?.let { return it }
        return null
    }

    private fun bearerAt(text: CharSequence, index: Int): Span? {
        if (!text.regionMatches(index, "Bearer", 0, 6, true) || !hasBoundary(text, index, Boundary.UNDERSCORE)) return null
        var tokenStart = index + 6
        while (tokenStart < text.length && (text[tokenStart] == ' ' || text[tokenStart] == '\t')) tokenStart++
        if (tokenStart == index + 6) return null
        var end = consumeBearer(text, tokenStart)
        while (end > tokenStart && text[end - 1] == '.') end--
        if (end - tokenStart < 16) return null
        matchSpecific(text, tokenStart, true)?.let { return it }
        return Span(tokenStart, end, "bearer-auth")
    }

    /** Up to the matching END line, or for a cut-off key up to the last full line of key text. */
    private fun pemAt(text: CharSequence, index: Int): Span? {
        if (!text.regionMatches(index, "-----BEGIN ", 0, 11, false)) return null
        val beginEnd = pemLabelEnd(text, index + 11) ?: return null
        val nextMarker = text.indexOf("-----", beginEnd)
        if (nextMarker >= 0 && text.regionMatches(nextMarker, "-----END ", 0, 9, false)) {
            pemLabelEnd(text, nextMarker + 9)?.let { return Span(index, it, "pem-private-key-block") }
        }
        var end = beginEnd
        var cursor = beginEnd
        while (cursor < text.length) {
            val lineStart = skipLineBreak(text, cursor)
            if (lineStart == cursor) break
            cursor = lineStart
            while (cursor < text.length && isBase64(text[cursor])) cursor++
            if (cursor - lineStart < 32) break
            end = cursor
        }
        return Span(index, end, "pem-private-key-header")
    }

    /** Line breaks and indentation, also the escaped form inside a JSON or .env string. */
    private fun skipLineBreak(text: CharSequence, start: Int): Int {
        var p = start
        while (p < text.length) {
            p += when {
                text[p] == '\r' || text[p] == '\n' || text[p] == ' ' || text[p] == '\t' -> 1
                text[p] == '\\' && p + 1 < text.length && (text[p + 1] == 'n' || text[p + 1] == 'r') -> 2
                else -> return p
            }
        }
        return p
    }

    /** The end of `[WORD ]{0,3}PRIVATE KEY[ BLOCK]-----` at [start]. */
    private fun pemLabelEnd(text: CharSequence, start: Int): Int? {
        var p = start
        repeat(4) { count ->
            if (text.regionMatches(p, "PRIVATE KEY", 0, 11, false)) {
                p += 11
                if (text.regionMatches(p, " BLOCK", 0, 6, false)) p += 6
                return if (text.regionMatches(p, "-----", 0, 5, false)) p + 5 else null
            }
            if (count == 3) return null
            val wordStart = p
            while (p < text.length && p - wordStart <= 16 && text[p].isAsciiUppercaseOrDigit()) p++
            if (p == wordStart || p - wordStart > 16 || p >= text.length || text[p] != ' ') return null
            p++
        }
        return null
    }

    /** Three parts, or five for an encrypted token. At most five parts are read, so a long chain of dots stays cheap. */
    private fun jwtAt(text: CharSequence, index: Int, boundary: Boolean): Span? {
        if (!text.regionMatches(index, "eyJ", 0, 3, false) || (boundary && !hasBoundary(text, index, Boundary.UNDERSCORE_HYPHEN))) return null
        val ends = IntArray(5)
        val lengths = IntArray(5)
        var parts = 0
        var start = index + 3
        while (parts < 5) {
            ends[parts] = consume(text, start, Alphabet.ALNUM_UNDERSCORE_HYPHEN)
            lengths[parts] = ends[parts] - start
            parts++
            if (ends[parts - 1] >= text.length || text[ends[parts - 1]] != '.') break
            start = ends[parts - 1] + 1
        }
        if (lengths[0] < 5) return null
        if (parts == 5 && lengths[2] >= 1 && lengths[4] >= 2) return Span(index, ends[4], "jwt")
        return if (parts >= 3 && lengths[1] >= 5 && lengths[2] >= 5) Span(index, ends[2], "jwt") else null
    }

    /** An optional short part, then at least 20 characters, then any further parts. */
    private fun googleOAuthEnd(text: CharSequence, start: Int): Int? {
        var end = consume(text, start, Alphabet.ALNUM_UNDERSCORE_HYPHEN)
        if (end - start in 1..8 && end < text.length && text[end] == '.') {
            val main = end + 1
            end = consume(text, main, Alphabet.ALNUM_UNDERSCORE_HYPHEN)
            if (end - main < 20) return null
        } else if (end - start < 20) {
            return null
        }
        return consumeSegments(text, end)
    }

    /** Further `.part` pieces. A full stop at the end of a sentence is not one. */
    private fun consumeSegments(text: CharSequence, start: Int): Int {
        var end = start
        while (end < text.length && text[end] == '.') {
            val next = consume(text, end + 1, Alphabet.ALNUM_UNDERSCORE_HYPHEN)
            if (next == end + 1) break
            end = next
        }
        return end
    }

    private fun inferredName(text: CharSequence, span: Span, assignment: Assignment?): String {
        val assigned = assignedName(text, span, assignment)
        if (assigned != null && isValidSecretName(assigned, text.subSequence(span.start, span.end))) return assigned
        return when (span.ruleId) {
            "openai-style-key" -> when {
                text.regionMatches(span.start, "sk-ant-", 0, 7, false) -> "ANTHROPIC_API_KEY"
                text.regionMatches(span.start, "sk-or-", 0, 6, false) -> "OPENROUTER_API_KEY"
                else -> "OPENAI_API_KEY"
            }
            "google-oauth-token" -> "GOOGLE_OAUTH_TOKEN"
            "slack-token" -> "SLACK_TOKEN"
            "goat-share-token" -> "GOAT_SHARE_TOKEN"
            "pem-private-key-block", "pem-private-key-header" -> "PRIVATE_KEY"
            "jwt" -> "JWT_TOKEN"
            "bearer-auth" -> "API_TOKEN"
            else -> simpleRules.firstOrNull { it.id == span.ruleId }?.fallbackName ?: "SECRET_TOKEN"
        }
    }

    /** The name only counts for the value that starts right after it, never for a second key further along the line. */
    private fun assignedName(text: CharSequence, span: Span, assignment: Assignment?): String? {
        if (assignment == null || span.start < assignment.valueStart) return null
        val between = text.subSequence(assignment.valueStart, span.start).trim()
        return assignment.name.takeIf { between.isEmpty() || between.toString().equals("Bearer", ignoreCase = true) }
    }

    private fun parseAssignment(text: CharSequence, lineStart: Int): Assignment? {
        var p = lineStart
        while (p < text.length && (text[p] == ' ' || text[p] == '\t')) p++
        if (text.regionMatches(p, "export", 0, 6, false) && p + 6 < text.length && (text[p + 6] == ' ' || text[p + 6] == '\t')) {
            p += 6
            while (p < text.length && (text[p] == ' ' || text[p] == '\t')) p++
        }
        if (p >= text.length || !isNameStart(text[p])) return null
        val start = p
        while (p < text.length && isNamePart(text[p])) p++
        val name = text.subSequence(start, p).toString()
        while (p < text.length && (text[p] == ' ' || text[p] == '\t')) p++
        if (p >= text.length || text[p] != '=') return null
        p++
        while (p < text.length && (text[p] == ' ' || text[p] == '\t')) p++
        if (p < text.length && (text[p] == '\'' || text[p] == '"')) p++
        return Assignment(name, p)
    }

    private fun containsKeyShape(name: String): Boolean {
        for (i in name.indices) {
            if (matchSpecific(name, i, false) != null || pemAt(name, i) != null) return true
            if (name.regionMatches(i, "Bearer ", 0, 7, true)) return true
        }
        return false
    }

    private fun isPublicName(name: String): Boolean = publicPrefixes.any { name.startsWith(it, ignoreCase = true) }

    private fun knownPrefix(value: String): String {
        val prefixes = arrayOf("github_pat_", "goat_mcp_", "lin_api_", "sk_live_", "rk_live_", "sk-ant-", "sk-or-", "pypi-", "pplx-", "xai-", "ghp_", "AIza", "ya29.", "g2s1.", "AKIA", "ASIA", "hf_", "npm_", "gsk_", "eyJ", "sk-")
        return prefixes.firstOrNull { value.startsWith(it) } ?: ""
    }

    private fun slackPrefixLength(text: CharSequence, index: Int): Int {
        if (text.regionMatches(index, "xoxe.xox", 0, 8, false) && index + 9 < text.length && text[index + 8] in "abceprs" && text[index + 9] == '-') return 10
        if (text.regionMatches(index, "xox", 0, 3, false) && index + 3 < text.length && text[index + 3] in "abceprs" && index + 4 < text.length && text[index + 4] == '-') return 5
        return 0
    }

    private fun consumeBearer(text: CharSequence, start: Int): Int {
        var end = start
        while (end < text.length && isBearerChar(text[end])) end++
        while (end < text.length && text[end] == '=') end++
        return end
    }

    private fun consume(text: CharSequence, start: Int, alphabet: Alphabet): Int {
        var end = start
        while (end < text.length && when (alphabet) {
            Alphabet.ALNUM -> text[end].isAsciiLetterOrDigit()
            Alphabet.UPPER_ALNUM -> text[end].isAsciiUppercaseOrDigit()
            Alphabet.ALNUM_UNDERSCORE -> text[end].isAsciiLetterOrDigit() || text[end] == '_'
            Alphabet.ALNUM_UNDERSCORE_HYPHEN -> text[end].isAsciiLetterOrDigit() || text[end] == '_' || text[end] == '-'
        }) end++
        return end
    }

    private fun hasBoundary(text: CharSequence, index: Int, boundary: Boundary): Boolean {
        if (index == 0) return true
        val ch = text[index - 1]
        return when (boundary) {
            Boundary.ALNUM -> !ch.isAsciiLetterOrDigit()
            Boundary.UNDERSCORE -> !ch.isAsciiLetterOrDigit() && ch != '_'
            Boundary.UNDERSCORE_HYPHEN -> !ch.isAsciiLetterOrDigit() && ch != '_' && ch != '-'
        }
    }

    private fun isBase64(ch: Char): Boolean = ch.isAsciiLetterOrDigit() || ch == '+' || ch == '/' || ch == '='
    private fun isTokenChar(ch: Char): Boolean = ch.isAsciiLetterOrDigit() || ch == '_' || ch == '-' || ch == '.'
    private fun isBearerChar(ch: Char): Boolean = isTokenChar(ch) || ch == '~' || ch == '+' || ch == '/'
    private fun isNameStart(ch: Char): Boolean = ch == '_' || ch in 'A'..'Z' || ch in 'a'..'z'
    private fun isNamePart(ch: Char): Boolean = isNameStart(ch) || ch in '0'..'9'
    private fun Char.isAsciiLetterOrDigit(): Boolean = this in 'A'..'Z' || this in 'a'..'z' || this in '0'..'9'
    private fun Char.isAsciiUppercaseOrDigit(): Boolean = this in 'A'..'Z' || this in '0'..'9'
}
