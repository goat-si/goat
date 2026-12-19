package si.goat.mobile.features.agentawareness

import java.text.Normalizer
import java.util.Locale
import kotlin.math.max
import kotlin.math.min

/**
 * Mention and slash-name scoring for [ComposerTriggerMenuLogic].
 * composerTriggerParity.ts:482-736 and packages/goat2-client/src/shared/searchRanking.ts:8-148.
 */
internal object ComposerTriggerScoring {
    private val hangulChoseong = listOf(
        "ㄱ", "ㄲ", "ㄴ", "ㄷ", "ㄸ", "ㄹ", "ㅁ", "ㅂ", "ㅃ", "ㅅ",
        "ㅆ", "ㅇ", "ㅈ", "ㅉ", "ㅊ", "ㅋ", "ㅌ", "ㅍ", "ㅎ",
    )
    private val hangulChoseongSet = hangulChoseong.toSet()
    private val boundaryMarkers = listOf(" ", "-", "_", "/", ".", ":", "\\")
    private val whitespaceRun = Regex("\\s+")

    internal fun normalizeQuery(query: String, trimLeading: Regex?): String {
        val trimmed = query.trim()
        if (trimmed.isEmpty()) return ""
        val base = (if (trimLeading != null) trimmed.replace(trimLeading, "") else trimmed).lowercase(Locale.ROOT)
        if (base.isEmpty()) return ""
        return ComposerTriggerMenuLogic.foldSearchText(base).replace(whitespaceRun, " ").trim()
    }

    internal fun scoreFields(
        rawQuery: String,
        primary: String,
        aliases: List<String>,
        secondary: List<Pair<String, Double>>,
        trimLeading: Regex?,
    ): Double? {
        val normalized = normalizeQuery(rawQuery, trimLeading)
        if (normalized.isEmpty()) return 0.5
        fun scoreToken(token: String): Double? {
            var best = scoreSingle(primary, token)
            for (alias in aliases) {
                val weighted = (scoreSingle(alias, token) ?: continue) * 0.96
                if (best == null || weighted > best) best = weighted
            }
            for ((text, weight) in secondary) {
                val weighted = (scoreSingle(text, token) ?: continue) * weight
                if (best == null || weighted > best) best = weighted
            }
            return best
        }
        val tokens = normalized.split(' ').filter { it.isNotEmpty() }
        if (tokens.size <= 1) return scoreToken(normalized)
        val phrase = scoreToken(normalized)
        var sum = 0.0
        for (token in tokens) sum += scoreToken(token) ?: return null
        val average = (sum / tokens.size) * 0.94
        return if (phrase != null) max(phrase, average) else average
    }

    private fun scoreSingle(rawValue: String, token: String): Double? {
        if (rawValue.isEmpty()) return null
        val folded = ComposerTriggerMenuLogic.foldSearchText(rawValue)
        if (folded.isEmpty()) return null
        if (isHangulChoseongQuery(token)) {
            val compactQuery = token.replace(whitespaceRun, "")
            val choseong = extractHangulChoseong(rawValue).replace(whitespaceRun, "")
            return when {
                choseong == compactQuery -> 0.92
                choseong.startsWith(compactQuery) -> 0.84
                choseong.contains(compactQuery) -> 0.72
                else -> null
            }
        }
        if (folded == token) return 1.0
        if (folded.startsWith(token)) return 0.92
        val base = scoreQueryMatch(folded, token)
        var best: Double? = null
        if (base != null) {
            best = when {
                base < 4 -> 0.9
                base < 10 -> 0.82
                base < 40 -> 0.62
                else -> max(0.25, 0.5 - (base - 40) * 0.005)
            }
        }
        val acronym = extractAcronym(rawValue)
        if (acronym.length >= 2 && acronym.startsWith(token)) best = max(best ?: 0.0, 0.78)
        return best
    }

    private fun isHangulChoseongQuery(query: String): Boolean {
        val compact = query.replace(whitespaceRun, "")
        return compact.isNotEmpty() && compact.all { it.toString() in hangulChoseongSet }
    }

    private fun extractHangulChoseong(text: String): String {
        if (text.isEmpty()) return ""
        val nfc = Normalizer.normalize(text, Normalizer.Form.NFC)
        val out = StringBuilder()
        for (ch in nfc) {
            val code = ch.code
            if (code in 0xAC00..0xD7A3) out.append(hangulChoseong[(code - 0xAC00) / 588]) else out.append(ch)
        }
        return out.toString()
    }

    private fun extractAcronym(text: String): String {
        val nfc = Normalizer.normalize(text, Normalizer.Form.NFC)
        val out = StringBuilder()
        for (index in nfc.indices) {
            val ch = nfc[index]
            if (isAcronymBoundary(ch)) continue
            val prev = if (index > 0) nfc[index - 1] else ' '
            val isStart = index == 0 || isAcronymBoundary(prev) || (ch in 'A'..'Z' && prev in 'a'..'z')
            if (isStart) {
                val folded = ComposerTriggerMenuLogic.foldSearchText(ch.toString())
                if (folded.isNotEmpty()) out.append(folded[0])
            }
        }
        return out.toString()
    }

    private fun isAcronymBoundary(ch: Char): Boolean =
        ch.isWhitespace() || ch == '-' || ch == '_' || ch == '/' || ch == '.' || ch == ':' ||
            ch == '\\' || ch == '(' || ch == ')' || ch == '[' || ch == ']'

    private fun scoreQueryMatch(value: String, query: String): Int? {
        if (value.isEmpty() || query.isEmpty()) return null
        val penalty = min(64, max(0, value.length - query.length))
        if (value == query) return 0
        if (value.startsWith(query)) return 2 + penalty
        val boundary = findBoundary(value, query)
        if (boundary != null) return 4 + boundary * 2 + penalty
        val includes = value.indexOf(query)
        if (includes >= 0) return 10 + includes * 2 + penalty
        val fuzzy = scoreSubsequence(value, query) ?: return null
        return 40 + fuzzy
    }

    private fun findBoundary(value: String, query: String): Int? {
        var best: Int? = null
        for (marker in boundaryMarkers) {
            val index = value.indexOf(marker + query)
            if (index < 0) continue
            val matchIndex = index + marker.length
            if (best == null || matchIndex < best) best = matchIndex
        }
        return best
    }

    private fun scoreSubsequence(value: String, query: String): Int? {
        if (query.isEmpty()) return 0
        var queryIndex = 0
        var first = -1
        var previous = -1
        var gap = 0
        for (valueIndex in value.indices) {
            if (value[valueIndex] != query[queryIndex]) continue
            if (first == -1) first = valueIndex
            if (previous != -1) gap += valueIndex - previous - 1
            previous = valueIndex
            queryIndex += 1
            if (queryIndex == query.length) {
                val span = valueIndex - first + 1 - query.length
                return first * 2 + gap * 3 + span + min(64, value.length - query.length)
            }
        }
        return null
    }
}
