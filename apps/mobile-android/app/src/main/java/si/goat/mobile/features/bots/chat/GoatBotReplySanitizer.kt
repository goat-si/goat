package si.goat.mobile.features.bots.chat

import java.util.Locale
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser

/**
 * Pure Kotlin parity port of Web `botReplySanitizer.ts` and `@goat2/client` `botNotifyDedup.ts`:
 * - Suppresses settled `NO_REPLY` / `[SILENT]` / `nothing_to_do` / `no_report` / phrase placeholders
 *   (including inline backticks, whole fenced blocks, quoted/punctuated variants, and trailing leaked echoes)
 * - Strips leading `NO_REPLY` + closed internal echo before a real answer (`stripLeadingNoReplyEcho`)
 * - Strips trailing leaked `user\n<USER_REQUEST>` / `<ADDITIONAL_METADATA>` envelopes (including partial
 *   streaming tails) while leaving fenced code blocks and ordinary prose untouched
 * - Holds partial streaming silent prefixes (`couldBeSuppressedStreamingPrefix`) so raw silent markers
 *   never flash in the live bubble or trigger false `WRAPPING_UP` / `newBelow` transitions
 */
internal object GoatBotReplySanitizer {
    private const val SILENT_PREFIX = "[SILENT]"
    private const val GOAT_WAKE_PREFIX = "[GOAT "
    private const val GOAT_TOOLS_WAKE_PREFIX = "[GOAT:"
    private const val FIRST_UNIT_MAX_CHARS = 256
    private const val HOLD_MAX_BYTES = 64

    private val SILENT_EXACT_LIST = listOf("nothing_to_do", "[nothing_to_do]", "no_report", "no_reply")
    private val SILENT_EXACT = SILENT_EXACT_LIST.toSet()
    private val SILENT_EXACT_MAX_LEN = SILENT_EXACT_LIST.maxOf { it.length }

    private val NO_REPLY_PHRASE_LIST = listOf(
        "no response",
        "no reply",
        "no final message",
        "no further response",
        "no response needed",
        "no reply needed",
        "응답 없음",
        "답변 없음",
    )
    private val NO_REPLY_PHRASES = NO_REPLY_PHRASE_LIST.toSet()
    private val NO_REPLY_CORE_MAX_CODE_POINTS = NO_REPLY_PHRASE_LIST.maxOf { phrase ->
        phrase.filterNot { it.isWhitespace() }.codePointCount(0, phrase.filterNot { it.isWhitespace() }.length)
    }

    private val TURN_ECHO_ROLES = listOf("user", "assistant", "system", "model", "human", "developer")
    private val TURN_ECHO_TAGS = listOf(
        "user_request",
        "additional_metadata",
        "user_query",
        "user_input",
        "user_message",
        "user_instructions",
        "system-reminder",
        "system_reminder",
        "environment_context",
        "remote_reports",
        "conversation_summary",
        "user_prompt",
    )
    private val LEAKED_ENVELOPE_TAGS = listOf("<USER_REQUEST>", "<ADDITIONAL_METADATA>")
    private val LEAKED_CLOSE_BY_OPEN = mapOf(
        "<USER_REQUEST>" to "</USER_REQUEST>",
        "<ADDITIONAL_METADATA>" to "</ADDITIONAL_METADATA>",
    )
    private val PARTIAL_ENVELOPE_PREFIXES = listOf("user", "<USER_REQUEST>", "<ADDITIONAL_METADATA>")
    private val FENCE_OPEN_REGEX = Regex("""^ {0,3}(`{3,}|~{3,})\s*([^\s`]*)""")

    private enum class TurnEchoKind { NO, PENDING, INTERNAL }
    private sealed interface EnvelopeKind {
        data class Open(val name: String) : EnvelopeKind
        data class OpenWithText(val name: String) : EnvelopeKind
        data class Whole(val name: String) : EnvelopeKind
        data object Close : EnvelopeKind
    }

    fun sanitizeBotAssistantText(text: String, streaming: Boolean = false): String {
        val afterLeading = stripLeadingNoReplyEcho(text)
        val base = if (afterLeading == text) text else afterLeading.trimStart()
        val withoutTrailing = stripTrailingLeakedEnvelopes(base, streaming = streaming)
        return ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(withoutTrailing)
    }

