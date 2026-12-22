package si.goat.mobile.features.notes

import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setText
import androidx.compose.ui.semantics.textSelectionRange
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import kotlin.math.abs
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.richcontent.media.MarkdownImageRef
import si.goat.mobile.features.richcontent.media.markdownImageFallbackLabel
import si.goat.mobile.features.richcontent.media.parseMarkdownImageMatches

internal enum class NoteLiveStyle { HEADING_1, HEADING_2, HEADING_3, BOLD, ITALIC, STRIKE, CODE, LINK, QUOTE, DONE, MUTED }

internal data class NoteLiveSpan(val start: Int, val end: Int, val style: NoteLiveStyle)

/** Something a tap acts on without moving the cursor, at [start] until [end] in the displayed text. */
internal sealed interface NoteLiveTarget {
    val start: Int
    val end: Int

    data class Checkbox(override val start: Int, override val end: Int, val slot: NoteCheckboxSlot) : NoteLiveTarget
    data class Link(override val start: Int, override val end: Int, val href: String) : NoteLiveTarget
}

/** Markdown [source] as the live editor shows it, with the offsets between the two texts. */
internal class NoteLivePresentation(
    val source: String,
    val display: String,
    val spans: List<NoteLiveSpan>,
    val targets: List<NoteLiveTarget>,
    private val sourceToDisplay: IntArray,
    private val displayToSource: IntArray,
    private val displayToSourceEnd: IntArray,
) : OffsetMapping {
    override fun originalToTransformed(offset: Int): Int = sourceToDisplay[offset.coerceIn(0, source.length)]
    override fun transformedToOriginal(offset: Int): Int = displayToSource[offset.coerceIn(0, display.length)]

    /**
     * The source after an accessibility service replaced the displayed text with [text]. The edit may clear the note or
     * replace text that shows exactly as it is written. Null otherwise: the service cannot see the hidden marks, link
     * addresses and images the edit would remove.
     */
    fun withDisplayedText(text: String): TextFieldValue? {
        if (text.isEmpty()) return TextFieldValue("")
        val prefix = display.commonPrefixWith(text).length
        val kept = display.substring(prefix).commonSuffixWith(text.substring(prefix)).length
        val from = displayToSource[prefix]
        val end = display.length - kept
        val inserted = text.substring(prefix, text.length - kept)
        val to = if (end > prefix) displayToSourceEnd[end - 1] else from
        // Two displayed characters that end at the same source offset belong to one label.
        val splitsLabel = prefix in 1 until display.length && displayToSourceEnd[prefix - 1] == displayToSourceEnd[prefix]
        if (splitsLabel || to < from || source.substring(from, to).replace("\r", "") != display.substring(prefix, end)) return null
        // Deleting everything between two hidden marks would leave the marks behind.
        val emptiesMarks = inserted.isEmpty() && from > (displayToSourceEnd.getOrNull(prefix - 1) ?: 0) && displayToSource[end] > to
        if (emptiesMarks) return null
        val updated = source.replaceRange(from, to, inserted)
        return TextFieldValue(updated, TextRange(from + inserted.length))
    }
}

/** Longer notes show their plain source in the live editor, so typing stays quick. */
internal const val NOTE_LIVE_MAX_CHARS = 30_000
private const val NOTE_LIVE_MAX_INLINE_LINE = 2_000

/** The full lines [selection] touches; their markdown marks stay visible while they are edited. */
internal fun noteLiveRevealedLines(text: String, selection: TextRange): TextRange {
    val start = if (selection.min == 0) 0 else text.lastIndexOf('\n', selection.min - 1) + 1
    val end = text.indexOf('\n', selection.max).let { if (it == -1) text.length else it }
    return TextRange(start, end)
}

/**
 * Formats markdown for editing like RN `note-editor-live-preview.ts`: marks are hidden and text is styled, except on
 * the [revealed] lines, which keep their marks. Pass null while the editor has no focus. The source never changes.
 */
internal fun buildNoteLivePresentation(source: String, revealed: TextRange?): NoteLivePresentation =
    NoteLiveBuilder(source, revealed).build()

