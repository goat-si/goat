package si.goat.mobile.features.pullrequests.files

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * File classification, test-file filtering, directory grouping, and review ordering.
 *
 * Ports:
 * - packages/goat2-client/src/shared/changedFileKind.ts:1-107
 * - packages/goat2-client/src/shared/diffFileOrder.ts:1-258
 * - apps/mobile/src/features/pull-requests/pullRequestFileFilters.ts:1-41
 * - apps/mobile/src/features/pull-requests/pullRequestFileSections.ts:1-37
 */

enum class ChangedFileKind { CODE, TESTS, MOCKS, GENERATED, DOCS }

private val GENERATED_FILES = setOf(
    "bun.lock",
    "bun.lockb",
    "cargo.lock",
    "composer.lock",
    "deno.lock",
    "flake.lock",
    "gemfile.lock",
    "go.sum",
    "gradle.lockfile",
    "mix.lock",
    "npm-shrinkwrap.json",
    "package-lock.json",
    "packages.lock.json",
    "pipfile.lock",
    "pnpm-lock.yaml",
    "podfile.lock",
    "poetry.lock",
    "pubspec.lock",
    "uv.lock",
    "yarn.lock",
)
private val GENERATED_NAME = Regex(
    """(\.generated\.|\.gen\.|\.g\.dart$|\.pb\.go$|_pb2(_grpc)?\.py$|\.pb\.(cc|h)$|\.min\.(js|css)$|\.(js|css)\.map$)""",
)
private val GENERATED_DIRS = setOf("__generated__", "_generated", "generated")

private val MOCK_NAME = Regex("""(\.snap$|\.(mocks?|fixtures?|stubs?|fakes?)\.[^.]+$)""", RegexOption.IGNORE_CASE)
// Case-sensitive after the prefix: MockClock.ts is a mock, Mockup.ts is not (changedFileKind.ts:48).
private val MOCK_PREFIX = Regex("""^([Mm]ocks?|[Ff]ixtures?|[Ss]tubs?|[Ff]akes?)([-_.A-Z]|$)""")
private val MOCK_DIRS = setOf(
    "__fixtures__",
    "__mocks__",
    "__snapshots__",
    "fakes",
    "fixture",
    "fixtures",
    "mock",
    "mocks",
    "stubs",
    "testdata",
)

private val TEST_NAME = Regex(
    """(\.(test|spec|e2e|eval|stories)\.[^.]+$|_(test|spec)\.[^.]+$|^test_.+\.py$|^conftest\.py$|^(vitest|jest)\.setup\.[^.]+$)""",
    RegexOption.IGNORE_CASE,
)
// Case-sensitive: FooTest.java is a test class, Latest.java is not (changedFileKind.ts:65).
private val CLASS_TEST_NAME = Regex("""(Tests?|Spec)\.(java|kt|kts|scala|groovy|cs|php|swift|m)$""")
private val TEST_DIRS = setOf(
    "__tests__",
    "__test__",
    "cypress",
    "e2e",
    "evals",
    "spec",
    "specs",
    "test",
    "tests",
)

private val DOCS_NAME = Regex("""\.(md|mdx|markdown|rst|adoc|txt)$""", RegexOption.IGNORE_CASE)
private val NOT_DOCS_NAME = Regex("""^(requirements.*|constraints.*|CMakeLists|robots|llms)\.txt$""", RegexOption.IGNORE_CASE)

/** classifyChangedFile (changedFileKind.ts:94-107). */
fun classifyChangedFile(path: String): ChangedFileKind {
    val segments = path.replace('\\', '/').split('/')
    val name = segments.lastOrNull().orEmpty()
    val dirs = segments.dropLast(1).map { it.lowercase() }
    fun inDir(set: Set<String>) = dirs.any { it in set }
    return when {
        name.lowercase() in GENERATED_FILES || GENERATED_NAME.containsMatchIn(name) || inDir(GENERATED_DIRS) ->
            ChangedFileKind.GENERATED
        MOCK_NAME.containsMatchIn(name) || MOCK_PREFIX.containsMatchIn(name) || inDir(MOCK_DIRS) ->
            ChangedFileKind.MOCKS
        TEST_NAME.containsMatchIn(name) || CLASS_TEST_NAME.containsMatchIn(name) || inDir(TEST_DIRS) ->
            ChangedFileKind.TESTS
        DOCS_NAME.containsMatchIn(name) && !NOT_DOCS_NAME.containsMatchIn(name) ->
            ChangedFileKind.DOCS
        else -> ChangedFileKind.CODE
    }
}

