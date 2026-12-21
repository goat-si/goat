package si.goat.mobile.features.threads.detail

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.threads.DiffPayload
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ToolCallStatus
import java.io.ByteArrayOutputStream
import java.util.Locale

/**
 * Maximum diff lines rendered inline in the transcript before capping with a truncation footer.
 * Mirrors RN `INLINE_DIFF_MAX_LINES` (`packages/goat2-client/src/work-log/fileChangeDiff.ts:13`).
 */
const val INLINE_DIFF_MAX_LINES: Int = 400

/**
 * Render state for an expanded `file_change` work-log row (RN `FileChangeInlineDiff.tsx`).
 */
sealed interface FileChangeInlineDiffState {
    data object Loading : FileChangeInlineDiffState

    data class Loaded(
        val patch: String,
        val displayPath: String,
        val totalLines: Int,
        val truncated: Boolean,
        val renderedLines: List<String>,
    ) : FileChangeInlineDiffState

    data class Empty(val note: String) : FileChangeInlineDiffState

    data class Error(val message: String) : FileChangeInlineDiffState
}

/**
 * Parses `file_change` turn items from wire JSON while preserving `patchOmitted`, `patch`,
 * `diffStr`, `changes[].diff`, `changes[].path`, `additions`, `deletions`, and `status`.
 */
internal object FileChangeTurnItemParser {
    fun parseFileChangeItem(
        item: JSONObject,
        id: String,
        timestampLabel: String,
        runId: String?,
        tsMs: Long?,
    ): ThreadFeedItem {
        val rawFileName = item.optNonNullString("fileName").trim()
            .ifEmpty { item.optNonNullString("file_name").trim() }
        val changesArr = item.optJSONArray("changes")
        val changedPaths = extractChangePaths(changesArr, rawFileName)
        val changesDiff = extractChangesDiff(changesArr)
        val resolvedFileName = rawFileName.ifEmpty { changedPaths.firstOrNull().orEmpty() }.ifEmpty { "file" }

        val additions = item.optNullableInt("additions")
        val deletions = item.optNullableInt("deletions")
        val hasLineCounts = additions != null || deletions != null

        val patchOmitted = item.optBoolean("patchOmitted", false) ||
            item.optBoolean("patch_omitted", false)

        val status = when (item.optNonNullString("status").trim().lowercase(Locale.ROOT)) {
            "failed", "error" -> ToolCallStatus.FAILED
            "running", "pending", "in_progress" -> ToolCallStatus.RUNNING
            else -> ToolCallStatus.SUCCEEDED
        }

        val rawPatch = nonEmptyPatch(item.optNonNullString("patch"))
        val rawDiffStr = nonEmptyPatch(item.optNonNullString("diffStr"))
            ?: nonEmptyPatch(item.optNonNullString("diff_str"))
        val rawChangesDiff = nonEmptyPatch(changesDiff)

        // RN `thread-work-log.tsx:1171`: a failed edit keeps its text detail (`diffStr` holds the provider error).
        if (status == ToolCallStatus.FAILED) {
            val errorDetail = rawDiffStr ?: rawPatch ?: ""
            return ThreadFeedItem(
                id = id,
                kind = ThreadMessageKind.DIFF,
                authorLabel = resolvedFileName,
                body = errorDetail,
                timestampLabel = timestampLabel,
                diff = DiffPayload(
                    filePath = resolvedFileName,
                    additions = additions ?: 0,
                    deletions = deletions ?: 0,
                    hunkLines = emptyList(),
                    patch = null,
                    patchOmitted = false,
                    changedPaths = changedPaths,
                    status = ToolCallStatus.FAILED,
                    hasLineCounts = hasLineCounts,
                ),
                runId = runId,
                createdAtEpochMs = tsMs,
            )
        }

        // RN `FileChangeInlineDiff.tsx:66-70`: when `patchOmitted == true`, ignore inline `diffStr`
        // so expansion fetches the authoritative full patch via `get_turn_item`.
        val inlinePatch = rawPatch ?: if (!patchOmitted) (rawDiffStr ?: rawChangesDiff) else null
        val normalizedInlinePatch = inlinePatch?.let(::normalizeLineEndings)
        val hunkLines = normalizedInlinePatch?.let { stripTrailingNewlines(it).split("\n") }.orEmpty()

        return ThreadFeedItem(
            id = id,
            kind = ThreadMessageKind.DIFF,
            authorLabel = resolvedFileName,
            body = normalizedInlinePatch.orEmpty(),
            timestampLabel = timestampLabel,
            diff = DiffPayload(
                filePath = resolvedFileName,
                additions = additions ?: 0,
                deletions = deletions ?: 0,
                hunkLines = hunkLines,
                patch = normalizedInlinePatch,
                patchOmitted = patchOmitted && normalizedInlinePatch == null,
                changedPaths = changedPaths,
                status = status,
                hasLineCounts = hasLineCounts,
            ),
            runId = runId,
            createdAtEpochMs = tsMs,
        )
    }

