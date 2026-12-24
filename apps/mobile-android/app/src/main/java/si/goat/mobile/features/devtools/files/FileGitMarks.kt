package si.goat.mobile.features.devtools.files

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import java.util.UUID
import kotlinx.coroutines.delay
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.FileEntryKind
import si.goat.mobile.features.devtools.FileTreeEntryItem
import si.goat.mobile.features.liveview.LiveViewHostRpc

/** How a file or folder of the tree differs from the last commit. The letters are Git's own, so the color is never the only sign. */
internal enum class FileGitMark(val letter: String, @param:StringRes val label: Int) {
    ADDED("A", R.string.b26_git_added),
    MODIFIED("M", R.string.b26_git_modified),
    DELETED("D", R.string.b26_git_deleted),
    RENAMED("R", R.string.b26_git_renamed),
    UNTRACKED("U", R.string.b26_git_untracked),

    /** A folder with a changed file in it. */
    CONTAINS_CHANGES("•", R.string.b26_git_contains_changes),
    ;

    companion object {
        /** goat2_contracts::WorkspaceGitStatus. A status of a newer computer shows no mark. */
        fun of(status: String): FileGitMark? = when (status) {
            "added" -> ADDED
            "modified" -> MODIFIED
            "deleted" -> DELETED
            "renamed" -> RENAMED
            "untracked" -> UNTRACKED
            else -> null
        }
    }
}

/** The changed paths of a workspace (`workspace_git_status`, iOS `FilesGitStatus.swift`). */
internal class FileGitStatus private constructor(
    private val files: Map<String, FileGitMark>,
    private val changedFolders: Set<String>,
    /** Git lists an untracked folder once, instead of its files. */
    private val untrackedFolders: Set<String>,
) {
    fun mark(entry: FileTreeEntryItem): FileGitMark? {
        val path = entry.path.trim('/')
        files[path]?.let { return it }
        if (!entry.ignored && untrackedFolders.isNotEmpty() && (path in untrackedFolders || parents(path).any { it in untrackedFolders })) return FileGitMark.UNTRACKED
        return FileGitMark.CONTAINS_CHANGES.takeIf { entry.kind == FileEntryKind.DIRECTORY && path in changedFolders }
    }

    companion object {
        val NONE = FileGitStatus(emptyMap(), emptySet(), emptySet())

        /** Null when the answer holds no list. */
        fun parse(rawJson: String): FileGitStatus? {
            val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
            val entries = (root.optJSONObject("workspaceGitStatus") ?: root).optJSONArray("entries") ?: return null
            val files = HashMap<String, FileGitMark>()
            val changed = HashSet<String>()
            val untracked = HashSet<String>()
            for (index in 0 until entries.length()) {
                val entry = entries.optJSONObject(index) ?: continue
                val mark = FileGitMark.of(entry.optString("status")) ?: continue
                val path = entry.optString("path").trim('/').ifEmpty { null } ?: continue
                if (entry.optString("path").endsWith("/")) untracked += path else files[path] = mark
                changed += parents(path)
            }
            return FileGitStatus(files, changed, untracked)
        }

        private fun parents(path: String): List<String> = generateSequence(path) { it.substringBeforeLast('/', "").ifEmpty { null } }.drop(1).toList()
    }
}

internal val LocalFileGitStatus = compositionLocalOf { FileGitStatus.NONE }

/** Reads the marks when the screen shows, and again after [revision] changed. Without an answer the last ones stay. */
@Composable
internal fun rememberFileGitStatus(coreClient: GoatCoreClient, target: () -> LiveFilesTarget, revision: Any?): FileGitStatus {
    var status by remember(coreClient) { mutableStateOf(FileGitStatus.NONE) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(coreClient, revision) {
        val rpc = coreClient as? LiveViewHostRpc ?: return@LaunchedEffect
        delay(RELOAD_DELAY_MS) // A build changes many files one after the other.
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) { loadFileGitStatus(rpc, target())?.let { status = it } }
    }
    return status
}

internal suspend fun loadFileGitStatus(rpc: LiveViewHostRpc, target: LiveFilesTarget): FileGitStatus? {
    val params = JSONObject().put("cwd", target.cwd)
    target.rawThreadId?.let { params.put("threadId", it) }
    target.machineRef?.let { params.put("machine", it) }
    val answer = rpc.performLiveViewRpc(target.transportEnvId, "workspace_git_status", params, "crq-${UUID.randomUUID()}")
    return (answer as? CoreValueResult.Success)?.let { FileGitStatus.parse(it.value) }
}

@Composable
internal fun FileGitMarkText(mark: FileGitMark) {
    val label = stringResource(mark.label)
    Text(
        mark.letter, style = GoatTokens.MonoStyle, fontWeight = FontWeight.SemiBold, color = colorOf(mark), textAlign = TextAlign.Center,
        modifier = Modifier.width(16.dp).semantics { contentDescription = label },
    )
}

@Composable
private fun colorOf(mark: FileGitMark): Color {
    val colors = GoatTheme.colors
    return when (mark) {
        FileGitMark.ADDED, FileGitMark.UNTRACKED -> colors.statusOnline
        FileGitMark.DELETED -> colors.danger
        FileGitMark.MODIFIED, FileGitMark.RENAMED -> colors.warning
        FileGitMark.CONTAINS_CHANGES -> colors.foregroundMuted
    }
}

private const val RELOAD_DELAY_MS = 300L