/** isPullRequestTestFile (pullRequestFileFilters.ts:5-8). */
fun isPullRequestTestFile(path: String): Boolean {
    val kind = classifyChangedFile(path)
    return kind == ChangedFileKind.TESTS || kind == ChangedFileKind.MOCKS
}

/** filterPullRequestTestFiles (pullRequestFileFilters.ts:10-25). */
fun filterPullRequestTestFiles(
    parsed: PullRequestParsedDiff,
    hideTestFiles: Boolean,
    includePath: String? = null,
): PullRequestParsedDiff {
    if (!hideTestFiles || parsed !is PullRequestParsedDiff.Files) return parsed
    val files = parsed.files.filter { file ->
        file.path == includePath || !isPullRequestTestFile(file.path)
    }
    if (files.size == parsed.files.size) return parsed
    return parsed.copy(
        files = files,
        fileCount = files.size,
        additions = files.sumOf { it.additions },
        deletions = files.sumOf { it.deletions },
    )
}

/** shownPatchIndices (pullRequestFileFilters.ts:28-39). */
fun shownPatchIndices(
    paths: List<String>,
    hideTestFiles: Boolean,
    index: Int?,
): List<Int> {
    val shown = paths.mapIndexedNotNull { position, path ->
        if (hideTestFiles && isPullRequestTestFile(path)) null else position
    }
    if (index == null) return shown.take(3)
    val position = shown.indexOf(index)
    return if (position < 0) listOf(index) else shown.drop(position).take(3)
}

/** fileDirectory (pullRequestFileSections.ts:3-6). */
fun fileDirectory(path: String): String {
    val separator = path.lastIndexOf('/')
    return if (separator < 0) "" else path.substring(0, separator)
}

sealed interface PullRequestFileSheetItem {
    val key: String

    data class Directory(
        override val key: String,
        val directory: String,
        val collapsed: Boolean,
    ) : PullRequestFileSheetItem

    data class FileItem(
        override val key: String,
        val file: PullRequestDiffFile,
    ) : PullRequestFileSheetItem
}

/**
 * groupByDirectory (pullRequestFileSections.ts:17-37): keeps the shared review order so a directory gets
 * a new header each time it resumes after a subdirectory.
 */
fun groupByDirectory(
    files: List<PullRequestDiffFile>,
    collapsed: Set<String>,
): List<PullRequestFileSheetItem> {
    val items = mutableListOf<PullRequestFileSheetItem>()
    files.forEachIndexed { index, file ->
        val directory = fileDirectory(file.path)
        val previous = files.getOrNull(index - 1)
        if (previous == null || directory != fileDirectory(previous.path)) {
            items += PullRequestFileSheetItem.Directory(
                key = "directory:$directory:$index",
                directory = directory,
                collapsed = directory in collapsed,
            )
        }
        if (directory !in collapsed) {
            items += PullRequestFileSheetItem.FileItem(key = file.id, file = file)
        }
    }
    return items
}

// Review ordering (packages/goat2-client/src/shared/diffFileOrder.ts:1-258)

private enum class DiffFileTier { SOURCE, TEST, GENERATED }

private val ORDER_GENERATED_FILES = setOf(
    "pnpm-lock.yaml",
    "yarn.lock",
    "package-lock.json",
    "bun.lockb",
    "Cargo.lock",
    "go.sum",
    "composer.lock",
    "Gemfile.lock",
)
private val ORDER_GENERATED_DIRS = setOf("__snapshots__", "__generated__", "dist", "build", "vendor")
private val ORDER_TEST_DIRS = setOf("__tests__", "tests", "test")
private val MODULE_EXTENSIONS = listOf(".mts", ".cts", ".mjs", ".cjs", ".tsx", ".jsx", ".ts", ".js")
private val IMPORT_SPECIFIER = Regex("""(?:\bfrom|\bimport|\brequire\s*\()\s*\(?\s*["']([^"']+)["']""")
private val TEST_SUFFIX_STRIP = Regex("""\.(?:test|spec)\..*$""")

