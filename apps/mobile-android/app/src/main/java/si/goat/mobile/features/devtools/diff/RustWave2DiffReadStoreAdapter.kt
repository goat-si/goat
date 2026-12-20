package si.goat.mobile.features.devtools.diff

import java.util.TreeMap
import java.util.TreeSet
import si.goat.mobile.features.devtools.DiffFileDetail
import si.goat.mobile.features.devtools.DiffFileStatus
import si.goat.mobile.features.devtools.DiffFileSummaryItem
import si.goat.mobile.features.devtools.DiffHunkItem
import si.goat.mobile.features.devtools.DiffLineItem
import si.goat.mobile.features.devtools.DiffLineKind
import si.goat.mobile.features.devtools.DiffScope

/** Exact UniFFI mirrors for `crates/goat2-client-ffi/src/domains_mvp_ffi/diff_read.rs`. */
enum class FfiDiffScope { WORKING_TREE, STAGED, BRANCH_BASE }
enum class FfiDiffFileStatus { ADDED, MODIFIED, DELETED, RENAMED, BINARY }
enum class FfiDiffLineKind { CONTEXT, ADDITION, DELETION, NO_NEWLINE }

data class FfiDiffParseConfig(val maxTotalBytes: Long = 10L * 1024L * 1024L, val maxFileBytes: Long = 2L * 1024L * 1024L, val maxLinesPerFile: Int = 20_000)
data class FfiDiffLine(val kind: FfiDiffLineKind, val oldLine: Int?, val newLine: Int?, val content: String)
data class FfiDiffHunk(val header: String, val heading: String?, val oldStart: Int, val oldCount: Int, val newStart: Int, val newCount: Int, val lines: List<FfiDiffLine>)
data class FfiDiffFileSummary(
    val path: String, val oldPath: String?, val status: FfiDiffFileStatus, val additions: Int, val deletions: Int,
    val isBinary: Boolean, val isTruncated: Boolean, val reviewed: Boolean, val syntaxHint: String,
)
data class FfiDiffFile(val summary: FfiDiffFileSummary, val truncationReason: String?, val hunks: List<FfiDiffHunk>)
data class FfiDiffSnapshot(val scope: FfiDiffScope, val revision: Long, val totalFiles: Int, val reviewedFiles: Int, val totalAdditions: Int, val totalDeletions: Int, val files: List<FfiDiffFileSummary>)
data class FfiDiffChangeBatch(val fromRevision: Long, val revision: Long, val changes: List<FfiDiffChange>, val hasMore: Boolean)

sealed interface FfiDiffChange {
    data class ScopeLoaded(val scope: FfiDiffScope, val fileCount: Int, val totalAdditions: Int, val totalDeletions: Int) : FfiDiffChange
    data class FileReviewedChanged(val scope: FfiDiffScope, val path: String, val reviewed: Boolean) : FfiDiffChange
    data class ScopeCleared(val scope: FfiDiffScope) : FfiDiffChange
}

/** R8-safe, zero-reflection contract matching `expo.modules.goatpenrs.core.DiffReadStoreHandle`. */
interface RustDiffReadStoreBinding {
    fun loadUnifiedDiff(scope: FfiDiffScope, rawDiff: String): Result<List<FfiDiffFileSummary>>
    fun setReviewed(scope: FfiDiffScope, path: String, reviewed: Boolean): Result<Boolean>
    fun toggleReviewed(scope: FfiDiffScope, path: String): Result<Boolean>
    fun clearScope(scope: FfiDiffScope): Result<Boolean>
    fun fileTreeSummary(scope: FfiDiffScope): Result<List<FfiDiffFileSummary>>
    fun fileDiff(scope: FfiDiffScope, path: String): Result<FfiDiffFile>
    fun snapshot(scope: FfiDiffScope): Result<FfiDiffSnapshot>
    fun revision(): Result<Long>
    fun pendingChanges(): Result<Long>
    fun drainChanges(byteBudget: Long): Result<FfiDiffChangeBatch>
}

/**
 * Domain-local R8-safe adapter for Rust `DiffReadStoreHandle`.
 * // BETA7_DIRECT_UNIFFI_BIND: bind `bindingFactory` directly to `expo.modules.goatpenrs.core.DiffReadStoreHandle(config)`.
 */