    internal fun extractChangePaths(changes: JSONArray?, fallbackFileName: String): List<String> {
        val paths = LinkedHashSet<String>()
        if (changes != null) {
            for (i in 0 until changes.length()) {
                val obj = changes.optJSONObject(i) ?: continue
                val path = obj.optNonNullString("path").trim()
                if (path.isNotEmpty()) paths.add(path)
            }
        }
        if (paths.isEmpty() && fallbackFileName.isNotBlank()) {
            paths.add(fallbackFileName.trim())
        }
        return paths.toList()
    }

    internal fun extractChangesDiff(
        changes: JSONArray?,
        targetPaths: List<String> = emptyList(),
    ): String? {
        if (changes == null || changes.length() == 0) return null
        val normalizedTargets = targetPaths.map(::normalizeDiffPath).filter { it.isNotEmpty() }
        val matched = ArrayList<String>()
        val all = ArrayList<String>()
        for (i in 0 until changes.length()) {
            val obj = changes.optJSONObject(i) ?: continue
            val diff = nonEmptyPatch(obj.optNonNullString("diff")) ?: continue
            val cleaned = stripTrailingNewlines(diff)
            all.add(cleaned)
            if (normalizedTargets.isNotEmpty()) {
                val path = normalizeDiffPath(obj.optNonNullString("path"))
                if (path.isNotEmpty() && normalizedTargets.any { target ->
                        target == path || target.endsWith("/$path") || path.endsWith("/$target")
                    }
                ) {
                    matched.add(cleaned)
                }
            }
        }
        val chosen = if (matched.isNotEmpty()) matched else all
        return if (chosen.isEmpty()) null else chosen.joinToString("\n")
    }
}

/**
 * Pure unified-diff extractor matching RN `packages/client-runtime/src/work-log/fileChangeDiff.ts`
 * (`extractFilePatch`) and `packages/goat2-client/src/work-log/fileChangeDiff.ts` (`findPatchFile`,
 * `INLINE_DIFF_MAX_LINES`, `inlineDiffLineCount`).
 */
internal object FileChangeInlineDiffExtractor {
    private val GIT_SECTION_SPLIT = Regex("(?m)^(?=diff --git )")
    private val DRIVE_PREFIX = Regex("^[a-z]:(?:/|$)")
    private val ABSOLUTE_DRIVE = Regex("^[A-Za-z]:/")

    internal data class ParsedPatchSection(
        val name: String?,
        val prevName: String?,
        val rawSection: String,
    ) {
        val resolvedPath: String get() = name ?: prevName ?: ""
        val resolvedPreviousPath: String get() = prevName ?: name ?: ""
    }