private fun diffFileTier(path: String): DiffFileTier {
    val segments = path.split('/')
    val name = segments.lastOrNull().orEmpty()
    val dirs = segments.dropLast(1)
    if (
        name in ORDER_GENERATED_FILES ||
        name.endsWith(".snap") ||
        name.endsWith(".min.js") ||
        name.endsWith(".min.css") ||
        name.contains(".generated.") ||
        dirs.any { it in ORDER_GENERATED_DIRS }
    ) {
        return DiffFileTier.GENERATED
    }
    if (
        Regex("""\.(?:test|spec)\.""").containsMatchIn(name) ||
        dirs.any { it in ORDER_TEST_DIRS }
    ) {
        return DiffFileTier.TEST
    }
    return DiffFileTier.SOURCE
}

private fun stripExtension(path: String): String {
    val dot = path.lastIndexOf('.')
    val slash = path.lastIndexOf('/')
    return if (dot > slash) path.substring(0, dot) else path
}

private fun baseName(path: String): String = stripExtension(path.substringAfterLast('/'))

private fun stripModuleExtension(path: String): String {
    val ext = MODULE_EXTENSIONS.firstOrNull { path.endsWith(it) }
    return if (ext == null) path else path.dropLast(ext.length)
}

private fun moduleName(path: String): String = stripModuleExtension(path.substringAfterLast('/'))

private fun resolveRelative(fromPath: String, specifier: String): String {
    val segments = fromPath.split('/').dropLast(1).toMutableList()
    for (part in specifier.split('/')) {
        when (part) {
            ".", "" -> Unit
            ".." -> if (segments.isNotEmpty()) segments.removeAt(segments.lastIndex)
            else -> segments += part
        }
    }
    return segments.joinToString("/")
}

private fun importedPaths(
    path: String,
    lines: List<String>,
    byModulePath: Map<String, String>,
    byModuleName: Map<String, String>,
): Set<String> {
    val imported = mutableSetOf<String>()
    for (line in lines) {
        for (match in IMPORT_SPECIFIER.findAll(line)) {
            val specifier = match.groupValues[1].substringBefore('?')
            val resolved = stripModuleExtension(
                if (specifier.startsWith(".")) resolveRelative(path, specifier) else specifier,
            )
            val target = byModulePath[resolved]
                ?: byModulePath["$resolved/index"]
                ?: byModuleName[moduleName(resolved)]
            if (target != null && target != path) imported += target
        }
    }
    return imported
}

private fun orderByImports(paths: List<String>, imports: Map<String, Set<String>>): List<String> {
    val remaining = paths.toMutableSet()
    val ordered = mutableListOf<String>()
    val sorted = paths.sorted()
    while (remaining.isNotEmpty()) {
        val candidates = sorted.filter { it in remaining }
        val next = candidates.firstOrNull { candidate ->
            imports[candidate].orEmpty().all { dep -> dep !in remaining }
        } ?: candidates.first()
        remaining.remove(next)
        ordered += next
    }
    return ordered
}

private fun testedSourcePosition(path: String, sourcePositions: Map<String, Int>): Int {
    var name = path.substringAfterLast('/').replace(TEST_SUFFIX_STRIP, "")
    while (true) {
        sourcePositions[name]?.let { return it }
        val dot = name.lastIndexOf('.')
        if (dot <= 0) return Int.MAX_VALUE
        name = name.substring(0, dot)
    }
}