class RustWave2DiffReadStoreAdapter private constructor(
    private val binding: RustDiffReadStoreBinding,
) : RustDiffReadStoreBinding by binding {

    fun toFfiScope(scope: DiffScope): FfiDiffScope? = when (scope) {
        DiffScope.WORKING_TREE -> FfiDiffScope.WORKING_TREE
        DiffScope.STAGED -> FfiDiffScope.STAGED
        DiffScope.BRANCH_BASE -> FfiDiffScope.BRANCH_BASE
        DiffScope.TURN, DiffScope.COMMIT -> null
    }

    companion object {
        // BETA7_DIRECT_UNIFFI_BIND: swap default lambda to direct `DiffReadStoreHandle` wrapper in Beta .7.
        @Volatile
        private var bindingFactory: (FfiDiffParseConfig) -> RustDiffReadStoreBinding = ::LocalDiffReadStoreBinding

        fun defaultDiffParseConfig(): FfiDiffParseConfig = FfiDiffParseConfig()
        fun create(config: FfiDiffParseConfig = defaultDiffParseConfig()): RustWave2DiffReadStoreAdapter =
            RustWave2DiffReadStoreAdapter(bindingFactory(config))
        fun installDirectFactory(factory: (FfiDiffParseConfig) -> RustDiffReadStoreBinding) { bindingFactory = factory }
        internal fun resetBindingFactoryForTests() { bindingFactory = ::LocalDiffReadStoreBinding }

        fun toUiDetail(file: FfiDiffFile): DiffFileDetail {
            val s = file.summary
            val summary = DiffFileSummaryItem(
                path = s.path, oldPath = s.oldPath,
                status = DiffFileStatus.valueOf(s.status.name),
                additions = s.additions, deletions = s.deletions,
                isBinary = s.isBinary, isTruncated = s.isTruncated, reviewed = s.reviewed, syntaxHint = s.syntaxHint,
            )
            val hunks = file.hunks.mapIndexed { hi, h ->
                DiffHunkItem(
                    id = "${s.path}:h$hi:${h.oldStart}:${h.newStart}",
                    header = h.header, heading = h.heading,
                    oldStart = h.oldStart, oldCount = h.oldCount, newStart = h.newStart, newCount = h.newCount,
                    lines = h.lines.mapIndexed { li, l ->
                        DiffLineItem("${s.path}:h$hi:l$li", DiffLineKind.valueOf(l.kind.name), l.oldLine, l.newLine, l.content)
                    },
                )
            }
            return DiffFileDetail(summary = summary, truncationReason = file.truncationReason, hunks = hunks)
        }
    }
}

private val GIT_HEADER_RE = Regex("""^diff --git ("[^"]+"|\S+) ("[^"]+"|\S+)$""")
private val HUNK_HEADER_RE = Regex("""^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@[ ]?(.*)$""")
private val EXT_HINTS = mapOf(
    "rs" to "rust", "ts" to "typescript", "mts" to "typescript", "cts" to "typescript", "tsx" to "tsx",
    "js" to "javascript", "mjs" to "javascript", "cjs" to "javascript", "jsx" to "jsx", "swift" to "swift",
    "kt" to "kotlin", "kts" to "kotlin", "java" to "java", "py" to "python", "pyi" to "python", "go" to "go",
    "c" to "c", "h" to "c", "cc" to "cpp", "cpp" to "cpp", "cxx" to "cpp", "hpp" to "cpp", "hh" to "cpp",
    "mm" to "cpp", "json" to "json", "jsonc" to "json", "yaml" to "yaml", "yml" to "yaml", "toml" to "toml",
    "xml" to "xml", "plist" to "xml", "svg" to "xml", "md" to "markdown", "markdown" to "markdown", "mdx" to "markdown",
    "sh" to "shell", "bash" to "shell", "zsh" to "shell",
)

private class LocalDiffReadStoreBinding(private val config: FfiDiffParseConfig) : RustDiffReadStoreBinding {
    private class ScopeState { val files = TreeMap<String, FfiDiffFile>(); val reviewed = TreeSet<String>() }
    private val lock = Any()
    private val scopes = mutableMapOf<FfiDiffScope, ScopeState>()
    private val pending = ArrayDeque<Pair<Long, FfiDiffChange>>()
    private var rev = 0L
    private var deliveredRev = 0L

    override fun loadUnifiedDiff(scope: FfiDiffScope, rawDiff: String): Result<List<FfiDiffFileSummary>> = synchronized(lock) {
        runCatching {
            require(rawDiff.toByteArray(Charsets.UTF_8).size.toLong() <= config.maxTotalBytes) { "Diff exceeds maxTotalBytes" }
            val parsed = if (rawDiff.isBlank()) emptyList() else splitSections(rawDiff).mapNotNull(::parseSection)
            val seen = HashSet<String>(parsed.size)
            parsed.forEach {
                require(it.summary.path.isNotEmpty() && seen.add(it.summary.path)) { "Invalid or duplicate diff path: ${it.summary.path}" }
            }
            val entry = scopes.getOrPut(scope) { ScopeState() }
            val next = TreeMap<String, FfiDiffFile>()
            for (f in parsed) next[f.summary.path] = f.copy(summary = f.summary.copy(reviewed = f.summary.path in entry.reviewed))
            entry.reviewed.retainAll(next.keys)
            entry.files.apply { clear(); putAll(next) }
            val summaries = entry.files.values.map { it.summary }
            pushChange(FfiDiffChange.ScopeLoaded(scope, summaries.size, summaries.sumOf { it.additions }, summaries.sumOf { it.deletions }))
            summaries
        }
    }