    fun isSuppressedBotReply(text: String): Boolean {
        if (isBotNoReplyPlaceholder(text)) return true
        val sanitized = sanitizeBotAssistantText(text, streaming = false)
        if (sanitized != text) {
            if (sanitized.isBlank() || isBotNoReplyPlaceholder(sanitized)) return true
        }
        return false
    }

    fun couldBeSuppressedStreamingPrefix(text: String): Boolean {
        if (text.isBlank()) return true
        if (couldBeBotNoReplyPlaceholderPrefix(text)) return true
        if (isSuppressedBotReply(text)) return true
        val sanitized = sanitizeBotAssistantText(text, streaming = true)
        if (sanitized.isBlank()) return true
        return false
    }

    internal fun isBotNoReplyPlaceholder(text: String): Boolean {
        if (isWholeNoReplyPlaceholder(text)) return true
        val split = firstUnitAndRest(text) ?: return false
        return isWholeNoReplyPlaceholder(split.first) &&
            classifyTurnEchoAt(split.second, streaming = false).first == TurnEchoKind.INTERNAL
    }

    internal fun stripLeadingNoReplyEcho(text: String): String {
        val split = firstUnitAndRest(text) ?: return text
        if (!isWholeNoReplyPlaceholder(split.first)) return text
        val (kind, at) = classifyTurnEchoAt(split.second, streaming = true)
        if (kind != TurnEchoKind.NO || at == null) return text
        val restOffset = text.length - split.second.length
        return text.substring(restOffset + at)
    }

    internal fun isWholeNoReplyPlaceholder(text: String): Boolean {
        val rawTrimmed = text.trim()
        if (rawTrimmed.isEmpty()) return false
        val trimmed = unwrapWholeCodeMarker(rawTrimmed)
        if (trimmed.isEmpty()) return false
        if (isSilentMarkerText(trimmed)) return true
        val unquoted = unquoteMarker(trimmed)
        if (unquoted.length != trimmed.length && isExactSilentMarker(unquoted)) return true
        if (exceedsNoReplyCoreBudget(trimmed)) return false
        return noReplyCore(stripNoReplyWrapping(trimmed)) in NO_REPLY_PHRASES
    }

    private fun couldBeBotNoReplyPlaceholderPrefix(text: String): Boolean {
        val trimmedStart = text.trimStart()
        if (trimmedStart.isEmpty()) return true
        if (couldBeMarkerThenEchoPrefix(text)) return true
        if (utf8ByteLengthBounded(trimmedStart, HOLD_MAX_BYTES) > HOLD_MAX_BYTES) return false
        if (couldBeFencedMarkerPrefix(trimmedStart)) return true
        if (couldBeInlineBacktickMarkerPrefix(trimmedStart)) return true
        if (couldBeSilentPrefix(trimmedStart)) return true
        if (couldBeQuotedMarkerPrefix(trimmedStart)) return true
        if (couldBeNoReplyPhrasePrefix(trimmedStart)) return true
        return false
    }

    private fun couldBeMarkerThenEchoPrefix(text: String): Boolean {
        val split = firstUnitAndRest(text) ?: return false
        if (!isWholeNoReplyPlaceholder(split.first)) return false
        return classifyTurnEchoAt(split.second, streaming = true).first != TurnEchoKind.NO
    }

    private fun couldBeFencedMarkerPrefix(trimmed: String): Boolean {
        val ch = trimmed.firstOrNull() ?: return false
        if (ch != '`' && ch != '~') return false
        var openLen = 0
        while (openLen < trimmed.length && trimmed[openLen] == ch) openLen++
        if (openLen < 3) {
            return openLen == trimmed.length
        }
        val nl = trimmed.indexOf('\n', openLen)
        if (nl < 0) {
            val info = trimmed.substring(openLen).trim()
            return info.isEmpty() || info.none { it.isWhitespace() || it == '`' }
        }
        val info = trimmed.substring(openLen, nl).trim()
        if (info.isNotEmpty() && info.any { it.isWhitespace() || it == '`' }) return false
        val afterOpen = trimmed.substring(nl + 1)
        val innerNl = afterOpen.indexOf('\n')
        if (innerNl < 0) {
            val candidate = afterOpen.trimStart()
            return candidate.isEmpty() ||
                couldBeSilentPrefix(candidate) ||
                couldBeQuotedMarkerPrefix(candidate) ||
                couldBeNoReplyPhrasePrefix(candidate)
        }
        val innerLine = afterOpen.substring(0, innerNl).trim()
        if (!isWholeNoReplyPlaceholder(innerLine)) return false
        val closingLine = afterOpen.substring(innerNl + 1).trim()
        if (closingLine.isEmpty()) return true
        return closingLine.all { it == ch } && closingLine.length <= openLen + 2
    }