private const val MASK = '\u0000'
private const val WORD = "\\p{L}\\p{N}_"
private val ESCAPE_REGEX = Regex("\\\\[\\\\`*_~\\[\\]()!#>+-]")
private val CODE_REGEX = Regex("(?<!`)(`+)(?!`)(.+?)(?<!`)\\1(?!`)")
private val LINK_REGEX =
    Regex("\\[([^\\[\\]]+)]\\(\\s*<?([^\\s()<>]+(?:\\([^\\s()]*\\)[^\\s()<>]*)*)>?(?:\\s+(?:\"[^\"]*\"|'[^']*'))?\\s*\\)")
private val URL_REGEX = Regex("https?://[^\\s<>()\u0000]+")
private val ESCAPED_CHARACTER_REGEX = Regex("\\\\(\\p{Punct})")
private val EMPHASIS = listOf(
    Regex("(\\*\\*)(?=\\S)(.+?)(?<=\\S)\\*\\*(?!\\*)") to NoteLiveStyle.BOLD,
    Regex("(?<![$WORD])(__)(?=\\S)(.+?)(?<=\\S)__(?![$WORD])") to NoteLiveStyle.BOLD,
    Regex("(~~)(?=\\S)(.+?)(?<=\\S)~~") to NoteLiveStyle.STRIKE,
    Regex("(?<!\\*)(\\*)(?=[^\\s*])([^*]+?)(?<=[^\\s*])\\*(?!\\*)") to NoteLiveStyle.ITALIC,
    Regex("(?<![$WORD])(_)(?=[^\\s_])(.+?)(?<=[^\\s_])_(?![$WORD])") to NoteLiveStyle.ITALIC,
)
private val LIVE_HEADING_REGEX = Regex("^\\s{0,3}(#{1,6})[ \\t]+(?=\\S)")
private val LIVE_QUOTE_REGEX = Regex("^\\s{0,3}>[ \\t]?")
private val LIVE_BULLET_REGEX = Regex("^([ \\t]*)[-*+](?=[ \\t]+\\S)")
private val LIVE_RULE_REGEX = Regex("^\\s*(?:---+|\\*\\*\\*+|___+)\\s*$")

private class NoteLiveBuilder(private val source: String, private val revealed: TextRange?) {
    private class Replacement(val end: Int, val text: String)
    private class SourceTarget(val start: Int, val end: Int, val href: String?, val slot: NoteCheckboxSlot?)

    private val hidden = BooleanArray(source.length)
    private val replacements = HashMap<Int, Replacement>()
    private val styles = mutableListOf<NoteLiveSpan>()
    private val targets = mutableListOf<SourceTarget>()

    fun build(): NoteLivePresentation {
        for (index in 0 until source.length - 1) {
            if (source[index] == '\r' && source[index + 1] == '\n') hidden[index] = true
        }
        if (source.length <= NOTE_LIVE_MAX_CHARS) formatLines()
        return assemble()
    }

    private fun formatLines() {
        val tasks = parseNoteCheckboxes(source).associateBy { it.lineStart }
        var fence: String? = null
        var start = 0
        while (start <= source.length) {
            val newline = source.indexOf('\n', start)
            val lineEnd = if (newline == -1) source.length else newline
            val end = if (lineEnd > start && source[lineEnd - 1] == '\r') lineEnd - 1 else lineEnd
            val line = source.substring(start, end)
            val marker = FENCE_REGEX.find(line)?.groupValues?.get(1)
            val open = fence
            when {
                marker != null && open == null -> {
                    fence = marker
                    style(start, end, NoteLiveStyle.MUTED)
                }
                marker != null && open != null && marker[0] == open[0] && marker.length >= open.length -> {
                    fence = null
                    style(start, end, NoteLiveStyle.MUTED)
                }
                open != null -> style(start, end, NoteLiveStyle.CODE)
                else -> formatLine(line, start, tasks[start])
            }
            if (newline == -1) break
            start = newline + 1
        }
    }