    override fun setReviewed(scope: FfiDiffScope, path: String, reviewed: Boolean): Result<Boolean> = synchronized(lock) {
        runCatching {
            val state = scopes[scope] ?: error("File not found: $path")
            val file = state.files[path] ?: error("File not found: $path")
            if (file.summary.reviewed == reviewed) return@runCatching reviewed
            state.files[path] = file.copy(summary = file.summary.copy(reviewed = reviewed))
            if (reviewed) state.reviewed.add(path) else state.reviewed.remove(path)
            pushChange(FfiDiffChange.FileReviewedChanged(scope, path, reviewed))
            reviewed
        }
    }

    override fun toggleReviewed(scope: FfiDiffScope, path: String): Result<Boolean> = synchronized(lock) {
        val current = scopes[scope]?.files?.get(path)?.summary?.reviewed ?: return Result.failure(IllegalArgumentException("File not found: $path"))
        setReviewed(scope, path, !current)
    }

    override fun clearScope(scope: FfiDiffScope): Result<Boolean> = synchronized(lock) {
        if (scopes.remove(scope) == null) return Result.success(false)
        pushChange(FfiDiffChange.ScopeCleared(scope))
        Result.success(true)
    }

    override fun fileTreeSummary(scope: FfiDiffScope) = synchronized(lock) { Result.success(scopes[scope]?.files?.values?.map { it.summary }.orEmpty()) }
    override fun fileDiff(scope: FfiDiffScope, path: String) = synchronized(lock) {
        scopes[scope]?.files?.get(path)?.let { Result.success(it) } ?: Result.failure(IllegalArgumentException("File not found: $path"))
    }
    override fun snapshot(scope: FfiDiffScope) = synchronized(lock) {
        val files = scopes[scope]?.files?.values?.map { it.summary }.orEmpty()
        Result.success(FfiDiffSnapshot(scope, rev, files.size, files.count { it.reviewed }, files.sumOf { it.additions }, files.sumOf { it.deletions }, files))
    }
    override fun revision() = synchronized(lock) { Result.success(rev) }
    override fun pendingChanges() = synchronized(lock) { Result.success(pending.size.toLong()) }

    override fun drainChanges(byteBudget: Long) = synchronized(lock) {
        val from = deliveredRev; val out = mutableListOf<FfiDiffChange>(); var used = 0L; var last = from
        while (pending.isNotEmpty() && (out.isEmpty() || used + 64L <= byteBudget)) {
            val (r, c) = pending.removeFirst(); used += 64L; last = r; out += c
        }
        deliveredRev = if (pending.isEmpty()) rev else last
        Result.success(FfiDiffChangeBatch(from, deliveredRev, out, pending.isNotEmpty()))
    }

    private fun pushChange(c: FfiDiffChange) {
        rev += 1L
        if (pending.size >= 2_048) pending.removeFirst()
        pending.addLast(rev to c)
    }

    private fun splitSections(raw: String): List<String> {
        val lines = raw.split('\n').map { it.trimEnd('\r') }
        val hasGit = lines.any { it.startsWith("diff --git ") }
        val sections = mutableListOf<String>(); val cur = mutableListOf<String>()
        for (line in lines) {
            val startNew = if (hasGit) line.startsWith("diff --git ") else line.startsWith("--- ") && cur.any { it.startsWith("+++ ") }
            if (startNew && cur.isNotEmpty()) { sections += cur.joinToString("\n"); cur.clear() }
            if (!hasGit || cur.isNotEmpty() || line.startsWith("diff --git ")) cur += line
        }
        if (cur.isNotEmpty() && (hasGit || (cur.any { it.startsWith("--- ") } && cur.any { it.startsWith("+++ ") }))) sections += cur.joinToString("\n")
        return sections
    }

