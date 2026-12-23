package si.goat.mobile.features.threads.detail

/**
 * Bounded cross-scroll LRU cache + zero-allocation fast-path token checks for thread detail
 * message parsing (`<remote_reports>`, `sanitizeLeakedProtocolTags`, PR watch wakes, board wakes,
 * and internal delivery classification).
 *
 * Prevents repeated regex / XML / split passes when scrolling 100+ messages at 120Hz in a
 * `LazyColumn` where recycled items drop their Composable `remember(...)` slots, and clears
 * cleanly on `ComponentCallbacks2.onTrimMemory`.
 */
internal object ThreadMessageParseCache {
    internal const val MAX_ENTRIES: Int = 512
    internal const val MAX_CACHED_CHARS: Int = 65_536

    private val NULL_SENTINEL = Any()
    private val lock = Any()

    private data class ClassifyKey(val rawText: String, val isSystemRole: Boolean)

    private val remoteReportsLru = createLru<String, Any>()
    private val sanitizeLru = createLru<String, String>()
    private val prWatchLru = createLru<String, Any>()
    private val boardWakeLru = createLru<String, Any>()
    private val classifyLru = createLru<ClassifyKey, Any>()
    private val replyLru = createLru<String, Any>()

    internal var remoteReportsParseCountForTests: Long = 0L
        private set
    internal var sanitizeParseCountForTests: Long = 0L
        private set
    internal var prWatchParseCountForTests: Long = 0L
        private set
    internal var boardWakeParseCountForTests: Long = 0L
        private set
    internal var classifyParseCountForTests: Long = 0L
        private set

    fun firstNonWhitespaceIndex(text: String): Int {
        var i = 0
        val len = text.length
        while (i < len && text[i].isWhitespace()) i++
        return i
    }

    fun startsWithTrimmed(text: String, prefix: String): Boolean {
        val start = firstNonWhitespaceIndex(text)
        return start + prefix.length <= text.length &&
            text.regionMatches(start, prefix, 0, prefix.length)
    }

    fun containsProtocolTagToken(text: String): Boolean {
        if (text.contains("remote_reports", ignoreCase = true)) return true
        if (!text.contains('<')) return false
        return text.contains("<user_request", ignoreCase = true) ||
            text.contains("</user_request", ignoreCase = true) ||
            text.contains("<additional_metadata", ignoreCase = true) ||
            text.contains("</additional_metadata", ignoreCase = true)
    }

    fun hasPrWatchPrefix(text: String): Boolean =
        hasPrWatchPrefixAt(text, firstNonWhitespaceIndex(text))

    private fun hasPrWatchPrefixAt(text: String, start: Int): Boolean {
        if (start >= text.length) return false
        return when (text[start]) {
            'U' -> text.regionMatches(start, "Update on pull request #", 0, 24) ||
                text.regionMatches(start, "Updates on ", 0, 11)
            'P' -> text.regionMatches(start, "Pull request #", 0, 14)
            'G' -> text.regionMatches(start, "GOAT stopped watching pull request #", 0, 36)
            else -> false
        }
    }

    fun hasHostEnvelopeSignal(text: String): Boolean {
        val start = firstNonWhitespaceIndex(text)
        if (start >= text.length) return false
        if (ThreadGateScriptMatcher.hasSignal(text)) return true
        return when (text[start]) {
            '[' -> true
            '<' -> text.regionMatches(start, "<remote_reports>", 0, 16)
            else -> hasPrWatchPrefixAt(text, start)
        }
    }

    fun hasDeliverySignal(rawText: String, isSystemRole: Boolean): Boolean {
        val start = firstNonWhitespaceIndex(rawText)
        if (start >= rawText.length) return false
        if (ThreadGateScriptMatcher.hasSignal(rawText)) return true
        val ch = rawText[start]
        if (ch == '[') return true
        if (ch == '<' && rawText.regionMatches(start, "<remote_reports>", 0, 16)) return true
        if (ch == 'D' && rawText.regionMatches(start, "Decision ", 0, 9)) return true
        if (isSystemRole && hasPrWatchPrefixAt(rawText, start)) return true
        if (rawText.contains("<goat_skill")) return true
        if (isSystemRole && containsProtocolTagToken(rawText)) return true
        return false
    }

    fun getOrParseRemoteReports(
        text: String,
        parse: (String) -> ThreadRemoteReportsMessage?,
    ): ThreadRemoteReportsMessage? {
        if (text.length > MAX_CACHED_CHARS) {
            synchronized(lock) { remoteReportsParseCountForTests += 1L }
            return parse(text)
        }
        synchronized(lock) {
            remoteReportsLru[text]?.let { cached ->
                return if (cached === NULL_SENTINEL) null else cached as ThreadRemoteReportsMessage
            }
        }
        val parsed = parse(text)
        synchronized(lock) {
            remoteReportsParseCountForTests += 1L
            remoteReportsLru[text] = parsed ?: NULL_SENTINEL
        }
        return parsed
    }