    private fun couldBeInlineBacktickMarkerPrefix(trimmed: String): Boolean {
        if (!trimmed.startsWith('`') || trimmed.startsWith("```")) return false
        val inner = trimmed.drop(1)
        if (inner.isEmpty()) return true
        val closeIdx = inner.indexOf('`')
        if (closeIdx >= 0) {
            val inside = inner.substring(0, closeIdx)
            val tail = inner.substring(closeIdx + 1)
            return tail.isBlank() && isWholeNoReplyPlaceholder(inside)
        }
        return !inner.contains('\n') && (
            couldBeSilentPrefix(inner) ||
                couldBeQuotedMarkerPrefix(inner) ||
                couldBeNoReplyPhrasePrefix(inner)
            )
    }

    private fun couldBeSilentPrefix(text: String): Boolean {
        val trimmed = text.trimStart()
        if (trimmed.isEmpty()) return true
        if (trimmed.length <= SILENT_PREFIX.length) {
            if (SILENT_PREFIX.startsWith(trimmed, ignoreCase = false)) return true
        } else if (trimmed.startsWith(SILENT_PREFIX) && trimmed[SILENT_PREFIX.length].isWhitespace()) {
            return true
        }
        val body = trimmed.trimEnd()
        if (!isAscii(body)) return false
        val lowerBody = body.lowercase(Locale.US)
        if (trimmed.length > body.length) {
            return lowerBody in SILENT_EXACT
        }
        return SILENT_EXACT_LIST.any { it.startsWith(lowerBody) }
    }

    private fun couldBeQuotedMarkerPrefix(text: String): Boolean {
        val body = text.trimStart()
        if (body.isEmpty() || !isMarkerQuoteChar(body[0])) return false
        var start = 0
        var end = body.length
        while (start < end && (body[start].isWhitespace() || isMarkerQuoteChar(body[start]))) start++
        while (end > start && (body[end - 1].isWhitespace() || isMarkerQuoteChar(body[end - 1]) || isMarkerClosingChar(body[end - 1]))) end--
        val inner = body.substring(start, end)
        return inner.isEmpty() || (couldBeSilentPrefix(inner) && !(inner.startsWith(SILENT_PREFIX) && inner.length > SILENT_PREFIX.length))
    }

    private fun couldBeNoReplyPhrasePrefix(text: String): Boolean {
        var idx = 0
        while (idx < text.length && isNoReplyWrappingChar(text[idx])) idx++
        val rest = text.substring(idx)
        if (rest.isEmpty()) return true
        val splitIdx = rest.indexOfFirst { isNonSepWrappingChar(it) }
        if (splitIdx >= 0) {
            val body = rest.substring(0, splitIdx)
            val tail = rest.substring(splitIdx)
            if (tail.any { !isNoReplyWrappingChar(it) }) return false
            return noReplyCore(body) in NO_REPLY_PHRASES
        }
        val coreTrimmed = noReplyCore(rest)
        if (coreTrimmed in NO_REPLY_PHRASES) return true
        val trailingSep = rest.last().let { it.isWhitespace() || it == '_' || it == '-' }
        val normalized = if (trailingSep) "$coreTrimmed " else coreTrimmed
        return NO_REPLY_PHRASE_LIST.any { it.startsWith(normalized) }
    }