    /**
     * Unwraps the `file_change` turn item JSON from any host `get_turn_item` reply shape:
     * `{ "turnItem": { ... } }`, `{ "value": { "turnItem": { ... } } }`, `{ "item": { ... } }`,
     * nested `{ "body": { ... } }`, or a direct item object.
     */
    fun unwrapTurnItemJson(root: JSONObject): JSONObject {
        val outer = root.optJSONObject("turnItem")
            ?: root.optJSONObject("turn_item")
            ?: root.optJSONObject("value")?.let { value ->
                value.optJSONObject("turnItem")
                    ?: value.optJSONObject("turn_item")
                    ?: value.optJSONObject("item")
            }
            ?: root.optJSONObject("item")
            ?: root
        val body = outer.optJSONObject("body")
        return if (body != null && (body.has("patch") || body.has("diffStr") || body.has("diff_str") || body.has("changes") || body.has("fileName"))) {
            body
        } else {
            outer
        }
    }

    /**
     * Extracts a unified diff string and target paths from a `get_turn_item` JSON response.
     * Priority matches RN `FileChangeInlineDiff.tsx:74-78` plus `changes[].diff` support:
     * `patch` -> `diffStr`/`diff_str` -> `changes[].diff`.
     */
    fun extractRawPatchFromTurnItemResponse(
        root: JSONObject,
        fallbackTargetPaths: List<String> = emptyList(),
    ): Pair<String?, List<String>> {
        val item = unwrapTurnItemJson(root)
        val fileName = item.optNonNullString("fileName").trim()
            .ifEmpty { item.optNonNullString("file_name").trim() }
        val changes = item.optJSONArray("changes")
        val itemTargets = FileChangeTurnItemParser.extractChangePaths(changes, fileName)
        val effectiveTargets = if (fallbackTargetPaths.isNotEmpty()) fallbackTargetPaths else itemTargets

        val patch = nonEmptyPatch(item.optNonNullString("patch"))
            ?: nonEmptyPatch(item.optNonNullString("diffStr"))
            ?: nonEmptyPatch(item.optNonNullString("diff_str"))
            ?: nonEmptyPatch(FileChangeTurnItemParser.extractChangesDiff(changes, effectiveTargets))

        return patch to effectiveTargets
    }

    /**
     * Extracts matching one-file git diff section(s) for [targetPaths] from a multi-file git patch,
     * preserving trailing blank context lines (`" "` at hunk end) and decoding git-quoted paths.
     */
    fun extractFilePatch(
        patch: String,
        targetPaths: List<String> = emptyList(),
        workspaceRoot: String? = null,
    ): String {
        if (patch.isBlank()) return ""
        val normalized = normalizeLineEndings(patch)
        val sections = parseGitSections(normalized)
        if (sections.isEmpty()) {
            return stripTrailingNewlines(normalized)
        }
        val cleanTargets = targetPaths.map { it.trim() }.filter { it.isNotEmpty() }.distinct()
        if (cleanTargets.isEmpty()) {
            return sections.joinToString("\n") { it.rawSection }
        }
        val matched = LinkedHashSet<ParsedPatchSection>()
        for (target in cleanTargets) {
            findPatchSection(sections, target, workspaceRoot)?.let { matched.add(it) }
        }
        // RN `FileChangeInlineDiff.tsx:107`: an edit's own patch holds only its files, so show
        // them even if a provider reported the path oddly.
        val selected = if (matched.isNotEmpty()) matched.toList() else sections
        return selected.joinToString("\n") { it.rawSection }
    }

    /**
     * Counts diff lines in a patch for the [INLINE_DIFF_MAX_LINES] guard.
     */
    fun inlineDiffLineCount(patch: String): Int {
        if (patch.isBlank()) return 0
        val lines = stripTrailingNewlines(patch).split("\n")
        var hunkLines = 0
        var inHunk = false
        for (line in lines) {
            when {
                line.startsWith("diff --git ") -> inHunk = false
                line.startsWith("@@ ") -> inHunk = true
                inHunk && (line.startsWith("+") || line.startsWith("-") || line.startsWith(" ") || line.isEmpty()) ->
                    hunkLines += 1
            }
        }
        return if (hunkLines > 0) hunkLines else lines.size
    }