    private fun formatLine(line: String, start: Int, task: NoteCheckboxSlot?) {
        val end = start + line.length
        val shown = revealed != null && start <= revealed.max && end >= revealed.min
        if (LIVE_RULE_REGEX.matches(line)) {
            style(start, end, NoteLiveStyle.MUTED)
            return
        }
        val heading = LIVE_HEADING_REGEX.find(line)
        val quote = LIVE_QUOTE_REGEX.find(line)
        val bullet = LIVE_BULLET_REGEX.find(line)
        var contentStart = start
        when {
            task != null -> {
                val boxEnd = task.offset + 2
                val lineIndent = start + line.length - line.trimStart().length
                // An ordered item keeps its number in front of the box.
                val boxStart = if (source[lineIndent].isDigit()) task.offset - 1 else lineIndent
                if (!shown) {
                    replacements[boxStart] = Replacement(boxEnd, if (task.checked) "☑" else "☐")
                    targets += SourceTarget(boxStart, boxEnd, href = null, slot = task)
                }
                contentStart = boxEnd
                if (task.checked) style(minOf(boxEnd + 1, end), end, NoteLiveStyle.DONE)
            }
            heading != null -> {
                contentStart = start + heading.value.length
                val level = when (heading.groupValues[1].length) {
                    1 -> NoteLiveStyle.HEADING_1
                    2 -> NoteLiveStyle.HEADING_2
                    else -> NoteLiveStyle.HEADING_3
                }
                style(start, end, level)
                hide(start, contentStart, shown)
            }
            quote != null -> {
                contentStart = start + quote.value.length
                style(contentStart, end, NoteLiveStyle.QUOTE)
                hide(start, contentStart, shown)
            }
            bullet != null -> {
                contentStart = start + bullet.value.length
                if (!shown) replacements[contentStart - 1] = Replacement(contentStart, "•")
            }
        }
        if (end - contentStart <= NOTE_LIVE_MAX_INLINE_LINE) formatInline(contentStart, end, shown)
    }

    /** Styles one line's inline markdown. What a step has read is masked, so later steps cannot match inside it. */
    private fun formatInline(from: Int, to: Int, shown: Boolean) {
        val text = source.substring(from, to)
        val left = text.toCharArray()
        fun mask(range: IntRange) = range.forEach { left[it] = MASK }

        for (image in parseMarkdownImageMatches(text)) {
            val label = noteImageLabel(image.ref)
            val start = from + image.range.first
            val end = from + image.range.last + 1
            if (!shown && label.isNotEmpty()) {
                replacements[start] = Replacement(end, label)
                targets += SourceTarget(start, end, image.ref.source, slot = null)
            }
            style(start, end, NoteLiveStyle.LINK)
            mask(image.range)
        }
        ESCAPE_REGEX.findAll(String(left)).forEach { mask(it.range) }
        for (code in CODE_REGEX.findAll(String(left))) {
            val inner = code.groups[2]!!.range
            style(from + inner.first, from + inner.last + 1, NoteLiveStyle.CODE)
            hideAround(code.range, inner, from, shown)
            mask(code.range)
        }
        val linkLabels = mutableListOf<IntRange>()
        for (link in LINK_REGEX.findAll(String(left))) {
            val label = link.groups[1]!!.range
            linkLabels += label
            style(from + label.first, from + label.last + 1, NoteLiveStyle.LINK)
            hideAround(link.range, label, from, shown)
            if (!shown) {
                val href = text.substring(link.groups[2]!!.range).replace(ESCAPED_CHARACTER_REGEX, "$1")
                targets += SourceTarget(from + label.first, from + label.last + 1, href, slot = null)
            }
            mask(link.range.first until label.first)
            mask(label.last + 1..link.range.last)
        }
        for (url in URL_REGEX.findAll(String(left))) {
            val href = url.value.trimEnd('.', ',', ';', ':', '!', '?', '"', '\'', '*', '_', '~')
            val start = from + url.range.first
            style(start, start + href.length, NoteLiveStyle.LINK)
            // An address used as a link's label already opens that link.
            if (!shown && linkLabels.none { url.range.first in it }) {
                targets += SourceTarget(start, start + href.length, href, slot = null)
            }
            mask(url.range.first until url.range.first + href.length)
        }
        for ((regex, emphasis) in EMPHASIS) {
            for (match in regex.findAll(String(left))) {
                val inner = match.groups[2]!!.range
                style(from + inner.first, from + inner.last + 1, emphasis)
                hideAround(match.range, inner, from, shown)
                mask(match.range.first until inner.first)
                mask(inner.last + 1..match.range.last)
            }
        }
    }