    private fun stripTrailingLeakedEnvelopes(text: String, streaming: Boolean): String {
        val hasOpenOrPartial = text.contains("<USER_REQUEST>", ignoreCase = true) ||
            text.contains("<ADDITIONAL_METADATA>", ignoreCase = true) ||
            (streaming && text.contains('<'))
        if (!hasOpenOrPartial) return text
        val normalized = text.replace("\r\n", "\n").replace('\r', '\n')
        val lines = normalized.split('\n')
        var fence: String? = null
        var trailingStart: Int? = null
        var i = 0
        while (i < lines.size) {
            val line = lines[i]
            val openMatch = FENCE_OPEN_REGEX.find(line)
            if (fence != null) {
                if (openMatch != null) {
                    val marker = openMatch.groupValues[1]
                    val info = openMatch.groupValues[2]
                    if (marker[0] == fence[0] && marker.length >= fence.length && info.isEmpty()) {
                        fence = null
                    }
                }
                i++
                continue
            }
            if (openMatch != null) {
                trailingStart = null
                fence = openMatch.groupValues[1]
                i++
                continue
            }
            val trimmed = line.trim()
            if (trimmed.isEmpty()) {
                i++
                continue
            }
            if (trimmed.equals("user", ignoreCase = true)) {
                val nextLine = lines.getOrNull(i + 1)
                val nextTrimmed = nextLine?.trim().orEmpty()
                val nextOpenTag = if (nextLine != null) structuralLeakedOpenTag(nextTrimmed, strongContext = true) else null
                val nextIsPartialAtEof = nextLine != null && i + 1 == lines.lastIndex && (
                    (trailingStart != null && isPartialEnvelopeTail(nextTrimmed)) ||
                        (streaming && nextTrimmed.startsWith('<') && isPartialEnvelopeTagPrefix(nextTrimmed))
                    )
                if (nextOpenTag != null) {
                    if (trailingStart == null) trailingStart = i
                    val closeTag = LEAKED_CLOSE_BY_OPEN[nextOpenTag]
                    i += 2
                    if (closeTag != null && !nextTrimmed.endsWith(closeTag, ignoreCase = true)) {
                        while (i < lines.size) {
                            val cand = lines[i].trim()
                            i++
                            if (cand.equals(closeTag, ignoreCase = true) || cand.endsWith(closeTag, ignoreCase = true)) break
                        }
                    }
                    continue
                }
                if (nextIsPartialAtEof) {
                    if (trailingStart == null) trailingStart = i
                    i += 2
                    continue
                }
                if (trailingStart != null && i == lines.lastIndex) {
                    i++
                    continue
                }
                trailingStart = null
                i++
                continue
            }
            val openTag = structuralLeakedOpenTag(trimmed, strongContext = trailingStart != null)
            if (openTag != null) {
                if (trailingStart == null) trailingStart = i
                val closeTag = LEAKED_CLOSE_BY_OPEN[openTag]
                if (closeTag != null && trimmed.endsWith(closeTag, ignoreCase = true)) {
                    i++
                    continue
                }
                i++
                while (i < lines.size) {
                    val cand = lines[i].trim()
                    i++
                    if (closeTag != null && (cand.equals(closeTag, ignoreCase = true) || cand.endsWith(closeTag, ignoreCase = true))) break
                }
                continue
            }
            if (trailingStart != null && i == lines.lastIndex && isPartialEnvelopeTail(trimmed)) {
                i++
                continue
            }
            if (streaming && i == lines.lastIndex && trimmed.startsWith('<') && isPartialEnvelopeTagPrefix(trimmed)) {
                if (trailingStart == null) trailingStart = i
                i++
                continue
            }
            trailingStart = null
            i++
        }
        val cut = trailingStart ?: return text
        return lines.subList(0, cut).joinToString("\n").trimEnd()
    }

    private fun structuralLeakedOpenTag(trimmedLine: String, strongContext: Boolean): String? {
        for (openTag in LEAKED_ENVELOPE_TAGS) {
            if (trimmedLine.equals(openTag, ignoreCase = true)) return openTag
            val closeTag = LEAKED_CLOSE_BY_OPEN[openTag]
            if (closeTag != null &&
                trimmedLine.startsWith(openTag, ignoreCase = true) &&
                trimmedLine.endsWith(closeTag, ignoreCase = true)
            ) {
                return openTag
            }
            if (strongContext && trimmedLine.startsWith(openTag, ignoreCase = true)) return openTag
            if (trimmedLine.startsWith(openTag, ignoreCase = true) &&
                trimmedLine.substring(openTag.length).trimStart().startsWith(GOAT_WAKE_PREFIX)
            ) {
                return openTag
            }
        }
        return null
    }

    private fun isPartialEnvelopeTail(trimmedLine: String): Boolean =
        trimmedLine.isEmpty() || PARTIAL_ENVELOPE_PREFIXES.any { it.startsWith(trimmedLine, ignoreCase = true) }

    private fun isPartialEnvelopeTagPrefix(trimmedLine: String): Boolean =
        trimmedLine.length >= 2 && (
            "<USER_REQUEST>".startsWith(trimmedLine, ignoreCase = true) ||
                "<ADDITIONAL_METADATA>".startsWith(trimmedLine, ignoreCase = true) ||
                "<remote_reports>".startsWith(trimmedLine, ignoreCase = true)
            )

