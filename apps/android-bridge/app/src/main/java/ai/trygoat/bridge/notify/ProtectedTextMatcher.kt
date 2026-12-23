package ai.trygoat.bridge.notify

/**
 * Finds one time codes, card numbers and text that came from the person's vault, and replaces them before anything leaves the
 * phone. The hashes use a key that stays on the phone: a host can see that the same protected text is still there, and cannot
 * work out what it is. Vault text is remembered as hashes in memory only and forgotten when the app process ends.
 */
class ProtectedTextMatcher(private val hashes: KeyedHash) {
    constructor(key: ByteArray) : this(KeyedHash(key))

    /** Where words that announce a code were found. */
    enum class CodeWords { NONE, ELSEWHERE_ON_SCREEN, SAME_MESSAGE }

    class Scan(val text: String, val hashes: List<String>)

    private class Secret(val length: Int, val sum: Int, val hash: String)

    private val secrets = ArrayDeque<Secret>()

    @Synchronized
    fun rememberSecret(text: String) {
        if (text.length < MIN_SECRET) return
        val secret = Secret(text.length, text.sumOf { it.code }, hash(text))
        secrets.removeAll { it.hash == secret.hash }
        secrets += secret
        while (secrets.size > MAX_SECRETS) secrets.removeFirst()
    }

    /** A long text that merely mentions a code, such as a page about source code, does not count. */
    fun mentionsCode(text: CharSequence?): Boolean = text != null &&
        (CODE_WORDS.containsMatchIn(text) || (text.length <= MAX_LOOSE && LOOSE_CODE.containsMatchIn(text)))

    fun scan(raw: CharSequence, words: CodeWords = CodeWords.NONE): Scan {
        val text = raw.toString().take(MAX_SCAN)
        val inMessage = words == CodeWords.SAME_MESSAGE || mentionsCode(text)
        val ranges = ArrayList<IntRange>()
        ranges += secretRanges(text)
        DIGIT_RUN.findAll(text).forEach { match ->
            val digits = match.value.count(Char::isDigit)
            val card = digits in 13..19 && isCardNumber(match.value.filter(Char::isDigit))
            val code = digits in 4..8 && inMessage
            val alone = digits in 4..8 && words == CodeWords.ELSEWHERE_ON_SCREEN && match.value == text.trim()
            if (card || code || alone) ranges += match.range
        }
        LETTER_CODE.findAll(text).forEach { match ->
            val alone = words == CodeWords.ELSEWHERE_ON_SCREEN && match.value == text.trim()
            if (inMessage || alone) ranges += match.range
        }
        if (ranges.isEmpty()) return Scan(text, emptyList())
        val merged = merge(ranges)
        val found = merged.map { hash(text.substring(it.first, it.last + 1)) }.distinct()
        val out = StringBuilder()
        var from = 0
        for (range in merged) {
            out.append(text, from, range.first).append(MASK)
            from = range.last + 1
        }
        out.append(text, from, text.length)
        return Scan(out.toString(), found)
    }

    /** Masks the parts of one message. Apps often put the words into the title and the code into the text. */
    fun maskMessage(vararg parts: String?): List<String?> {
        val words = if (parts.any(::mentionsCode)) CodeWords.SAME_MESSAGE else CodeWords.NONE
        return parts.map { part -> part?.let { scan(it, words).text } }
    }

    @Synchronized
    private fun secretRanges(text: String): List<IntRange> = buildList {
        for (secret in secrets) {
            if (secret.length > text.length) continue
            var sum = 0
            for (index in text.indices) {
                sum += text[index].code
                if (index >= secret.length) sum -= text[index - secret.length].code
                val start = index - secret.length + 1
                if (start >= 0 && sum == secret.sum && hash(text.substring(start, index + 1)) == secret.hash) {
                    add(start..index)
                }
            }
        }
    }

    private fun merge(ranges: List<IntRange>): List<IntRange> {
        val merged = ArrayList<IntRange>()
        for (range in ranges.sortedBy { it.first }) {
            val last = merged.lastOrNull()
            if (last != null && range.first <= last.last + 1) {
                merged[merged.size - 1] = last.first..maxOf(last.last, range.last)
            } else {
                merged += range
            }
        }
        return merged
    }

    private fun hash(text: String): String = hashes.short("protected", text)

    private fun isCardNumber(digits: String): Boolean {
        var sum = 0
        digits.reversed().forEachIndexed { index, char ->
            val value = char - '0'
            sum += if (index % 2 == 0) value else (value * 2).let { if (it > 9) it - 9 else it }
        }
        return sum % 10 == 0
    }

    companion object {
        const val MASK = "\u2022\u2022\u2022\u2022"
        private const val MIN_SECRET = 4
        private const val MAX_SECRETS = 16
        private const val MAX_SCAN = 4000
        private const val MAX_LOOSE = 300
        private val DIGIT_RUN = Regex("""(?<![\d])\d(?:[ \-]?\d){3,18}(?![\d])""")
        private val LETTER_CODE = Regex("""\b(?=[A-Z0-9-]*\d)(?=[A-Z0-9-]*[A-Z])[A-Z0-9]{1,4}-?[A-Z0-9]{3,8}\b""")
        private val CODE_WORDS = Regex(
            // Korean endings follow a Latin word without a space, so only Latin letters and digits count as neighbours.
            """(?<![a-z0-9])(otp|one[- ]time|verification|passcode|2fa|security code|login code|sign[- ]in code|auth(entication)? code)(?![a-z0-9])""" +
                """|(\uC778\uC99D|\uD655\uC778|\uC2B9\uC778|\uBCF4\uC548)\s*(\uBC88\uD638|\uCF54\uB4DC)|\uC77C\uD68C\uC6A9""",
            RegexOption.IGNORE_CASE,
        )
        private val LOOSE_CODE = Regex("""(?<![a-z0-9])(code|pin)(?![a-z0-9])|\uCF54\uB4DC""", RegexOption.IGNORE_CASE)
    }
}