    private fun hideAround(outer: IntRange, inner: IntRange, from: Int, shown: Boolean) {
        hide(from + outer.first, from + inner.first, shown)
        hide(from + inner.last + 1, from + outer.last + 1, shown)
    }

    private fun hide(start: Int, end: Int, shown: Boolean) {
        if (!shown) hidden.fill(true, start, end)
    }

    private fun style(start: Int, end: Int, style: NoteLiveStyle) {
        if (start < end) styles += NoteLiveSpan(start, end, style)
    }

    private fun assemble(): NoteLivePresentation {
        val display = StringBuilder(source.length)
        val toDisplay = IntArray(source.length + 1)
        val toSource = ArrayList<Int>(source.length + 1)
        val toSourceEnd = ArrayList<Int>(source.length)
        var index = 0
        while (index < source.length) {
            val replacement = replacements[index]
            if (replacement != null) {
                toDisplay[index] = display.length
                for (inside in index + 1 until replacement.end) toDisplay[inside] = display.length + replacement.text.length
                for (at in replacement.text.indices) {
                    toSource += if (at == 0) index else replacement.end
                    toSourceEnd += replacement.end
                }
                display.append(replacement.text)
                index = replacement.end
                continue
            }
            toDisplay[index] = display.length
            if (!hidden[index]) {
                // The cursor goes in front of a whole CRLF, never between its two characters.
                val beforeBreak = source[index] == '\n' && index > 0 && source[index - 1] == '\r'
                toSource += if (beforeBreak) index - 1 else index
                toSourceEnd += index + 1
                display.append(source[index])
            }
            index += 1
        }
        toDisplay[source.length] = display.length
        toSource += source.length
        return NoteLivePresentation(
            source = source,
            display = display.toString(),
            spans = styles.mapNotNull { span ->
                val start = toDisplay[span.start]
                val end = toDisplay[span.end]
                if (start < end) NoteLiveSpan(start, end, span.style) else null
            },
            targets = targets.mapNotNull { target ->
                val start = toDisplay[target.start]
                val end = toDisplay[target.end]
                when {
                    start >= end -> null
                    target.slot != null -> NoteLiveTarget.Checkbox(start, end, target.slot)
                    else -> target.href?.let { NoteLiveTarget.Link(start, end, it) }
                }
            },
            sourceToDisplay = toDisplay,
            displayToSource = toSource.toIntArray(),
            displayToSourceEnd = toSourceEnd.toIntArray(),
        )
    }
}

/** What a note shows for an image it cannot draw in place. */
internal fun noteImageLabel(image: MarkdownImageRef): String =
    playableMediaLabel(image.source, image.alt) ?: markdownImageFallbackLabel(image, defaultLabel = "")

private val ANY_BREAK_REGEX = Regex("\r\n|\r|\n")

/**
 * Keeps the line breaks of a note when text is typed, pasted or deleted in the live editor, and continues lists on
 * Enter (RN `note-editor-state.ts:38-63, 200-231`). [previous] is the text before the edit; [sessionBreak] is the line
 * break the note had earlier in this session, for a text that has none left.
 */
internal fun adaptNoteLiveInput(previous: String, next: TextFieldValue, sessionBreak: String = "\n"): TextFieldValue {
    if (previous == next.text) return next
    val support = noteEditorSupport(previous) as? NoteEditorSupport.Live ?: return next
    val lineBreak = if ('\n' in previous) support.lineBreak else sessionBreak
    val normalized = keepLineBreaks(previous, next, lineBreak)
    return continueNoteList(previous, normalized, lineBreak) ?: normalized
}