    private fun firstUnitAndRest(text: String): Pair<String, String>? {
        val body = text.trimStart()
        if (body.isEmpty()) return null
        val head = body.take(FIRST_UNIT_MAX_CHARS + 1)
        val ch = head[0]
        var open = 0
        if (ch == '`' || ch == '~') {
            while (open < head.length && head[open] == ch) open++
        }
        val unitEnd: Int = if (open >= 3) {
            var pos = head.indexOf('\n') + 1
            if (pos == 0) return null
            var found = -1
            while (pos < head.length) {
                val lineEnd = head.indexOf('\n', pos)
                if (lineEnd < 0) return null
                val line = head.substring(pos, lineEnd).trim()
                var close = 0
                while (close < line.length && line[close] == ch) close++
                if (close >= open && close == line.length) {
                    found = lineEnd
                    break
                }
                pos = lineEnd + 1
            }
            if (found < 0) return null
            found
        } else {
            val nl = head.indexOf('\n')
            if (nl < 0) return null
            nl
        }
        if (unitEnd > FIRST_UNIT_MAX_CHARS) return null
        return body.substring(0, unitEnd).trim() to body.substring(unitEnd + 1)
    }

    private fun classifyTurnEchoAt(rest: String, streaming: Boolean): Pair<TurnEchoKind, Int?> {
        var openBlock: String? = null
        var afterRole = false
        var internal = false
        var offset = 0
        var carried: String? = null
        var carriedAt = 0

        while (true) {
            val raw: String
            val rawAt: Int
            if (carried != null) {
                raw = carried
                rawAt = carriedAt
                carried = null
            } else {
                if (offset >= rest.length) break
                val nl = rest.indexOf('\n', offset)
                val end = if (nl < 0) rest.length else nl + 1
                raw = rest.substring(offset, end)
                rawAt = offset
                offset = end
            }
            val answerAt = if (internal) rawAt else null
            if (openBlock != null) {
                val closeEnd = findCloseTag(raw, openBlock)
                if (closeEnd >= 0) {
                    openBlock = null
                    val tail = raw.substring(closeEnd).trimStart()
                    if (tail.isNotEmpty()) {
                        carried = tail
                        carriedAt = rawAt + (raw.length - tail.length)
                    }
                }
                continue
            }
            val complete = raw.endsWith('\n')
            val line = raw.trim()
            if (line.isEmpty()) continue
            val wholeTail = wholeEnvelopeTail(raw)
            if (wholeTail != null) {
                internal = true
                afterRole = false
                carried = raw.substring(wholeTail)
                carriedAt = rawAt + wholeTail
                continue
            }
            val envelope = envelopeLine(raw)
            if (envelope is EnvelopeKind.Close) {
                return TurnEchoKind.NO to answerAt
            }
            if (envelope != null) {
                if (envelope is EnvelopeKind.Open || envelope is EnvelopeKind.OpenWithText) {
                    openBlock = when (envelope) {
                        is EnvelopeKind.Open -> envelope.name
                        is EnvelopeKind.OpenWithText -> envelope.name
                        else -> null
                    }
                }
            } else if (!isGoatWakeLine(line)) {
                if (!complete) {
                    if (streaming && mayStartEchoLine(raw, afterRole)) break
                    return TurnEchoKind.NO to answerAt
                }
                if (isTurnEchoRoleLine(line)) {
                    afterRole = true
                    continue
                }
                return TurnEchoKind.NO to answerAt
            }
            internal = true
            afterRole = false
        }
        return (if (internal) TurnEchoKind.INTERNAL else TurnEchoKind.PENDING) to null
    }

    private fun envelopeLine(text: String): EnvelopeKind? {
        val line = text.trim()
        if (line.startsWith("</")) {
            val rest = line.substring(2)
            val name = templateTagName(rest) ?: return null
            val after = rest.substring(name.length).trimStart()
            if (!after.startsWith('>')) return null
            return if (after.substring(1).isBlank()) EnvelopeKind.Close else null
        }
        if (!line.startsWith('<')) return null
        val rest = line.substring(1)
        val name = templateTagName(rest) ?: return null
        val gt = rest.indexOf('>')
        if (gt < 0) return null
        val after = rest.substring(gt + 1)
        if (after.isBlank()) return EnvelopeKind.Open(name)
        val end = findCloseTag(after, name)
        if (end >= 0) return if (after.substring(end).isBlank()) EnvelopeKind.Whole(name) else null
        if (after[0].isWhitespace() && !after.trimStart().startsWith(GOAT_WAKE_PREFIX)) return null
        return EnvelopeKind.OpenWithText(name)
    }