    fun buildLoadedState(
        rawPatch: String,
        targetPaths: List<String> = emptyList(),
        fallbackDisplayPath: String = "file",
        workspaceRoot: String? = null,
        maxLines: Int = INLINE_DIFF_MAX_LINES,
    ): FileChangeInlineDiffState {
        val extracted = extractFilePatch(rawPatch, targetPaths, workspaceRoot)
        if (extracted.isBlank()) {
            return FileChangeInlineDiffState.Empty("No line changes.")
        }
        val allLines = extracted.split("\n")
        val cap = maxLines.coerceAtLeast(1)
        val truncated = allLines.size > cap
        val rendered = if (truncated) allLines.take(cap) else allLines
        val rawPath = targetPaths.firstOrNull { it.isNotBlank() } ?: fallbackDisplayPath.ifBlank { "file" }
        val displayPath = workspaceRelativePath(rawPath, workspaceRoot)
        return FileChangeInlineDiffState.Loaded(
            patch = extracted,
            displayPath = displayPath,
            totalLines = allLines.size,
            truncated = truncated,
            renderedLines = rendered,
        )
    }

    fun extractFromTurnItemResponse(
        root: JSONObject,
        targetPaths: List<String> = emptyList(),
        fallbackDisplayPath: String = "file",
        workspaceRoot: String? = null,
        maxLines: Int = INLINE_DIFF_MAX_LINES,
    ): FileChangeInlineDiffState {
        val (rawPatch, effectiveTargets) = extractRawPatchFromTurnItemResponse(root, targetPaths)
        if (rawPatch.isNullOrBlank()) {
            return FileChangeInlineDiffState.Empty("Diff unavailable for this edit.")
        }
        return buildLoadedState(
            rawPatch = rawPatch,
            targetPaths = effectiveTargets,
            fallbackDisplayPath = fallbackDisplayPath,
            workspaceRoot = workspaceRoot,
            maxLines = maxLines,
        )
    }

    internal fun parseGitSections(patch: String): List<ParsedPatchSection> {
        val parts = GIT_SECTION_SPLIT.split(patch)
        val out = ArrayList<ParsedPatchSection>()
        for (section in parts) {
            if (!section.startsWith("diff --git ")) continue
            val cleaned = stripTrailingNewlines(section)
            val lines = cleaned.split("\n")
            var prevName: String? = null
            var nextName: String? = null
            var headerPair: Pair<String?, String?>? = null
            for (line in lines) {
                if (line.startsWith("@@ ")) break
                when {
                    line.startsWith("diff --git ") -> headerPair = parseDiffGitHeaderPaths(line)
                    line.startsWith("rename from ") -> prevName = unquoteGitPath(line.removePrefix("rename from ").trim())
                    line.startsWith("rename to ") -> nextName = unquoteGitPath(line.removePrefix("rename to ").trim())
                    line.startsWith("--- ") -> {
                        val parsed = parseHeaderMarkerPath(line.removePrefix("--- "))
                        if (parsed != null) prevName = parsed
                    }
                    line.startsWith("+++ ") -> {
                        val parsed = parseHeaderMarkerPath(line.removePrefix("+++ "))
                        if (parsed != null) nextName = parsed
                    }
                }
            }
            if (prevName == null) prevName = headerPair?.first
            if (nextName == null) nextName = headerPair?.second
            out.add(ParsedPatchSection(name = nextName, prevName = prevName, rawSection = cleaned))
        }
        return out
    }