private fun orderByImportsAndTier(files: List<PullRequestDiffFile>): List<PullRequestDiffFile> {
    val byPath = linkedMapOf<String, MutableList<PullRequestDiffFile>>()
    for (file in files) {
        byPath.getOrPut(file.path) { mutableListOf() } += file
    }
    val tiers = byPath.keys.associateWith { diffFileTier(it) }
    val sourcePaths = byPath.keys.filter { tiers[it] == DiffFileTier.SOURCE }

    val byModulePath = mutableMapOf<String, String>()
    val ambiguous = mutableSetOf<String>()
    val byModuleName = mutableMapOf<String, String>()
    for (path in sourcePaths) {
        byModulePath[stripModuleExtension(path)] = path
        val name = moduleName(path)
        if (name in byModuleName) ambiguous += name
        byModuleName[name] = path
    }
    ambiguous.forEach { byModuleName.remove(it) }

    val imports = sourcePaths.associateWith { path ->
        val lines = byPath[path].orEmpty().flatMap { it.additionLines + it.deletionLines }
        importedPaths(path, lines, byModulePath, byModuleName)
    }
    val orderedSource = orderByImports(sourcePaths, imports)

    val sourcePositions = mutableMapOf<String, Int>()
    orderedSource.forEachIndexed { index, path ->
        sourcePositions.putIfAbsent(baseName(path), index)
    }
    val orderedTests = byPath.keys
        .filter { tiers[it] == DiffFileTier.TEST }
        .sortedWith(compareBy<String> { testedSourcePosition(it, sourcePositions) }.thenBy { it })
    val orderedGenerated = byPath.keys
        .filter { tiers[it] == DiffFileTier.GENERATED }
        .sorted()

    return (orderedSource + orderedTests + orderedGenerated).flatMap { byPath[it].orEmpty() }
}

private fun orderLikeTree(files: List<PullRequestDiffFile>): List<PullRequestDiffFile> {
    val positions = mutableMapOf<String, Int>()
    files.forEachIndexed { index, file ->
        val path = file.path
        positions[path] = index
        var sep = path.indexOf('/')
        while (sep != -1) {
            val dir = path.substring(0, sep + 1)
            positions.putIfAbsent(dir, index)
            sep = path.indexOf('/', sep + 1)
        }
    }
    val keyed = files.map { file ->
        val key = mutableListOf<Int>()
        var sep = file.path.indexOf('/')
        while (sep != -1) {
            key += positions.getValue(file.path.substring(0, sep + 1))
            sep = file.path.indexOf('/', sep + 1)
        }
        key += positions.getValue(file.path)
        file to key
    }
    return keyed.sortedWith { left, right ->
        val minLen = minOf(left.second.size, right.second.size)
        for (i in 0 until minLen) {
            val diff = left.second[i] - right.second[i]
            if (diff != 0) return@sortedWith diff
        }
        left.second.size - right.second.size
    }.map { it.first }
}

/** orderDiffFilesForReview (diffFileOrder.ts:252-258). */
fun orderDiffFilesForReview(files: List<PullRequestDiffFile>): List<PullRequestDiffFile> =
    orderLikeTree(orderByImportsAndTier(files))

/**
 * Shared in-session preferences for PR file filtering and diff word wrap, mirroring
 * useHideTestFilesPreference (usePullRequestFileFilter.ts:8-18) and codeWordBreak
 * (PullRequestRouteScreen.tsx:990).
 */
class PullRequestFileFilterPreferences(
    initialHideTestFiles: Boolean = false,
    initialCodeWordBreak: Boolean = false,
) {
    private val _hideTestFiles = MutableStateFlow(initialHideTestFiles)
    val hideTestFiles: StateFlow<Boolean> = _hideTestFiles.asStateFlow()

    private val _codeWordBreak = MutableStateFlow(initialCodeWordBreak)
    val codeWordBreak: StateFlow<Boolean> = _codeWordBreak.asStateFlow()

    fun toggleHideTestFiles() {
        _hideTestFiles.value = !_hideTestFiles.value
    }

    fun showAllFiles() {
        _hideTestFiles.value = false
    }

    fun toggleCodeWordBreak() {
        _codeWordBreak.value = !_codeWordBreak.value
    }

    companion object {
        val Shared = PullRequestFileFilterPreferences()
    }
}