    private fun wholeEnvelopeTail(raw: String): Int? {
        val lead = raw.indexOfFirst { !it.isWhitespace() }
        if (lead < 0 || raw[lead] != '<') return null
        val rest = raw.substring(lead + 1)
        val name = templateTagName(rest) ?: return null
        val gt = rest.indexOf('>')
        if (gt < 0) return null
        val afterAt = lead + 1 + gt + 1
        val end = findCloseTag(raw.substring(afterAt), name)
        if (end < 0) return null
        val tail = raw.substring(afterAt + end)
        if (tail.isBlank()) return null
        return raw.length - tail.trimStart().length
    }

    private fun templateTagName(rest: String): String? {
        var end = 0
        while (end < rest.length && rest[end] != '>' && !rest[end].isWhitespace()) end++
        if (end == rest.length) return null
        val name = rest.substring(0, end)
        return if (TURN_ECHO_TAGS.any { it.equals(name, ignoreCase = true) }) name else null
    }

    private fun findCloseTag(text: String, name: String): Int {
        var from = 0
        while (true) {
            val at = text.indexOf("</", from)
            if (at < 0) return -1
            val start = at + 2
            if (start + name.length <= text.length &&
                text.regionMatches(start, name, 0, name.length, ignoreCase = true)
            ) {
                val after = text.substring(start + name.length).trimStart()
                if (after.startsWith('>')) return text.length - after.length + 1
            }
            from = start
        }
    }

    private fun mayStartEchoLine(partial: String, afterRole: Boolean): Boolean {
        if (utf8ByteLengthBounded(partial, HOLD_MAX_BYTES) > HOLD_MAX_BYTES) return false
        val body = partial.trim()
        if (body.isEmpty()) return true
        val role = (if (body.endsWith(':')) body.dropLast(1) else body).trimEnd()
        if (!afterRole && TURN_ECHO_ROLES.any { it.startsWith(role, ignoreCase = true) }) return true
        if (body.startsWith('<')) {
            val tagPart = body.drop(1).removePrefix("/")
            if (TURN_ECHO_TAGS.any { it.startsWith(tagPart, ignoreCase = true) }) return true
        }
        if (GOAT_WAKE_PREFIX.startsWith(body) ||
            GOAT_TOOLS_WAKE_PREFIX.startsWith(body) ||
            "Silent worker recap".startsWith(body, ignoreCase = true)
        ) return true
        if (!body.startsWith('<')) return false
        val name = templateTagName(body.drop(1)) ?: return false
        val after = body.substring(1 + name.length)
        val afterTag = after.drop(1).trimStart()
        return after.startsWith('>') && (GOAT_WAKE_PREFIX.startsWith(afterTag) || GOAT_TOOLS_WAKE_PREFIX.startsWith(afterTag))
    }

    private fun isTurnEchoRoleLine(line: String): Boolean {
        val body = line.trim().removeSuffix(":").trimEnd()
        return TURN_ECHO_ROLES.any { it.equals(body, ignoreCase = true) }
    }

    private fun isGoatWakeLine(line: String): Boolean {
        val trimmed = line.trimStart()
        return trimmed.startsWith(GOAT_WAKE_PREFIX) ||
            trimmed.startsWith(GOAT_TOOLS_WAKE_PREFIX) ||
            trimmed.startsWith("Silent worker recap", ignoreCase = true)
    }