    private fun parseSection(section: String): FfiDiffFile? {
        var headerOld: String? = null; var headerNew: String? = null; var renameFrom: String? = null; var renameTo: String? = null
        var minusPath: String? = null; var plusPath: String? = null; var isNew = false; var isDel = false; var isBinary = false
        var isTruncated = false; var truncReason: String? = null; var adds = 0; var dels = 0; var lineCount = 0
        val hunks = mutableListOf<FfiDiffHunk>()
        var hunkHeader: String? = null; var hunkHeading: String? = null
        var oldStart = 0; var oldCount = 0; var newStart = 0; var newCount = 0; var curOld = 0; var curNew = 0
        var curLines = mutableListOf<FfiDiffLine>()
        fun flush() { hunkHeader?.let { hunks += FfiDiffHunk(it, hunkHeading, oldStart, oldCount, newStart, newCount, curLines.toList()) }; hunkHeader = null; curLines = mutableListOf() }
        for (line in section.split('\n')) {
            val m = HUNK_HEADER_RE.matchEntire(line)
            if (m != null) {
                flush()
                oldStart = m.groupValues[1].toInt(); oldCount = m.groupValues[2].toIntOrNull() ?: 1
                newStart = m.groupValues[3].toInt(); newCount = m.groupValues[4].toIntOrNull() ?: 1
                curOld = oldStart; curNew = newStart; hunkHeading = m.groupValues[5].ifBlank { null }
                hunkHeader = "@@ -$oldStart,$oldCount +$newStart,$newCount @@"; continue
            }
            if (hunkHeader == null) {
                when {
                    line.startsWith("diff --git ") -> GIT_HEADER_RE.matchEntire(line)?.let { headerOld = cleanPath(it.groupValues[1], "a/"); headerNew = cleanPath(it.groupValues[2], "b/") }
                    line.startsWith("new file mode ") -> isNew = true
                    line.startsWith("deleted file mode ") -> isDel = true
                    line.startsWith("rename from ") -> renameFrom = cleanPath(line.removePrefix("rename from "), null)
                    line.startsWith("rename to ") -> renameTo = cleanPath(line.removePrefix("rename to "), null)
                    line.startsWith("--- ") -> line.removePrefix("--- ").substringBefore('\t').takeIf { it != "/dev/null" }?.let { minusPath = cleanPath(it, "a/") } ?: run { isNew = true }
                    line.startsWith("+++ ") -> line.removePrefix("+++ ").substringBefore('\t').takeIf { it != "/dev/null" }?.let { plusPath = cleanPath(it, "b/") } ?: run { isDel = true }
                    line.startsWith("Binary files ") || line == "GIT binary patch" -> isBinary = true
                }
                continue
            }
            if (lineCount >= config.maxLinesPerFile) { isTruncated = true; truncReason = "Exceeded maxLinesPerFile (${config.maxLinesPerFile})"; continue }
            val diffLine = when {
                line.startsWith("+") -> FfiDiffLine(FfiDiffLineKind.ADDITION, null, curNew++, line.drop(1)).also { adds++ }
                line.startsWith("-") -> FfiDiffLine(FfiDiffLineKind.DELETION, curOld++, null, line.drop(1)).also { dels++ }
                line.startsWith(" ") -> FfiDiffLine(FfiDiffLineKind.CONTEXT, curOld++, curNew++, line.drop(1))
                line.startsWith("\\") -> FfiDiffLine(FfiDiffLineKind.NO_NEWLINE, null, null, line.drop(1))
                else -> null
            }
            if (diffLine != null) { curLines += diffLine; lineCount++ }
        }
        flush()
        val newPath = renameTo ?: plusPath ?: headerNew; val oldPath = renameFrom ?: minusPath ?: headerOld
        val resolved = newPath ?: oldPath ?: return null
        val prev = if (renameFrom != null && renameFrom != resolved) renameFrom else if (oldPath != null && newPath != null && oldPath != newPath) oldPath else null
        val status = when { isBinary -> FfiDiffFileStatus.BINARY; prev != null -> FfiDiffFileStatus.RENAMED; isNew -> FfiDiffFileStatus.ADDED; isDel -> FfiDiffFileStatus.DELETED; else -> FfiDiffFileStatus.MODIFIED }
        val name = resolved.substringAfterLast('/').lowercase()
        val hint = when (name) {
            "dockerfile", "containerfile" -> "dockerfile"; "makefile", "gnumakefile" -> "makefile"
            "cmakelists.txt" -> "cmake"; "cargo.lock", "cargo.toml" -> "toml"; "gemfile", "podfile" -> "ruby"
            else -> EXT_HINTS[name.substringAfterLast('.', "")] ?: "text"
        }
        return FfiDiffFile(FfiDiffFileSummary(resolved, prev, status, adds, dels, isBinary, isTruncated, false, hint), truncReason, hunks)
    }

    private fun cleanPath(raw: String, stripPrefix: String?): String {
        val unq = if (raw.length >= 2 && raw.startsWith('"') && raw.endsWith('"')) raw.substring(1, raw.length - 1).replace("\\\"", "\"").replace("\\\\", "\\") else raw
        return if (stripPrefix != null && unq.startsWith(stripPrefix)) unq.removePrefix(stripPrefix) else unq
    }
}
