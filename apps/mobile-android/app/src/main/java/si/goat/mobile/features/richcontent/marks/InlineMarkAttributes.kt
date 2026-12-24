package si.goat.mobile.features.richcontent.marks

/**
 * The "{rank=1 tone=good}" behind a label (iOS InlineMarkAttributes.swift). [isRecognized]: they set a rank or a tone, or try to, so
 * they can only belong to a mark. [isCutOff]: the end of a live source cuts them off.
 */
internal data class InlineMarkAttributes(
    val end: Int,
    val mark: InlineMark = InlineMark(),
    val isRecognized: Boolean = false,
    val isCutOff: Boolean = false,
) {
    companion object {
        private val NAMES = listOf("rank", "tone")

        /**
         * Braces that hold prose stay in the text: more than one word without a value, or one next to other names. Such braces, and
         * braces that never close, lose only a valid rank and tone they start with.
         */
        fun read(text: CharSequence, start: Int, end: Int, isLive: Boolean): InlineMarkAttributes {
            val nothing = InlineMarkAttributes(start)
            val isSpaced = start < end && text[start] == ' '
            val brace = if (isSpaced) start + 1 else start
            if (brace >= end) return if (isLive) InlineMarkAttributes(end, isCutOff = true) else nothing
            if (text[brace] != '{') return nothing

            // All of the braces, and the valid rank and tone they start with.
            var all = nothing
            var lead = nothing
            var names = 0
            var words = 0
            var isClosed = false
            var index = brace + 1
            while (true) {
                while (index < end && isGap(text[index])) index++
                if (index >= end || isStop(text[index])) {
                    isClosed = index < end && text[index] == '}'
                    break
                }
                if (isSeparator(text[index])) {
                    index++
                    continue
                }
                val nameStart = index
                while (index < end && !isGap(text[index]) && !isStop(text[index]) && !isSeparator(text[index])) index++
                val name = text.substring(nameStart, index).lowercase()
                while (index < end && text[index] == ' ') index++
                if (index >= end || !isSeparator(text[index])) {
                    // ".class" and "#id" are attributes too.
                    if (text[nameStart] != '.' && text[nameStart] != '#') words++
                    // A word at the very end may still turn into a name.
                    if (words > 1 && index < end) break
                    continue
                }
                names++
                index++
                while (index < end && text[index] == ' ') index++
                val (value, next) = readValue(text, index, end)
                index = next
                val isValid = when (name) {
                    "rank" -> {
                        // "01" and "+1" are numbers too.
                        val rank = value.takeIf { digits -> digits.all { it in '0'..'9' || it == '+' } }?.toIntOrNull()?.takeIf { it in 1..3 }
                        all = all.copy(mark = if (rank != null) all.mark.copy(rank = rank) else all.mark, isRecognized = true)
                        rank != null
                    }
                    "tone" -> {
                        val tone = InlineMark.Tone.fromName(value)
                        all = all.copy(mark = if (tone != null) all.mark.copy(tone = tone) else all.mark, isRecognized = true)
                        tone != null
                    }
                    else -> false
                }
                if (isValid && words == 0) lead = all.copy(end = index)
            }
            if (isClosed) {
                val isTaken = if (isSpaced) all.isRecognized && words == 0 else words == 0 || names == 0 || lead.isRecognized
                if (isTaken) return all.copy(end = index + 1)
            } else if (isLive && index == end) {
                val written = text.substring(brace + 1, end).trimStart()
                if (!isSpaced || NAMES.any { it.startsWith(written) || written.startsWith(it) }) return all.copy(end = end, isCutOff = true)
            }
            return if (isSpaced) nothing else lead
        }

        /** A bare value, or one in quotes, and where to go on. A quote nothing closes is dropped. */
        private fun readValue(text: CharSequence, from: Int, end: Int): Pair<String, Int> {
            var start = from
            var next = from
            while (next < end && !isGap(text[next]) && !isStop(text[next])) next++
            var stop = next
            if (start < end && (text[start] == '"' || text[start] == '\'')) {
                val quote = text[start]
                start++
                var close = start
                while (close < end && text[close] != quote && text[close] !in "{}\n") close++
                if (close < end && text[close] == quote) {
                    stop = close
                    next = close + 1
                }
            }
            return text.substring(start, maxOf(start, stop)).trim() to next
        }

        private fun isGap(char: Char) = char == ' ' || char == '\t' || char == '\n' || char == '\r' || char == ','
        private fun isSeparator(char: Char) = char == '=' || char == ':'

        /** Braces, brackets, and the blank that stands for code, a formula or a link. */
        private fun isStop(char: Char) = char == '{' || char == '}' || char == '[' || char == ']' || char == InlineMarkScanner.BLANK
    }
}
