package si.goat.mobile.features.devtools.files

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.DiffLineItem
import si.goat.mobile.features.devtools.DiffLineKind
import si.goat.mobile.features.devtools.FileLineItem
import si.goat.mobile.features.devtools.diff.DiffLineCommentTarget
import si.goat.mobile.features.devtools.diff.DiffReviewCommentDispatcher
import si.goat.mobile.features.devtools.diff.ReviewAddCommentModalSheet
import si.goat.mobile.features.devtools.terminal.threadDraftStoreFor
import si.goat.mobile.features.secrets.ComposerSecretScanner
import si.goat.mobile.features.threads.detail.ThreadDraftStore

/** A comment on lines of a file, in the shape Web gives it (`buildFileReviewComment`, reviewCommentContext.ts). */
internal object FileLineComment {
    fun rangeLabel(first: Int, last: Int): String = if (first == last) "L$first" else "L$first to L$last"

    fun format(path: String, lines: List<FileLineItem>, comment: String): String {
        val first = lines.first().lineNumber
        val last = lines.last().lineNumber
        val code = withoutKeys(lines.joinToString("\n") { if (isSecretFile(path)) withoutValue(it.text) else it.text }.trimEnd())
        val fence = "`".repeat(maxOf(3, (Regex("`+").findAll(code).maxOfOrNull { it.value.length } ?: 0) + 1))
        return "<review_comment sectionId=\"${attribute("file:$path")}\" sectionTitle=\"File comment\" filePath=\"${attribute(path)}\" " +
            "startIndex=\"${first - 1}\" endIndex=\"${last - 1}\" rangeLabel=\"${rangeLabel(first, last)}\">\n" +
            "${withoutKeys(comment.trim())}\n$fence${fenceLanguage(path)}\n$code\n$fence\n</review_comment>"
    }

    /** The comment becomes part of a message, which is saved and sent, so keys in it are only hinted at. */
    private fun withoutKeys(text: String): String =
        ComposerSecretScanner.detect(text).asReversed().fold(text) { shown, key -> shown.replaceRange(key.start, key.end, HIDDEN) }

    /** A line of a file such as .env: its name stays, and a line without one says nothing. */
    private fun withoutValue(line: String): String {
        if (line.isBlank() || line.trimStart().startsWith("#")) return line
        val split = line.indexOf('=')
        return if (split < 0) HIDDEN else line.substring(0, split + 1) + HIDDEN
    }

    private const val HIDDEN = "••••"

    fun fenceLanguage(path: String): String {
        val name = path.replace('\\', '/').substringAfterLast('/').lowercase()
        val dot = name.lastIndexOf('.')
        return when {
            dot > 0 && dot < name.length - 1 -> name.substring(dot + 1)
            name.startsWith(".") && name.length > 1 -> name.substring(1)
            else -> "text"
        }
    }

    private fun attribute(value: String) = value.replace("&", "&amp;").replace("\"", "&quot;").replace("<", "&lt;").replace(">", "&gt;")
}

/** The thread whose unsent message takes comments on lines of the open file. */
@Stable
internal class FileLineCommentTarget(private val drafts: ThreadDraftStore, private val threadKey: String) {
    fun add(path: String, lines: List<FileLineItem>, comment: String) {
        DiffReviewCommentDispatcher.appendToDraft(drafts, threadKey, FileLineComment.format(path, lines, comment), emptyList())
    }
}

/** Null for a project's files: a comment needs a thread to go to. */
internal val LocalFileLineComments = compositionLocalOf<FileLineCommentTarget?> { null }

@Composable
internal fun rememberFileLineComments(coreClient: GoatCoreClient, threadId: String?, target: () -> LiveFilesTarget): FileLineCommentTarget? {
    val context = LocalContext.current
    return remember(context, coreClient, threadId) {
        if (threadId == null) return@remember null
        val drafts = threadDraftStoreFor(context, coreClient) ?: return@remember null
        val scoped = HostScopedThreadId.parse(threadId, target().environmentId.orEmpty())
        FileLineCommentTarget(drafts, coreClient.threadKey(scoped.environmentId, scoped.threadId))
    }
}

/** The lines the person picked by their numbers. A second line ends the range, and the only picked line again takes it back. */
internal data class FileLineRange(val anchor: Int, val end: Int) {
    val first: Int get() = minOf(anchor, end)
    val last: Int get() = maxOf(anchor, end)
    operator fun contains(line: Int): Boolean = line in first..last

    companion object {
        fun tap(current: FileLineRange?, line: Int): FileLineRange? = when {
            current == null -> FileLineRange(line, line)
            current.first == line && current.last == line -> null
            else -> current.copy(end = line)
        }
    }
}

/** "Comment on L3 to L5" over the lines, and the sheet that takes the words. */
@Composable
internal fun FileLineCommentBar(path: String, lines: List<FileLineItem>, range: FileLineRange, target: FileLineCommentTarget, onDone: () -> Unit) {
    val picked = lines.filter { it.lineNumber in range }
    if (picked.isEmpty()) return
    var isWriting by rememberSaveable(path) { mutableStateOf(false) }
    var words by rememberSaveable(path) { mutableStateOf("") }
    val colors = GoatTheme.colors
    Row(
        Modifier.fillMaxWidth().background(colors.card).padding(horizontal = 12.dp, vertical = 6.dp).testTag("file_line_comment_bar"),
        horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(FileLineComment.rangeLabel(picked.first().lineNumber, picked.last().lineNumber), style = GoatTokens.TabularNumericStyle, color = colors.foregroundMuted, modifier = Modifier.weight(1f))
        GoatPillButton(stringResource(R.string.action_cancel), onClick = onDone)
        GoatPillButton(stringResource(R.string.b26_file_comment), onClick = { isWriting = true })
    }
    if (isWriting) {
        ReviewAddCommentModalSheet(
            target = remember(path, picked) { diffTarget(path, picked) }, commentText = words, onCommentTextChange = { words = it },
            onDismiss = { isWriting = false },
            onSubmit = {
                if (words.isNotBlank()) {
                    target.add(path, picked, words)
                    words = ""
                    isWriting = false
                    onDone()
                }
            },
        )
    }
}

/** What the comment sheet of the review draws for the picked lines. */
private fun diffTarget(path: String, lines: List<FileLineItem>): DiffLineCommentTarget {
    val rows = lines.map { DiffLineItem("file:$path:${it.lineNumber}", DiffLineKind.CONTEXT, it.lineNumber, it.lineNumber, it.text) }
    return DiffLineCommentTarget(path, rows.first(), rows, startIndex = lines.first().lineNumber - 1)
}
