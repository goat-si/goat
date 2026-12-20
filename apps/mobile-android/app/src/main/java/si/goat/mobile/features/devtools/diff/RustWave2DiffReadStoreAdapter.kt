package si.goat.mobile.features.devtools.diff

import java.io.ByteArrayOutputStream
import java.util.TreeMap
import java.util.TreeSet
import si.goat.mobile.core.ffi.Wave2DirectDevToolsAndLiveViewUniFfi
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
 * Domain-local R8-safe adapter for Rust `DiffReadStoreHandle` via direct compile-time UniFFI
 * bindings (`Wave2DirectDevToolsAndLiveViewUniFfi`) with JVM-only `LinkageError` fallback.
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
        private val defaultBindingFactory: (FfiDiffParseConfig) -> RustDiffReadStoreBinding = { cfg ->
            Wave2DirectDevToolsAndLiveViewUniFfi.createDiffReadStore(cfg) ?: LocalDiffReadStoreBinding(cfg)
        }

        @Volatile
        private var bindingFactory: (FfiDiffParseConfig) -> RustDiffReadStoreBinding = defaultBindingFactory

        fun defaultDiffParseConfig(): FfiDiffParseConfig =
            Wave2DirectDevToolsAndLiveViewUniFfi.defaultDiffParseConfig() ?: FfiDiffParseConfig()
        fun create(config: FfiDiffParseConfig = defaultDiffParseConfig()): RustWave2DiffReadStoreAdapter =
            RustWave2DiffReadStoreAdapter(bindingFactory(config))
        fun installDirectFactory(factory: (FfiDiffParseConfig) -> RustDiffReadStoreBinding) { bindingFactory = factory }
        internal fun resetBindingFactoryForTests() { bindingFactory = defaultBindingFactory }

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
    private var rev = 0L; private var deliveredRev = 0L

    override fun loadUnifiedDiff(scope: FfiDiffScope, rawDiff: String): Result<List<FfiDiffFileSummary>> = synchronized(lock) {
        runCatching {
            require(rawDiff.toByteArray(Charsets.UTF_8).size.toLong() <= config.maxTotalBytes) { "Diff exceeds maxTotalBytes" }
            val parsed = parseUnifiedDiff(rawDiff)
            val seen = HashSet<String>(parsed.size)
            parsed.forEach { require(it.summary.path.isNotEmpty() && seen.add(it.summary.path)) { "Invalid or duplicate diff path: ${it.summary.path}" } }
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
        val cur = scopes[scope]?.files?.get(path)?.summary?.reviewed ?: return Result.failure(IllegalArgumentException("File not found: $path"))
        setReviewed(scope, path, !cur)
    }

    override fun clearScope(scope: FfiDiffScope) = synchronized(lock) {
        if (scopes.remove(scope) == null) Result.success(false) else { pushChange(FfiDiffChange.ScopeCleared(scope)); Result.success(true) }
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

    private fun pushChange(c: FfiDiffChange) { rev += 1L; if (pending.size >= 2_048) pending.removeFirst(); pending.addLast(rev to c) }

    /** Exact streaming parser mirroring `crates/goat2-client-core/src/domains/diff_read/{parser,git_path}.rs`. */
    private fun parseUnifiedDiff(raw: String): List<FfiDiffFile> {
        if (raw.isBlank()) return emptyList()
        val files = mutableListOf<FfiDiffFile>()
        var current: FileBuilder? = null
        for (rawLine in raw.split('\n')) {
            val line = rawLine.trimEnd('\r')
            if (line.startsWith("diff --git ")) {
                current?.let { files += it.finish() }
                val (oldPath, newPath) = parseGitDiffHeader(line)
                current = FileBuilder(oldPath, newPath, config)
                continue
            }
            if (line.startsWith("--- ")) {
                val startsPlain = current == null || (!current.inHunkBody() && current.hasFileBodyOrPlus())
                if (startsPlain) {
                    current?.let { files += it.finish() }
                    current = FileBuilder(null, null, config).also { it.pushLine(line) }
                    continue
                }
            }
            current?.pushLine(line)
        }
        current?.let { files += it.finish() }
        return files
    }

    private inner class FileBuilder(
        private var oldPath: String?,
        private var newPath: String?,
        private val cfg: FfiDiffParseConfig,
    ) {
        private var sawPlus = false; private var sawHunk = false; private var isNew = false; private var isDel = false
        private var isRenamed = false; private var isBinary = false; private var isTruncated = false
        private var truncReason: String? = null; private var adds = 0; private var dels = 0
        private var bytesUsed = 0L; private var linesUsed = 0
        private val hunks = mutableListOf<FfiDiffHunk>()
        private var activeHeader: String? = null; private var activeHeading: String? = null
        private var oldStart = 0; private var oldCount = 0; private var newStart = 0; private var newCount = 0
        private var nextOld = 0; private var nextNew = 0; private var remOld = 0; private var remNew = 0
        private var activeLines: MutableList<FfiDiffLine>? = null

        fun inHunkBody(): Boolean = activeHeader != null && (remOld > 0 || remNew > 0)
        fun hasFileBodyOrPlus(): Boolean = sawPlus || sawHunk || isBinary

        private fun flushHunk() {
            val h = activeHeader ?: return
            activeLines?.let { hunks += FfiDiffHunk(h, activeHeading, oldStart, oldCount, newStart, newCount, it.toList()) }
            activeHeader = null; activeLines = null; remOld = 0; remNew = 0
        }

        private fun markTruncated(reason: String) {
            if (!isTruncated) { isTruncated = true; truncReason = reason }
        }

        fun pushLine(line: String) {
            if (!inHunkBody()) {
                when {
                    line.startsWith("rename from ") -> { oldPath = decodeRenamePath(line.removePrefix("rename from ")); isRenamed = true; return }
                    line.startsWith("rename to ") -> { newPath = decodeRenamePath(line.removePrefix("rename to ")); isRenamed = true; return }
                    line.startsWith("new file mode ") -> { isNew = true; return }
                    line.startsWith("deleted file mode ") -> { isDel = true; return }
                    line.startsWith("Binary files ") || line == "GIT binary patch" -> { flushHunk(); isBinary = true; hunks.clear(); return }
                    line.startsWith("--- ") -> { parseMinusPlusPath(line.removePrefix("--- "), "a/")?.let { oldPath = it } ?: run { isNew = true }; return }
                    line.startsWith("+++ ") -> { sawPlus = true; parseMinusPlusPath(line.removePrefix("+++ "), "b/")?.let { newPath = it } ?: run { isDel = true }; return }
                }
            }
            if (isBinary) return
            if (line.startsWith("@@ ") && !inHunkBody()) {
                val m = HUNK_HEADER_RE.matchEntire(line) ?: error("Malformed hunk header: $line")
                flushHunk(); sawHunk = true
                oldStart = m.groupValues[1].toInt(); oldCount = m.groupValues[2].toIntOrNull() ?: 1
                newStart = m.groupValues[3].toInt(); newCount = m.groupValues[4].toIntOrNull() ?: 1
                nextOld = oldStart; nextNew = newStart; remOld = oldCount; remNew = newCount
                activeHeading = m.groupValues[5].ifBlank { null }
                activeHeader = "@@ -$oldStart,$oldCount +$newStart,$newCount @@"
                val headerCost = line.toByteArray(Charsets.UTF_8).size.toLong() + 1L
                activeLines = when {
                    isTruncated -> null
                    bytesUsed + headerCost > cfg.maxFileBytes -> { markTruncated("file diff exceeded byte budget (${cfg.maxFileBytes} bytes)"); null }
                    else -> { bytesUsed += headerCost; mutableListOf() }
                }
                return
            }
            if (activeHeader == null) return
            val (kind, body) = when {
                line.startsWith("+") -> FfiDiffLineKind.ADDITION to line.drop(1)
                line.startsWith("-") -> FfiDiffLineKind.DELETION to line.drop(1)
                line.startsWith(" ") -> FfiDiffLineKind.CONTEXT to line.drop(1)
                line.startsWith("\\ No newline") -> FfiDiffLineKind.NO_NEWLINE to line
                else -> return
            }
            when (kind) {
                FfiDiffLineKind.ADDITION -> { adds++; remNew = (remNew - 1).coerceAtLeast(0) }
                FfiDiffLineKind.DELETION -> { dels++; remOld = (remOld - 1).coerceAtLeast(0) }
                FfiDiffLineKind.CONTEXT -> { remOld = (remOld - 1).coerceAtLeast(0); remNew = (remNew - 1).coerceAtLeast(0) }
                FfiDiffLineKind.NO_NEWLINE -> Unit
            }
            val dst = activeLines ?: return
            if (isTruncated) return
            val nextBytes = bytesUsed + line.toByteArray(Charsets.UTF_8).size.toLong() + 1L
            val nextLines = linesUsed + 1
            if (nextBytes > cfg.maxFileBytes) { markTruncated("file diff exceeded byte budget (${cfg.maxFileBytes} bytes)"); return }
            if (nextLines > cfg.maxLinesPerFile) { markTruncated("file diff exceeded line budget (${cfg.maxLinesPerFile} lines)"); return }
            bytesUsed = nextBytes; linesUsed = nextLines
            val (ol, nl) = when (kind) {
                FfiDiffLineKind.CONTEXT -> (nextOld++) to (nextNew++)
                FfiDiffLineKind.ADDITION -> null to (nextNew++)
                FfiDiffLineKind.DELETION -> (nextOld++) to null
                FfiDiffLineKind.NO_NEWLINE -> null to null
            }
            dst += FfiDiffLine(kind, ol, nl, body)
        }

        fun finish(): FfiDiffFile {
            flushHunk()
            val resolved = newPath ?: oldPath ?: ""
            val prev = if (oldPath != null && oldPath != resolved) oldPath else null
            val status = when {
                isBinary -> FfiDiffFileStatus.BINARY
                isRenamed || prev != null -> FfiDiffFileStatus.RENAMED
                isNew -> FfiDiffFileStatus.ADDED
                isDel -> FfiDiffFileStatus.DELETED
                else -> FfiDiffFileStatus.MODIFIED
            }
            val name = resolved.substringAfterLast('/').lowercase()
            val hint = when (name) {
                "dockerfile", "containerfile" -> "dockerfile"; "makefile", "gnumakefile" -> "makefile"
                "cmakelists.txt" -> "cmake"; "cargo.lock", "cargo.toml" -> "toml"; "gemfile", "podfile" -> "ruby"
                else -> EXT_HINTS[name.substringAfterLast('.', "")] ?: "text"
            }
            return FfiDiffFile(FfiDiffFileSummary(resolved, prev, status, adds, dels, isBinary, isTruncated, false, hint), truncReason, hunks)
        }
    }

    private fun parseGitDiffHeader(line: String): Pair<String?, String?> {
        val rest = line.removePrefix("diff --git ")
        val (rawOld, rawNew) = when {
            rest.startsWith('"') -> {
                val (first, rem) = decodeGitQuoted(rest)
                require(rem.startsWith(' ')) { "Expected space between diff header paths" }
                val after = rem.drop(1)
                val second = if (after.startsWith('"')) {
                    val (s, tail) = decodeGitQuoted(after); require(tail.isEmpty()) { "Trailing diff header bytes" }; s
                } else after
                first to second
            }
            rest.endsWith('"') -> {
                val idx = rest.lastIndexOf(" \"b/").takeIf { it >= 0 } ?: rest.lastIndexOf(" \"")
                require(idx >= 0) { "Unable to split diff header paths: $rest" }
                val (second, tail) = decodeGitQuoted(rest.substring(idx + 1))
                require(tail.isEmpty()) { "Trailing diff header bytes" }
                rest.substring(0, idx) to second
            }
            else -> {
                val idx = rest.indexOf(" b/")
                require(idx >= 0) { "Unable to split diff header paths: $rest" }
                rest.substring(0, idx) to rest.substring(idx + 1)
            }
        }
        return stripDiffPrefix(rawOld, "a/") to stripDiffPrefix(rawNew, "b/")
    }

    private fun parseMinusPlusPath(rest: String, preferredPrefix: String): String? {
        if (rest == "/dev/null" || rest.startsWith("/dev/null\t")) return null
        val decoded = if (rest.startsWith('"')) {
            val (path, rem) = decodeGitQuoted(rest)
            require(rem.isEmpty() || rem.startsWith('\t')) { "Unexpected trailing bytes after quoted path" }
            path
        } else rest.substringBefore('\t')
        return if (decoded == "/dev/null") null else stripDiffPrefix(decoded, preferredPrefix)
    }

    private fun decodeRenamePath(rest: String): String =
        if (rest.startsWith('"')) {
            val (decoded, rem) = decodeGitQuoted(rest); require(rem.isEmpty()) { "Trailing rename bytes" }; decoded
        } else rest

    private fun decodeGitQuoted(input: String): Pair<String, String> {
        val bytes = input.toByteArray(Charsets.UTF_8)
        require(bytes.isNotEmpty() && bytes[0] == '"'.code.toByte()) { "Quoted git path must start with '\"'" }
        val out = ByteArrayOutputStream()
        var i = 1
        while (i < bytes.size) {
            val b = bytes[i].toInt() and 0xff
            if (b == '"'.code) return out.toByteArray().toString(Charsets.UTF_8) to String(bytes, i + 1, bytes.size - i - 1, Charsets.UTF_8)
            if (b != '\\'.code) { out.write(b); i++; continue }
            i++; require(i < bytes.size) { "Unterminated escape in quoted git path" }
            when (val esc = bytes[i].toInt() and 0xff) {
                'a'.code -> { out.write(0x07); i++ }; 'b'.code -> { out.write(0x08); i++ }; 'f'.code -> { out.write(0x0c); i++ }
                'n'.code -> { out.write('\n'.code); i++ }; 'r'.code -> { out.write('\r'.code); i++ }; 't'.code -> { out.write('\t'.code); i++ }
                'v'.code -> { out.write(0x0b); i++ }; '\\'.code -> { out.write('\\'.code); i++ }; '"'.code -> { out.write('"'.code); i++ }
                in '0'.code..'7'.code -> {
                    require(i + 2 < bytes.size) { "Truncated octal escape" }
                    val d0 = (bytes[i].toInt() and 0xff) - '0'.code
                    val d1 = (bytes[i + 1].toInt() and 0xff) - '0'.code
                    val d2 = (bytes[i + 2].toInt() and 0xff) - '0'.code
                    require(d1 in 0..7 && d2 in 0..7) { "Invalid octal digit" }
                    val v = d0 * 64 + d1 * 8 + d2
                    require(v <= 255) { "Octal escape out of range" }
                    out.write(v); i += 3
                }
                else -> error("Unsupported escape in quoted git path")
            }
        }
        error("Unterminated quoted git path")
    }

    private fun stripDiffPrefix(path: String, preferred: String): String? {
        if (path.isEmpty() || path == "/dev/null") return null
        val stripped = when {
            path.startsWith(preferred) -> path.removePrefix(preferred)
            path.startsWith("a/") -> path.removePrefix("a/")
            path.startsWith("b/") -> path.removePrefix("b/")
            else -> path
        }
        return stripped.ifEmpty { null }
    }
}