private fun keepLineBreaks(previous: String, next: TextFieldValue, lineBreak: String): TextFieldValue {
    val text = next.text
    fun splitsBreak(value: String, at: Int) = at in 1 until value.length && value[at - 1] == '\r' && value[at] == '\n'
    var from = previous.commonPrefixWith(text).length
    if (splitsBreak(previous, from) || splitsBreak(text, from)) from -= 1
    var kept = previous.substring(from).commonSuffixWith(text.substring(from)).length
    if (splitsBreak(previous, previous.length - kept) || splitsBreak(text, text.length - kept)) kept -= 1
    val removed = previous.substring(from, previous.length - kept)
    val inserted = text.substring(from, text.length - kept)
    // Deleting one half of a CRLF deletes the line break.
    val halfBreakLeft = removed == "\r\n" && inserted.length == 1 && ANY_BREAK_REGEX.matches(inserted)
    val replacement = if (halfBreakLeft) "" else inserted.replace(ANY_BREAK_REGEX, lineBreak)
    if (replacement == inserted) return next
    fun moved(offset: Int): Int = when {
        offset <= from -> offset
        offset >= from + inserted.length -> offset + replacement.length - inserted.length
        halfBreakLeft -> from
        else -> from + inserted.substring(0, offset - from).replace(ANY_BREAK_REGEX, lineBreak).length
    }
    return TextFieldValue(
        text = text.substring(0, from) + replacement + text.substring(text.length - kept),
        selection = TextRange(moved(next.selection.start), moved(next.selection.end)),
    )
}

private fun continueNoteList(previous: String, next: TextFieldValue, lineBreak: String): TextFieldValue? {
    val cursor = next.selection.end
    val enterAt = cursor - lineBreak.length
    if (!next.selection.collapsed || enterAt < 0 || next.text.length != previous.length + lineBreak.length) return null
    if (!next.text.startsWith(lineBreak, enterAt) || next.text.removeRange(enterAt, cursor) != previous) return null
    val lineStart = if (enterAt == 0) 0 else previous.lastIndexOf('\n', enterAt - 1) + 1
    val lineEnd = previous.indexOf(lineBreak, enterAt).let { if (it == -1) previous.length else it }
    val line = previous.substring(lineStart, lineEnd)
    val item = NOTE_LIST_PREFIX_REGEX.find(line) ?: return null
    if (enterAt < lineStart + item.value.length || isInsideNoteFence(previous, lineStart)) return null
    if (line.length == item.value.length && enterAt == lineEnd) {
        return TextFieldValue(previous.removeRange(lineStart, lineEnd), TextRange(lineStart))
    }
    val (indent, marker, number, delimiter, space, task) = item.destructured
    val nextMarker = if (number.isEmpty()) marker else "${number.toLong() + 1}$delimiter"
    val prefix = indent + nextMarker + space + if (task.isEmpty()) "" else "[ ] "
    return TextFieldValue(
        text = next.text.substring(0, cursor) + prefix + next.text.substring(cursor),
        selection = TextRange(cursor + prefix.length),
    )
}

private fun isInsideNoteFence(text: String, lineStart: Int): Boolean {
    var fence: String? = null
    for (line in text.substring(0, lineStart).lineSequence()) {
        val marker = FENCE_REGEX.find(line)?.groupValues?.get(1) ?: continue
        val open = fence
        if (open == null) fence = marker else if (marker[0] == open[0] && marker.length >= open.length) fence = null
    }
    return fence != null
}

/** Where the edit from [before] to [after] ends in [after], so undo and redo leave the cursor at the change. */
internal fun noteChangeEnd(before: String, after: String): Int {
    val prefix = before.commonPrefixWith(after).length
    return after.length - before.substring(prefix).commonSuffixWith(after.substring(prefix)).length
}