    fun getOrSanitizeProtocolTags(
        text: String,
        sanitize: (String) -> String,
    ): String {
        if (text.length > MAX_CACHED_CHARS) {
            synchronized(lock) { sanitizeParseCountForTests += 1L }
            return sanitize(text)
        }
        synchronized(lock) {
            sanitizeLru[text]?.let { return it }
        }
        val cleaned = sanitize(text)
        synchronized(lock) {
            sanitizeParseCountForTests += 1L
            sanitizeLru[text] = cleaned
        }
        return cleaned
    }

    fun getOrParsePrWatch(
        rawText: String,
        parse: (String) -> PrWatchWake?,
    ): PrWatchWake? {
        if (rawText.length > MAX_CACHED_CHARS) {
            synchronized(lock) { prWatchParseCountForTests += 1L }
            return parse(rawText)
        }
        synchronized(lock) {
            prWatchLru[rawText]?.let { cached ->
                return if (cached === NULL_SENTINEL) null else cached as PrWatchWake
            }
        }
        val parsed = parse(rawText)
        synchronized(lock) {
            prWatchParseCountForTests += 1L
            prWatchLru[rawText] = parsed ?: NULL_SENTINEL
        }
        return parsed
    }

    fun getOrParseBoardWake(
        rawText: String,
        parse: (String) -> ThreadBoardWake?,
    ): ThreadBoardWake? {
        if (rawText.length > MAX_CACHED_CHARS) {
            synchronized(lock) { boardWakeParseCountForTests += 1L }
            return parse(rawText)
        }
        synchronized(lock) {
            boardWakeLru[rawText]?.let { cached ->
                return if (cached === NULL_SENTINEL) null else cached as ThreadBoardWake
            }
        }
        val parsed = parse(rawText)
        synchronized(lock) {
            boardWakeParseCountForTests += 1L
            boardWakeLru[rawText] = parsed ?: NULL_SENTINEL
        }
        return parsed
    }

    fun getOrClassifyDelivery(
        rawText: String,
        isSystemRole: Boolean,
        classify: (String, Boolean) -> ThreadInternalDeliveryPresentation?,
    ): ThreadInternalDeliveryPresentation? {
        if (rawText.length > MAX_CACHED_CHARS) {
            synchronized(lock) { classifyParseCountForTests += 1L }
            return classify(rawText, isSystemRole)
        }
        val key = ClassifyKey(rawText, isSystemRole)
        synchronized(lock) {
            classifyLru[key]?.let { cached ->
                return if (cached === NULL_SENTINEL) null else cached as ThreadInternalDeliveryPresentation
            }
        }
        val parsed = classify(rawText, isSystemRole)
        synchronized(lock) {
            classifyParseCountForTests += 1L
            classifyLru[key] = parsed ?: NULL_SENTINEL
        }
        return parsed
    }

    /** What a person sees of a settled reply of a bot, or null when nothing. */
    fun getOrReadReply(text: String, read: (String) -> String?): String? {
        if (text.length > MAX_CACHED_CHARS) return read(text)
        synchronized(lock) { replyLru[text]?.let { return if (it === NULL_SENTINEL) null else it as String } }
        val shown = read(text)
        synchronized(lock) { replyLru[text] = shown ?: NULL_SENTINEL }
        return shown
    }

    fun clear() {
        synchronized(lock) {
            replyLru.clear()
            remoteReportsLru.clear()
            sanitizeLru.clear()
            prWatchLru.clear()
            boardWakeLru.clear()
            classifyLru.clear()
        }
    }

    internal fun cachedEntryCountForTests(): Int = synchronized(lock) {
        remoteReportsLru.size + sanitizeLru.size + prWatchLru.size + boardWakeLru.size + classifyLru.size + replyLru.size
    }

    internal fun clearForTests() {
        synchronized(lock) {
            replyLru.clear()
            remoteReportsLru.clear()
            sanitizeLru.clear()
            prWatchLru.clear()
            boardWakeLru.clear()
            classifyLru.clear()
            remoteReportsParseCountForTests = 0L
            sanitizeParseCountForTests = 0L
            prWatchParseCountForTests = 0L
            boardWakeParseCountForTests = 0L
            classifyParseCountForTests = 0L
        }
    }

    private fun <K, V> createLru(): LinkedHashMap<K, V> =
        object : LinkedHashMap<K, V>(64, 0.75f, true) {
            override fun removeEldestEntry(eldest: MutableMap.MutableEntry<K, V>?): Boolean =
                size > MAX_ENTRIES
        }
}