    internal fun findPatchSection(
        sections: List<ParsedPatchSection>,
        targetPath: String,
        workspaceRoot: String? = null,
    ): ParsedPatchSection? {
        val target = normalizeDiffPath(targetPath)
        if (target.isEmpty()) return null
        val root = workspaceRoot?.takeIf { it.isNotBlank() }?.let(::normalizeDiffPath)
        val relative = when {
            root != null && workspacePrefixKey(target).startsWith("${workspacePrefixKey(root)}/") ->
                target.substring(root.length + 1)
            isAbsoluteDiffPath(target) -> null
            else -> target
        }
        fun matches(candidate: String): Boolean =
            candidate.isNotEmpty() && if (relative != null) {
                candidate == relative || candidate.endsWith("/$relative")
            } else {
                target == candidate || target.endsWith("/$candidate")
            }

        var best: ParsedPatchSection? = null
        var bestScore = Int.MIN_VALUE
        for (section in sections) {
            val candidates = listOf(section.resolvedPath, section.resolvedPreviousPath).distinct()
            for (raw in candidates) {
                val candidate = normalizeDiffPath(raw)
                val score = if (relative != null) -candidate.length else candidate.length
                if ((best == null || score > bestScore) && matches(candidate)) {
                    best = section
                    bestScore = score
                }
            }
        }
        return best
    }

    private fun workspacePrefixKey(path: String): String =
        DRIVE_PREFIX.replace(path) { it.value.uppercase(Locale.ROOT) }

    private fun isAbsoluteDiffPath(path: String): Boolean =
        path.startsWith("/") || ABSOLUTE_DRIVE.containsMatchIn(path)

    private fun workspaceRelativePath(path: String, workspaceRoot: String?): String {
        val normalized = normalizeDiffPath(path)
        val root = workspaceRoot?.takeIf { it.isNotBlank() }?.let(::normalizeDiffPath) ?: return path
        return if (workspacePrefixKey(normalized).startsWith("${workspacePrefixKey(root)}/")) {
            normalized.substring(root.length + 1)
        } else {
            path
        }
    }

    private fun parseHeaderMarkerPath(raw: String): String? {
        val trimmed = raw.trim()
        if (trimmed == "/dev/null" || trimmed.isEmpty()) return null
        val withoutTab = if (trimmed.startsWith("\"")) {
            val endQuote = findClosingQuote(trimmed)
            if (endQuote > 0) trimmed.substring(0, endQuote + 1) else trimmed
        } else {
            trimmed.substringBefore('\t').trim()
        }
        val decoded = unquoteGitPath(withoutTab)
        if (decoded == "/dev/null" || decoded.isEmpty()) return null
        return stripGitPrefix(decoded)
    }

    private fun parseDiffGitHeaderPaths(line: String): Pair<String?, String?> {
        val rest = line.removePrefix("diff --git ").trim()
        if (rest.isEmpty()) return null to null
        val tokens = splitGitHeaderTokens(rest)
        if (tokens.size < 2) return null to null
        val prev = stripGitPrefix(unquoteGitPath(tokens[0])).takeUnless { it == "/dev/null" || it.isEmpty() }
        val next = stripGitPrefix(unquoteGitPath(tokens[1])).takeUnless { it == "/dev/null" || it.isEmpty() }
        return prev to next
    }

    private fun splitGitHeaderTokens(raw: String): List<String> {
        val tokens = ArrayList<String>(2)
        var i = 0
        while (i < raw.length && tokens.size < 2) {
            while (i < raw.length && raw[i] == ' ') i++
            if (i >= raw.length) break
            if (raw[i] == '"') {
                val end = findClosingQuote(raw, i)
                if (end > i) {
                    tokens.add(raw.substring(i, end + 1))
                    i = end + 1
                } else {
                    tokens.add(raw.substring(i))
                    break
                }
            } else {
                val start = i
                while (i < raw.length && raw[i] != ' ') i++
                tokens.add(raw.substring(start, i))
            }
        }
        return tokens
    }