private class NoteLiveTransformation(
    private val presentation: NoteLivePresentation,
    colors: GoatColorTokens,
    typography: Typography,
) : VisualTransformation {
    private val formatted = AnnotatedString(
        text = presentation.display,
        spanStyles = presentation.spans.map { span ->
            AnnotatedString.Range(spanStyle(span.style, colors, typography), span.start, span.end)
        },
    )

    override fun filter(text: AnnotatedString): TransformedText =
        if (text.text == presentation.source) {
            TransformedText(formatted, presentation)
        } else {
            TransformedText(text, OffsetMapping.Identity)
        }

    private fun spanStyle(style: NoteLiveStyle, colors: GoatColorTokens, typography: Typography): SpanStyle = when (style) {
        NoteLiveStyle.HEADING_1 -> heading(typography.headlineSmall)
        NoteLiveStyle.HEADING_2 -> heading(typography.titleLarge)
        NoteLiveStyle.HEADING_3 -> heading(typography.titleMedium)
        NoteLiveStyle.BOLD -> SpanStyle(fontWeight = FontWeight.Bold)
        NoteLiveStyle.ITALIC -> SpanStyle(fontStyle = FontStyle.Italic)
        NoteLiveStyle.STRIKE -> SpanStyle(textDecoration = TextDecoration.LineThrough)
        NoteLiveStyle.CODE -> SpanStyle(fontFamily = FontFamily.Monospace, background = colors.groupedCard)
        NoteLiveStyle.LINK -> SpanStyle(color = colors.link, textDecoration = TextDecoration.Underline)
        NoteLiveStyle.QUOTE -> SpanStyle(color = colors.foregroundMuted, fontStyle = FontStyle.Italic)
        NoteLiveStyle.DONE -> SpanStyle(color = colors.foregroundMuted, textDecoration = TextDecoration.LineThrough)
        NoteLiveStyle.MUTED -> SpanStyle(color = colors.foregroundMuted)
    }

    private fun heading(style: TextStyle) =
        SpanStyle(fontSize = style.fontSize, fontWeight = style.fontWeight, letterSpacing = style.letterSpacing)
}

/**
 * Formatted note editing on the same markdown text as the source editor. The field always holds the note's exact
 * markdown; only its display is formatted, so drafts, autosave, undo and the source view see one text.
 * Turning [formatted] off shows the raw markdown in the same field, which keeps focus, cursor and keyboard.
 */
