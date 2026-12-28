package si.goat.mobile.features.devtools.files

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.DisableSelection
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.WrapText
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Tag
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.rememberGuardedClipboard
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.FileLineItem
import si.goat.mobile.features.devtools.FilePreviewResult
import si.goat.mobile.features.richcontent.code.SyntaxHighlighter
import si.goat.mobile.features.richcontent.code.resolveHighlightLanguage

/** The text of the open file as the host sent it. [truncated] when the file goes on after it. */
data class WorkspaceFileText(val text: String, val truncated: Boolean)

/** The part of a file a rendered preview draws, and whether the file goes on after it. */
internal fun renderedPart(file: WorkspaceFileText, maxChars: Int = MAX_RENDERED_CHARS): WorkspaceFileText {
    if (file.text.length <= maxChars) return file
    val lineEnd = file.text.lastIndexOf('\n', maxChars)
    return WorkspaceFileText(file.text.substring(0, if (lineEnd > 0) lineEnd else maxChars), truncated = true)
}

/** What "Copy contents" puts on the clipboard; null when only a page is here, or it is more than a clipboard takes. */
internal fun copyableText(preview: FilePreviewResult, file: WorkspaceFileText?): String? {
    val slice = preview.slice
    val text = when {
        preview.isBinaryBlocked -> null
        file != null -> file.text
        slice != null && slice.startLine <= 1 && !slice.hasMore -> slice.lines.joinToString("\n") { it.text }
        else -> null
    }
    return text?.takeIf { it.isNotEmpty() && it.length <= MAX_CLIPBOARD_CHARS && it.toByteArray().size <= MAX_CLIPBOARD_BYTES }
}

/** [text] with the characters of the current match inverted, which reads in every palette. */
private fun markMatch(text: AnnotatedString, range: IntRange, background: Color, foreground: Color): AnnotatedString {
    val end = (range.last + 1).coerceAtMost(text.length)
    if (range.first >= end) return text
    return buildAnnotatedString {
        append(text)
        addStyle(SpanStyle(color = foreground, background = background), range.first, end)
    }
}

internal const val MAX_RENDERED_CHARS = 512 * 1024

/** A clipboard entry travels in one binder call, which holds about 1 MB. Before Android 11 a character takes two bytes there. */
internal const val MAX_CLIPBOARD_CHARS = 400_000

/** Newer versions send UTF-8, where a Hangul syllable takes three bytes. */
internal const val MAX_CLIPBOARD_BYTES = 800_000

/** Word wrap and copy for the open file. Wrap is offered where source lines are drawn. */
@Composable
internal fun FileSourceMenu(
    path: String,
    contents: String?,
    truncated: Boolean,
    wordWrap: Boolean,
    onToggleWordWrap: (() -> Unit)?,
    tools: FilePreviewTools? = null,
) {
    val colors = GoatTheme.colors
    val clipboard = rememberGuardedClipboard()
    var open by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = { open = true }, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
            Icon(Icons.Rounded.MoreVert, contentDescription = stringResource(R.string.b22_files_actions), tint = colors.foregroundMuted)
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }, containerColor = colors.card) {
            tools?.onEdit?.let { edit ->
                MenuItem(stringResource(R.string.b25_files_edit), Icons.Rounded.Edit) { open = false; edit() }
            }
            if (tools != null) {
                MenuItem(stringResource(R.string.b25_files_find), Icons.Rounded.Search) { open = false; tools.onFind() }
                MenuItem(stringResource(R.string.b25_files_go_to_line), Icons.Rounded.Tag) { open = false; tools.onGoToLine() }
            }
            if (onToggleWordWrap != null) {
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.b22_files_word_wrap), color = colors.foreground) },
                    leadingIcon = { Icon(Icons.AutoMirrored.Rounded.WrapText, contentDescription = null, tint = colors.foregroundMuted) },
                    trailingIcon = if (wordWrap) {
                        { Icon(Icons.Rounded.Check, contentDescription = null, tint = colors.foreground) }
                    } else {
                        null
                    },
                    onClick = { open = false; onToggleWordWrap() },
                    modifier = Modifier.semantics { selected = wordWrap },
                )
            }
            CopyItem(stringResource(R.string.b22_files_copy_path)) { open = false; clipboard.setText(AnnotatedString(path)) }
            if (contents != null) {
                CopyItem(stringResource(if (truncated) R.string.b22_files_copy_shown else R.string.b22_files_copy_contents)) {
                    open = false
                    clipboard.setText(AnnotatedString(contents))
                }
            }
        }
    }
}

@Composable
private fun CopyItem(label: String, onClick: () -> Unit) = MenuItem(label, Icons.Rounded.ContentCopy, onClick)

@Composable
private fun MenuItem(label: String, icon: ImageVector, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    DropdownMenuItem(
        text = { Text(label, color = colors.foreground) },
        leadingIcon = { Icon(icon, contentDescription = null, tint = colors.foregroundMuted) },
        onClick = onClick,
    )
}

/** One page of source. Its text can be selected; the line numbers stay out of the selection. */
@Composable
internal fun FileSourceLines(
    path: String,
    lines: List<FileLineItem>,
    highlightedLine: Int?,
    wordWrap: Boolean,
    match: FileFindMatch? = null,
) {
    val colors = GoatTheme.colors
    val language = remember(path) { resolveHighlightLanguage(path = path) }
    val joined = remember(lines) { lines.joinToString("\n") { it.text } }
    val highlighted = remember(joined, language, colors.isDark) {
        SyntaxHighlighter.highlightLines(code = joined, language = language, isDark = colors.isDark)
    }
    val comments = LocalFileLineComments.current
    var picked by remember(path, lines) { mutableStateOf<FileLineRange?>(null) }
    val pickLabel = stringResource(R.string.b26_file_pick_line)
    picked?.let { range -> if (comments != null) FileLineCommentBar(path, lines, range, comments, onDone = { picked = null }) }
    SelectionContainer {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.groupedCard)
                .then(if (wordWrap) Modifier else Modifier.horizontalScroll(rememberScrollState()))
                .padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            lines.forEachIndexed { index, line ->
                val marked = (highlightedLine != null && line.lineNumber == highlightedLine) || picked?.contains(line.lineNumber) == true
                Row(
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = when {
                        marked -> Modifier.fillMaxWidth().background(colors.navSelectedIndicator, RoundedCornerShape(4.dp))
                        wordWrap -> Modifier.fillMaxWidth()
                        else -> Modifier
                    },
                ) {
                    DisableSelection {
                        Text(
                            text = line.lineNumber.toString(),
                            style = GoatTokens.MonoStyle,
                            color = if (marked) colors.foreground else colors.foregroundMuted,
                            fontWeight = if (marked) FontWeight.SemiBold else FontWeight.Normal,
                            textAlign = TextAlign.End,
                            modifier = Modifier.width(38.dp).then(
                                if (comments == null) Modifier
                                else Modifier.clickable(onClickLabel = pickLabel) { picked = FileLineRange.tap(picked, line.lineNumber) },
                            ),
                        )
                    }
                    val source = highlighted.getOrNull(index) ?: AnnotatedString(line.text)
                    Text(
                        text = if (match?.line == line.lineNumber) markMatch(source, match.range, colors.foreground, colors.card) else source,
                        style = GoatTokens.MonoStyle,
                        color = colors.foreground,
                        softWrap = wordWrap,
                        modifier = if (wordWrap) Modifier.weight(1f) else Modifier,
                    )
                }
            }
        }
    }
}
