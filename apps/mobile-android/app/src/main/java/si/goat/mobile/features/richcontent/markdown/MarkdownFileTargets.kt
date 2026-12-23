package si.goat.mobile.features.richcontent.markdown

import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.FileEntryKind
import si.goat.mobile.features.devtools.FileSearchMatchItem
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute

/**
 * Which file of the thread's computer a link in a message means (RN `filePath.ts`, `fileLinkTarget.ts` and
 * `workspaceBasenameLookup.ts`).
 */
internal object MarkdownFileTargets {
    private const val LOOKUP_LIMIT = 25
    /** A slow computer opens the path as written instead of leaving the tap without an answer. */
    private const val LOOKUP_WAIT_MS = 4_000L
    private val WINDOWS_ABSOLUTE = Regex("""^(?:[A-Za-z]:[\\/]|\\\\)""")
    private val DOTTED_OR_HOME = Regex("""^(?:\.{1,2}|~)[\\/]""")
    private val HOME = Regex("""^(/(?:home|Users)/[^/]+|/root)(?=/|$)""")
    private val SEPARATORS = Regex("""[\\/]+""")
    private val latestLookup = AtomicLong()

    fun isAbsolute(path: String): Boolean = path.startsWith("/") || WINDOWS_ABSOLUTE.containsMatchIn(path)

    /** The folder the thread works in, or null while the phone does not know it. */
    fun workspaceRoot(scope: RichContentScope?): String? {
        val client = scope?.host as? GoatCoreClient ?: return null
        val raw = scope.threadId?.takeIf { it.isNotBlank() } ?: return null
        val key = client.threadKey(scope.environmentId, raw)
        val thread = client.workspace.value.threads.firstOrNull { it.id == key || (it.id == raw && it.environmentId == scope.environmentId) }
        return listOf(thread?.threadCwd, thread?.workspaceRoot).firstOrNull { !it.isNullOrBlank() && it != "." }?.trim()
    }

    /**
     * [path] as the file screen takes it. A path inside [workspaceRoot] becomes relative to it. One in the same home folder
     * becomes `~/…`, which the computer reads under its rules for files outside the workspace. Any other stays absolute.
     */
    fun forWorkspace(path: String, workspaceRoot: String?): String {
        if (!isAbsolute(path) || workspaceRoot.isNullOrBlank()) return path
        val target = path.replace('\\', '/')
        val root = workspaceRoot.replace('\\', '/').trimEnd('/')
        val ignoreCase = WINDOWS_ABSOLUTE.containsMatchIn(path)
        if (root.isNotEmpty() && target.startsWith("$root/", ignoreCase)) {
            val relative = target.substring(root.length + 1)
            if (".." !in relative.split('/')) return relative
        }
        val home = HOME.find(root)?.value ?: return path
        return if (target.startsWith("$home/") && ".." !in target.split('/')) "~" + target.substring(home.length) else path
    }

    /** What to search for, or null when the link names its file exactly. */
    fun lookupQuery(path: String, workspaceRoot: String): String? {
        val name = path.trim()
        if (name.isEmpty() || isAbsolute(name) || DOTTED_OR_HOME.containsMatchIn(name) || name.endsWith('/') || name.endsWith('\\')) return null
        return if (isBasename(name)) name else withoutRepeatedPrefix(name, workspaceRoot) ?: name
    }

    /** The one file among [files] the link names: its name, its path past a repeated prefix, or its ending. */
    fun pick(path: String, workspaceRoot: String, files: List<String>): String? {
        val target = path.trim().replace('\\', '/')
        if (isBasename(target)) {
            // Two folders with a file of that name do not settle which one was meant.
            val exact = files.filter { basename(it) == target }
            if (exact.isNotEmpty()) return exact.singleOrNull() ?: exact.singleOrNull { it == target }
            return files.filter { basename(it).equals(target, ignoreCase = true) }.singleOrNull()
        }
        val stripped = withoutRepeatedPrefix(target, workspaceRoot)
        val direct = if (stripped == null) emptyList() else files.filter { it.replace('\\', '/') == stripped }
        if (direct.isNotEmpty()) return direct.singleOrNull()
        val named = files.map { it to it.replace('\\', '/') }
        named.firstOrNull { it.second == target }?.let { return it.first }
        return named.filter { it.second.endsWith("/$target") }.singleOrNull()?.first
    }

    /** Opens [href], after a search when it names only a part of the path. The newest tap wins. False when nothing opens. */
    fun open(navigator: GoatNavigator, scope: RichContentScope, href: String, lookups: CoroutineScope?): Boolean {
        val root = workspaceRoot(scope)
        val route = resolveMarkdownFileLinkRoute(href, scope.environmentId, scope.threadId, root) ?: return false
        val tap = latestLookup.incrementAndGet()
        val path = route.path.joinToString("/")
        val query = root?.let { lookupQuery(path, it) }
        val client = scope.host as? GoatCoreClient
        if (lookups == null || client == null || root == null || query == null) return navigator.navigate(route)
        lookups.launch {
            val found = try {
                withTimeoutOrNull(LOOKUP_WAIT_MS) { client.searchFiles(client.threadKey(scope.environmentId, scope.threadId.orEmpty()), query, LOOKUP_LIMIT) }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                null // The path as written is still worth a try.
            }
            val files = (found as? CoreValueResult.Success<List<FileSearchMatchItem>>)?.value.orEmpty()
                .filter { it.kind == FileEntryKind.FILE }.map { it.path }
            if (latestLookup.get() != tap) return@launch
            navigator.navigate(pick(path, root, files)?.let { route.copy(path = fileRoutePathSegments(it)) } ?: route)
        }
        return true
    }

    private fun isBasename(path: String): Boolean = path != "." && path != ".." && '/' !in path && '\\' !in path

    private fun basename(path: String): String = path.substringAfterLast('/').substringAfterLast('\\')

    /** Agents repeat the end of the folder they work in: `web/src/a.ts` in `/repo/apps/web`. */
    private fun withoutRepeatedPrefix(path: String, workspaceRoot: String): String? {
        val parts = path.split(SEPARATORS)
        val root = workspaceRoot.split(SEPARATORS).filter { it.isNotEmpty() }
        for (count in minOf(root.size, parts.size - 1) downTo 1) {
            if (root.takeLast(count) == parts.take(count)) return parts.drop(count).joinToString("/").ifEmpty { null }
        }
        return null
    }
}