@Composable
internal fun NoteLiveEditor(
    value: TextFieldValue,
    onValueChange: (TextFieldValue) -> Unit,
    onToggleCheckbox: (NoteCheckboxSlot) -> Unit,
    onOpenLink: (String) -> Unit,
    enabled: Boolean,
    formatted: Boolean,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val typography = MaterialTheme.typography
    var focused by remember { mutableStateOf(false) }
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    val revealed = if (focused && formatted) noteLiveRevealedLines(value.text, value.selection) else null
    val presentation = remember(value.text, revealed, formatted) {
        if (formatted) buildNoteLivePresentation(value.text, revealed) else null
    }
    val transformation = remember(presentation, colors, typography) {
        presentation?.let { NoteLiveTransformation(it, colors, typography) } ?: VisualTransformation.None
    }
    val currentPresentation by rememberUpdatedState(presentation)
    val currentToggle by rememberUpdatedState(onToggleCheckbox)
    val currentOpenLink by rememberUpdatedState(onOpenLink)
    val currentEnabled by rememberUpdatedState(enabled)
    val sessionBreak = remember { arrayOf("\n") }
    if ('\n' in value.text) (noteEditorSupport(value.text) as? NoteEditorSupport.Live)?.let { sessionBreak[0] = it.lineBreak }
    fun edit(next: TextFieldValue) = onValueChange(adaptNoteLiveInput(value.text, next, sessionBreak[0]))
    val context = LocalContext.current
    val actionTargets = presentation?.let { shown ->
        val cursor = shown.originalToTransformed(value.selection.end)
        shown.targets.filter { enabled || it is NoteLiveTarget.Link }
            .sortedBy { abs(it.start - cursor) }
            .take(MAX_ACCESSIBILITY_ACTIONS)
            .sortedBy { it.start }
    }.orEmpty()
    val actions = remember(presentation, actionTargets) {
        val names = presentation?.let(::noteLiveActionNames).orEmpty()
        actionTargets.map { target ->
            val name = names.getValue(target)
            when (target) {
                is NoteLiveTarget.Checkbox -> CustomAccessibilityAction(
                    label = context.getString(
                        if (target.slot.checked) R.string.a8_notes_checkbox_checked else R.string.a8_notes_checkbox_unchecked,
                        name,
                    ),
                ) { currentToggle(target.slot).let { true } }
                is NoteLiveTarget.Link -> CustomAccessibilityAction(label = name) { currentOpenLink(target.href).let { true } }
            }
        }
    }

    NoteMarkdownEditor(
        value = value,
        onValueChange = ::edit,
        enabled = enabled,
        modifier = modifier
            .onFocusChanged { focused = it.isFocused }
            .semantics {
                customActions = actions
                // The field reads as formatted text, so its cursor and text set through accessibility are in that text too.
                if (presentation != null) {
                    textSelectionRange = TextRange(
                        presentation.originalToTransformed(value.selection.start),
                        presentation.originalToTransformed(value.selection.end),
                    )
                    if (enabled) setText { presentation.withDisplayedText(it.text)?.let(::edit) != null }
                }
            },
        // Headings are taller than the body, so each line takes the height its own text needs.
        textStyle = typography.bodyLarge.copy(lineHeight = TextUnit.Unspecified),
        visualTransformation = transformation,
        onTextLayout = { layout = it },
        textModifier = Modifier.pointerInput(Unit) {
            awaitEachGesture {
                val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                val target = currentPresentation?.let { shown ->
                    layout?.let { noteLiveTargetAt(shown, it, down.position, BOX_REACH.toPx()) }
                }
                if (target == null || (target is NoteLiveTarget.Checkbox && !currentEnabled)) return@awaitEachGesture
                // The field must not take focus or move its cursor for a tap on a box or link.
                down.consume()
                val up = withTimeoutOrNull(viewConfiguration.longPressTimeoutMillis) {
                    waitForUpOrCancellation(PointerEventPass.Initial)
                } ?: return@awaitEachGesture
                up.consume()
                if ((up.position - down.position).getDistance() > viewConfiguration.touchSlop) return@awaitEachGesture
                when (target) {
                    is NoteLiveTarget.Checkbox -> currentToggle(target.slot)
                    is NoteLiveTarget.Link -> currentOpenLink(target.href)
                }
            }
        },
    )
}

/** Compose throws when one field has 32 or more custom actions; the ones nearest the cursor are offered. */
private const val MAX_ACCESSIBILITY_ACTIONS = 31

/**
 * A name of its own for every target, since Compose runs the first action with the chosen label. Repeated texts are
 * numbered in document order, so neither the action limit nor checking a box changes a name.
 */
internal fun noteLiveActionNames(presentation: NoteLivePresentation): Map<NoteLiveTarget, String> {
    val used = HashSet<String>()
    val next = HashMap<String, Int>()
    return presentation.targets.sortedBy { it.start }.associateWith { target ->
        val text = when (target) {
            is NoteLiveTarget.Checkbox -> target.slot.label
            is NoteLiveTarget.Link -> presentation.display.substring(target.start, target.end)
        }
        // Counting on from the last number keeps a long list of equal items quick.
        var number = next[text] ?: 1
        var name = if (number == 1) text else "$text ($number)"
        while (!used.add(name)) name = "$text (${++number})"
        next[text] = number + 1
        name
    }
}

/** Extra width around a checkbox that still toggles it. */
private val BOX_REACH = 12.dp

internal fun noteLiveTargetAt(
    presentation: NoteLivePresentation,
    layout: TextLayoutResult,
    position: Offset,
    boxReach: Float,
): NoteLiveTarget? {
    // A layout from before the latest edit has other offsets.
    if (layout.layoutInput.text.text != presentation.display) return null
    return presentation.targets.firstOrNull { target ->
        (target.start until target.end).any { offset ->
            val box = layout.getBoundingBox(offset)
            val reach = if (target is NoteLiveTarget.Checkbox) boxReach else 0f
            position.y >= box.top && position.y < box.bottom &&
                position.x >= box.left - reach && position.x < box.right + reach
        }
    }
}