    private fun findClosingQuote(text: String, startIndex: Int = 0): Int {
        var i = startIndex + 1
        while (i < text.length) {
            if (text[i] == '\\') {
                i += 2
                continue
            }
            if (text[i] == '"') return i
            i++
        }
        return -1
    }

    private fun stripGitPrefix(path: String): String = when {
        path.startsWith("a/") || path.startsWith("b/") -> path.substring(2)
        else -> path
    }

    /**
     * Decodes git C-style quoted paths (`"a/foo\tbar.kt"`, `"a/\355\225\234.kt"`).
     */
    internal fun unquoteGitPath(raw: String): String {
        if (raw.length < 2 || raw.first() != '"' || raw.last() != '"') return raw
        val inner = raw.substring(1, raw.length - 1)
        val bytes = ByteArrayOutputStream(inner.length)
        var i = 0
        while (i < inner.length) {
            val ch = inner[i]
            if (ch == '\\' && i + 1 < inner.length) {
                val next = inner[i + 1]
                when {
                    next in '0'..'7' -> {
                        var octal = 0
                        var count = 0
                        var j = i + 1
                        while (j < inner.length && count < 3 && inner[j] in '0'..'7') {
                            octal = (octal shl 3) or (inner[j] - '0')
                            j++
                            count++
                        }
                        bytes.write(octal and 0xFF)
                        i = j
                    }
                    next == 'n' -> { bytes.write('\n'.code); i += 2 }
                    next == 'r' -> { bytes.write('\r'.code); i += 2 }
                    next == 't' -> { bytes.write('\t'.code); i += 2 }
                    next == '\\' -> { bytes.write('\\'.code); i += 2 }
                    next == '"' -> { bytes.write('"'.code); i += 2 }
                    else -> { bytes.write(next.toString().toByteArray(Charsets.UTF_8)); i += 2 }
                }
            } else {
                bytes.write(ch.toString().toByteArray(Charsets.UTF_8))
                i++
            }
        }
        return bytes.toString(Charsets.UTF_8.name())
    }
}

/**
 * Bounded LRU in-memory cache of fetched `file_change` diffs keyed by wire `itemId`.
 */
internal class FileChangeInlineDiffCache(
    private val maxEntries: Int = 128,
) {
    private val lock = Any()
    private val entries = object : LinkedHashMap<String, FileChangeInlineDiffState>(16, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, FileChangeInlineDiffState>?): Boolean =
            size > maxEntries
    }

    fun get(itemId: String): FileChangeInlineDiffState? = synchronized(lock) { entries[itemId] }

    fun put(itemId: String, state: FileChangeInlineDiffState) {
        if (itemId.isBlank()) return
        if (state is FileChangeInlineDiffState.Loaded || state is FileChangeInlineDiffState.Empty) {
            synchronized(lock) { entries[itemId] = state }
        }
    }

    fun remove(itemId: String) {
        synchronized(lock) { entries.remove(itemId) }
    }

    fun size(): Int = synchronized(lock) { entries.size }
}

private fun nonEmptyPatch(value: String?): String? =
    value?.takeIf { it.isNotBlank() }

private fun normalizeLineEndings(text: String): String =
    if ('\r' in text) text.replace("\r\n", "\n").replace('\r', '\n') else text

private fun stripTrailingNewlines(text: String): String {
    var end = text.length
    while (end > 0 && (text[end - 1] == '\n' || text[end - 1] == '\r')) {
        end--
    }
    return if (end == text.length) text else text.substring(0, end)
}

private fun normalizeDiffPath(path: String): String =
    path.replace('\\', '/')
        .replace(Regex("^\\./+"), "")
        .trimEnd('/')

private fun JSONObject.optNonNullString(key: String): String =
    if (isNull(key)) "" else optString(key, "")

private fun JSONObject.optNullableInt(key: String): Int? =
    if (has(key) && !isNull(key)) optInt(key) else null