    private fun unwrapWholeCodeMarker(trimmed: String): String {
        if (trimmed.length >= 6 && (trimmed.startsWith("```") || trimmed.startsWith("~~~"))) {
            val ch = trimmed[0]
            var openLen = 0
            while (openLen < trimmed.length && trimmed[openLen] == ch) openLen++
            val nl = trimmed.indexOf('\n', openLen)
            if (nl < 0) return trimmed
            val info = trimmed.substring(openLen, nl).trim()
            if (info.isNotEmpty() && info.any { it.isWhitespace() || it == '`' }) return trimmed
            var pos = nl + 1
            while (pos < trimmed.length) {
                val lineEnd = trimmed.indexOf('\n', pos).let { if (it < 0) trimmed.length else it }
                val contentEnd = if (lineEnd > pos && trimmed[lineEnd - 1] == '\r') lineEnd - 1 else lineEnd
                val lineTrimmed = trimmed.substring(pos, contentEnd).trim()
                var closeLen = 0
                while (closeLen < lineTrimmed.length && lineTrimmed[closeLen] == ch) closeLen++
                if (closeLen >= openLen && closeLen == lineTrimmed.length) {
                    val afterClose = if (lineEnd < trimmed.length) trimmed.substring(lineEnd + 1) else ""
                    if (afterClose.isBlank()) {
                        return trimmed.substring(nl + 1, pos).trim()
                    }
                    return trimmed
                }
                pos = lineEnd + 1
            }
            return trimmed
        }
        if (trimmed.length >= 3 && trimmed.startsWith('`') && trimmed.endsWith('`') && !trimmed.contains('\n')) {
            val inner = trimmed.substring(1, trimmed.length - 1)
            if (!inner.contains('`')) return inner.trim()
        }
        return trimmed
    }

    private fun isSilentMarkerText(trimmed: String): Boolean {
        if (trimmed.equals(SILENT_PREFIX, ignoreCase = false)) return true
        if (trimmed.startsWith(SILENT_PREFIX) && trimmed.length > SILENT_PREFIX.length && trimmed[SILENT_PREFIX.length].isWhitespace()) {
            return true
        }
        return trimmed.length <= SILENT_EXACT_MAX_LEN && isAscii(trimmed) && trimmed.lowercase(Locale.US) in SILENT_EXACT
    }

    private fun isExactSilentMarker(text: String): Boolean =
        text == SILENT_PREFIX ||
            (text.length <= SILENT_EXACT_MAX_LEN && isAscii(text) && text.lowercase(Locale.US) in SILENT_EXACT)

    private fun unquoteMarker(text: String): String {
        var start = 0
        var end = text.length
        while (start < end && (text[start].isWhitespace() || isMarkerQuoteChar(text[start]))) start++
        while (end > start && (text[end - 1].isWhitespace() || isMarkerQuoteChar(text[end - 1]) || isMarkerClosingChar(text[end - 1]))) end--
        return text.substring(start, end)
    }

    private fun stripNoReplyWrapping(text: String): String {
        var start = 0
        var end = text.length
        while (start < end && isNoReplyWrappingChar(text[start])) start++
        while (end > start && isNoReplyWrappingChar(text[end - 1])) end--
        return text.substring(start, end)
    }

    private fun exceedsNoReplyCoreBudget(text: String): Boolean {
        var count = 0
        var i = 0
        while (i < text.length) {
            val cp = text.codePointAt(i)
            val step = Character.charCount(cp)
            val ch = text[i]
            if (!(step == 1 && isNoReplyWrappingChar(ch))) {
                count++
                if (count > NO_REPLY_CORE_MAX_CODE_POINTS) return true
            }
            i += step
        }
        return false
    }

    private fun noReplyCore(text: String): String =
        text.replace('_', ' ').replace('-', ' ').lowercase(Locale.US).trim().split(Regex("\\s+")).filter { it.isNotEmpty() }.joinToString(" ")

    private fun isAscii(text: String): Boolean = text.all { it.code <= 0x7F }

    private fun isMarkerQuoteChar(ch: Char): Boolean =
        ch == '"' || ch == '\'' || ch == '\u201C' || ch == '\u201D' || ch == '\u2018' || ch == '\u2019' ||
            ch == '*' || ch == '_' || ch == '(' || ch == ')'
    private fun isMarkerClosingChar(ch: Char): Boolean = ch == '.' || ch == '!' || ch == '…' || ch == '。'
    private fun isNoReplyWrappingChar(ch: Char): Boolean =
        ch.isWhitespace() || ch in "()[]<>*_\"'.!…-—–。"
    private fun isNonSepWrappingChar(ch: Char): Boolean = ch in "()[]<>*.!\"'…—–。"

    private fun utf8ByteLengthBounded(text: String, limit: Int): Int {
        var bytes = 0
        var i = 0
        while (i < text.length) {
            val cp = text.codePointAt(i)
            bytes += when {
                cp <= 0x7F -> 1
                cp <= 0x7FF -> 2
                cp <= 0xFFFF -> 3
                else -> 4
            }
            if (bytes > limit) return bytes
            i += Character.charCount(cp)
        }
        return bytes
    }
}
