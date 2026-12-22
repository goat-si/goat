package si.goat.mobile.features.notes

import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.core.media.DirectDiskRichMediaHost
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.media.MediaBinaryPayload
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.richcontent.media.parseMarkdownImageMatches

data class NoteCheckboxSlot(
    val offset: Int,
    val lineStart: Int,
    val lineEnd: Int,
    val checked: Boolean,
    val label: String,
)

enum class NoteFormatCommand {
    BOLD,
    ITALIC,
    HEADING,
    BULLET,
    TASK,
}

/** A formatted text with the selection to keep: [anchor] to [cursor], equal when nothing is selected. */
data class NoteTextEdit(
    val text: String,
    val cursor: Int,
    val anchor: Int = cursor,
)

internal val FENCE_REGEX = Regex("^\\s{0,3}(`{3,}|~{3,})")
private val TASK_LINE_REGEX = Regex("^(\\s*(?:[-+*]|\\d{1,9}[.)])\\s+)\\[([ xX])\\](?:[ \\t]+(.*)|\\s*)$")

/**
 * Parses GFM task-list checkboxes outside fenced code blocks, capturing exact byte/char offsets
 * of the ` ` / `x` / `X` character for safe toggling (`note-markdown.ts`).
 */
fun parseNoteCheckboxes(markdown: String): List<NoteCheckboxSlot> {
    val slots = mutableListOf<NoteCheckboxSlot>()
    var inFence: String? = null
    var offset = 0
    val length = markdown.length
    while (offset <= length) {
        val nextNewline = markdown.indexOf('\n', offset)
        val lineEnd = if (nextNewline == -1) length else nextNewline
        val rawLine = markdown.substring(offset, lineEnd)
        val line = rawLine.removeSuffix("\r")

        val fenceMatch = FENCE_REGEX.find(line)
        if (fenceMatch != null) {
            val marker = fenceMatch.groupValues[1]
            if (inFence == null) {
                inFence = marker
            } else if (marker[0] == inFence[0] && marker.length >= inFence.length) {
                inFence = null
            }
        } else if (inFence == null) {
            val match = TASK_LINE_REGEX.matchEntire(line)
            if (match != null) {
                val prefix = match.groupValues[1]
                val mark = match.groupValues[2]
                val label = match.groupValues[3].trim()
                val markOffset = offset + prefix.length + 1 // character inside `[ ]`
                slots.add(
                    NoteCheckboxSlot(
                        offset = markOffset,
                        lineStart = offset,
                        lineEnd = lineEnd,
                        checked = mark.equals("x", ignoreCase = true),
                        label = label,
                    ),
                )
            }
        }

        if (nextNewline == -1) break
        offset = nextNewline + 1
    }
    return slots
}

/** Exact port of `packages/goat2-client/src/shared/noteMarkdown.ts` `toggleNoteCheckbox`. */
fun toggleNoteCheckbox(
    markdown: String,
    offset: Int,
    parsed: List<NoteCheckboxSlot>,
): String {
    val slot = parsed.find { it.offset == offset } ?: return markdown
    if (offset <= 0 || offset + 1 >= markdown.length) return markdown
    if (markdown[offset - 1] != '[' || markdown[offset + 1] != ']') return markdown
    val current = markdown[offset]
    if (current != ' ' && current != 'x' && current != 'X') return markdown
    val replacement = if (slot.checked) ' ' else 'x'
    return markdown.substring(0, offset) + replacement + markdown.substring(offset + 1)
}

/**
 * Applies one RN `NoteEditorToolbar` command to markdown source + selection. Commands toggle like RN
 * `note-editor-state.ts:75-178`: repeating one removes its marks, Heading cycles # to ### and back to text, and the
 * list commands act on every selected line.
 */
fun applyNoteFormatCommand(
    text: String,
    selectionStart: Int,
    selectionEnd: Int,
    command: NoteFormatCommand,
): NoteTextEdit {
    val start = selectionStart.coerceIn(0, text.length)
    val end = selectionEnd.coerceIn(start, text.length)
    return when (command) {
        NoteFormatCommand.BOLD -> toggleStarMark(text, start, end, size = 2)
        NoteFormatCommand.ITALIC -> toggleStarMark(text, start, end, size = 1)
        NoteFormatCommand.HEADING -> replaceInLines(text, start, end, touchedLines(text, start, end).map(::cycleHeading))
        NoteFormatCommand.BULLET -> replaceInLines(text, start, end, toggleBullets(touchedLines(text, start, end)))
        NoteFormatCommand.TASK -> replaceInLines(text, start, end, toggleTasks(touchedLines(text, start, end)))
    }
}

/** Three stars are bold and italic together, so a run carries italic when odd and bold from two up. */
private fun starRunHas(run: Int, size: Int): Boolean = if (size == 1) run % 2 == 1 else run >= 2

private fun toggleStarMark(text: String, start: Int, end: Int, size: Int): NoteTextEdit {
    val mark = "*".repeat(size)
    val before = text.substring(0, start).takeLastWhile { it == '*' }.length
    val after = text.substring(end).takeWhile { it == '*' }.length
    if (starRunHas(before, size) && starRunHas(after, size)) {
        val updated = text.removeRange(end, end + size).removeRange(start - size, start)
        return NoteTextEdit(updated, cursor = end - size, anchor = start - size)
    }
    val selected = text.substring(start, end)
    val leading = selected.takeWhile { it == '*' }.length
    val trailing = selected.takeLastWhile { it == '*' }.length
    if (selected.length > size * 2 && starRunHas(leading, size) && starRunHas(trailing, size)) {
        val inner = selected.substring(size, selected.length - size)
        return NoteTextEdit(text.replaceRange(start, end, inner), cursor = start + inner.length, anchor = start)
    }
    return NoteTextEdit(
        text = text.replaceRange(start, end, mark + selected + mark),
        cursor = end + size,
        anchor = start + size,
    )
}

private data class NoteLine(val start: Int, val text: String) {
    val indent: Int get() = text.length - text.trimStart(' ', '\t').length
}

private data class NoteReplacement(val from: Int, val to: Int, val insert: String)

/** The lines a selection touches. A multi-line selection skips blank lines so a list gains no empty items. */
private fun touchedLines(text: String, start: Int, end: Int): List<NoteLine> {
    val lines = mutableListOf<NoteLine>()
    var lineStart = if (start == 0) 0 else text.lastIndexOf('\n', start - 1) + 1
    while (true) {
        val newline = text.indexOf('\n', lineStart)
        val lineEnd = if (newline == -1) text.length else newline
        lines.add(NoteLine(lineStart, text.substring(lineStart, lineEnd).removeSuffix("\r")))
        if (newline == -1 || newline >= end) break
        lineStart = newline + 1
    }
    return if (lines.size > 1) lines.filter { it.text.isNotBlank() } else lines
}

private val HEADING_PREFIX_REGEX = Regex("^(#{1,6})(?:[ \\t]+|$)")
private val BULLET_PREFIX_REGEX = Regex("^([ \\t]*)([-*+])([ \\t]+)(\\[[ xX]](?:[ \\t]+|$))?")

/** Groups: 1 indent, 2 marker, 3 ordered number, 4 ordered delimiter, 5 space, 6 task marker. */
internal val NOTE_LIST_PREFIX_REGEX =
    Regex("^([ \\t]*)([-*+]|(\\d{1,9})([.)]))([ \\t]+)(\\[[ xX]](?:[ \\t]+|$))?")

private fun cycleHeading(line: NoteLine): NoteReplacement {
    val match = HEADING_PREFIX_REGEX.find(line.text) ?: return NoteReplacement(line.start, line.start, "# ")
    val level = match.groupValues[1].length
    return if (level >= 3) {
        NoteReplacement(line.start, line.start + match.value.length, "")
    } else {
        NoteReplacement(line.start, line.start + level, "#".repeat(level + 1))
    }
}

private fun toggleBullets(lines: List<NoteLine>): List<NoteReplacement> {
    val bullets = lines.map { BULLET_PREFIX_REGEX.find(it.text) }
    if (bullets.all { it != null }) {
        return lines.zip(bullets) { line, match ->
            NoteReplacement(line.start + line.indent, line.start + match!!.value.length, "")
        }
    }
    return lines.zip(bullets).filter { it.second == null }.map { (line, _) ->
        val at = line.start + line.indent
        val ordered = NOTE_LIST_PREFIX_REGEX.find(line.text)
        if (ordered != null) NoteReplacement(at, at + ordered.groupValues[2].length, "-") else NoteReplacement(at, at, "- ")
    }
}

private fun toggleTasks(lines: List<NoteLine>): List<NoteReplacement> {
    val items = lines.map { NOTE_LIST_PREFIX_REGEX.find(it.text) }
    if (items.all { it != null && it.groupValues[6].isNotEmpty() }) {
        return lines.zip(items) { line, match ->
            val end = line.start + match!!.value.length
            NoteReplacement(end - match.groupValues[6].length, end, "")
        }
    }
    return lines.zip(items).filter { it.second?.groupValues?.get(6).isNullOrEmpty() }.map { (line, match) ->
        val at = line.start + (match?.value?.length ?: line.indent)
        NoteReplacement(at, at, if (match != null) "[ ] " else "- [ ] ")
    }
}

private fun replaceInLines(text: String, start: Int, end: Int, changes: List<NoteReplacement>): NoteTextEdit {
    fun moved(position: Int): Int = changes.fold(position) { result, change ->
        when {
            position >= change.to -> result + change.insert.length - (change.to - change.from)
            position > change.from -> result - (position - change.from) + minOf(position - change.from, change.insert.length)
            else -> result
        }
    }
    val updated = changes.asReversed().fold(text) { result, change ->
        result.replaceRange(change.from, change.to, change.insert)
    }
    return NoteTextEdit(updated, cursor = moved(end), anchor = moved(start))
}

/** Bounded undo/redo stack backing RN `NoteEditorToolbar` Undo and Redo controls. */
class NoteUndoHistory(
    initialText: String,
    private val maxEntries: Int = 100,
) {
    private val entries = mutableListOf(initialText)
    private var index = 0

    val canUndo: Boolean get() = index > 0
    val canRedo: Boolean get() = index < entries.lastIndex

    fun reset(text: String) {
        entries.clear()
        entries.add(text)
        index = 0
    }

    fun record(text: String) {
        if (entries[index] == text) return
        while (entries.lastIndex > index) {
            entries.removeAt(entries.lastIndex)
        }
        entries.add(text)
        if (entries.size > maxEntries) {
            entries.removeAt(0)
        }
        index = entries.lastIndex
    }

    fun undo(): String? {
        if (!canUndo) return null
        index -= 1
        return entries[index]
    }

    fun redo(): String? {
        if (!canRedo) return null
        index += 1
        return entries[index]
    }
}

/** Parsed block representation used by the native Compose markdown reader. */
sealed interface NoteMarkdownBlock {
    data class Heading(val level: Int, val text: String) : NoteMarkdownBlock
    data class TaskItem(val slot: NoteCheckboxSlot) : NoteMarkdownBlock
    data class BulletItem(val text: String) : NoteMarkdownBlock
    data class Quote(val text: String) : NoteMarkdownBlock
    data class CodeBlock(val language: String, val code: String) : NoteMarkdownBlock
    data class MediaLink(val label: String, val href: String) : NoteMarkdownBlock
    data class Image(val alt: String, val href: String) : NoteMarkdownBlock
    data class Table(val headers: List<String>, val rows: List<List<String>>) : NoteMarkdownBlock
    data class Paragraph(val text: String) : NoteMarkdownBlock
    data object HorizontalRule : NoteMarkdownBlock
}

private val HEADING_BLOCK_REGEX = Regex("^(#{1,6})\\s+(.+)$")
private val BULLET_BLOCK_REGEX = Regex("^\\s*(?:[-+*]|\\d{1,9}[.)])\\s+(.+)$")
private val HR_BLOCK_REGEX = Regex("^\\s*(?:---+|\\*\\*\\*+|___+)\\s*$")
private val NOTE_TABLE_SEP_REGEX = Regex("^\\s*\\|?(\\s*:?-{3,}:?\\s*\\|)+\\s*:?-{3,}:?\\s*\\|?\\s*$")

private fun parseNoteTableRow(line: String): List<String> =
    line.trim().removePrefix("|").removeSuffix("|").split("|").map { it.trim() }

private val LINKED_IMAGE_TAIL_REGEX = Regex("^]\\([^)]*\\)")

/**
 * Adds [text] as prose, with each image it contains as a block of its own between the text around it. Text after an
 * image uses [afterImage], so one list item does not turn into two.
 */
private fun MutableList<NoteMarkdownBlock>.addProse(
    text: String,
    afterImage: (String) -> NoteMarkdownBlock = NoteMarkdownBlock::Paragraph,
    asBlock: (String) -> NoteMarkdownBlock,
) {
    val images = parseMarkdownImageMatches(text)
    if (images.isEmpty()) {
        add(asBlock(text))
        return
    }
    var cursor = 0
    fun addText(part: String, block: (String) -> NoteMarkdownBlock) {
        if (part.isNotBlank()) add(block(part.trim('\n', ' ')))
    }
    for (image in images) {
        val block = if (cursor == 0) asBlock else afterImage
        var before = text.substring(cursor, image.range.first)
        cursor = image.range.last + 1
        // An image used as link text keeps the image; its link brackets would otherwise show as text.
        val tail = LINKED_IMAGE_TAIL_REGEX.find(text.substring(cursor))
        if (before.endsWith("[") && tail != null) {
            before = before.dropLast(1)
            cursor += tail.value.length
        }
        addText(before, block)
        val media = playableMediaLabel(image.ref.source, image.ref.alt)
        add(
            if (media != null) {
                NoteMarkdownBlock.MediaLink(media, image.ref.source)
            } else {
                NoteMarkdownBlock.Image(image.ref.alt, image.ref.source)
            },
        )
    }
    addText(text.substring(cursor), afterImage)
}

/** Parses markdown into lightweight reader blocks while preserving exact checkbox offsets. */
fun parseNoteMarkdownBlocks(markdown: String): List<NoteMarkdownBlock> {
    if (markdown.isBlank()) return emptyList()
    val checkboxByLineStart = parseNoteCheckboxes(markdown).associateBy { it.lineStart }
    val lineEntries = mutableListOf<Pair<String, Int>>()
    run {
        var pos = 0
        val len = markdown.length
        while (pos <= len) {
            val nextNl = markdown.indexOf('\n', pos)
            val end = if (nextNl == -1) len else nextNl
            lineEntries.add(markdown.substring(pos, end).removeSuffix("\r") to pos)
            if (nextNl == -1) break
            pos = nextNl + 1
        }
    }
    val blocks = mutableListOf<NoteMarkdownBlock>()
    val paragraphBuffer = mutableListOf<String>()

    fun flushParagraph() {
        if (paragraphBuffer.isNotEmpty()) {
            blocks.addProse(paragraphBuffer.joinToString("\n"), asBlock = NoteMarkdownBlock::Paragraph)
            paragraphBuffer.clear()
        }
    }

    var inFence: String? = null
    var fenceLang = ""
    val codeLines = mutableListOf<String>()
    var idx = 0
    while (idx < lineEntries.size) {
        val (line, offset) = lineEntries[idx]

        val fenceMatch = FENCE_REGEX.find(line)
        if (fenceMatch != null) {
            val marker = fenceMatch.groupValues[1]
            if (inFence == null) {
                flushParagraph()
                inFence = marker
                fenceLang = line.substring(fenceMatch.range.last + 1).trim()
                codeLines.clear()
            } else if (marker[0] == inFence[0] && marker.length >= inFence.length) {
                blocks.add(NoteMarkdownBlock.CodeBlock(fenceLang, codeLines.joinToString("\n")))
                codeLines.clear()
                inFence = null
                fenceLang = ""
            } else {
                codeLines.add(line)
            }
            idx++
            continue
        }
        if (inFence != null) {
            codeLines.add(line)
            idx++
            continue
        }

        val checkbox = checkboxByLineStart[offset]
        val trimmed = line.trim()
        when {
            trimmed.isEmpty() -> {
                flushParagraph()
                idx++
            }
            checkbox != null -> {
                flushParagraph()
                blocks.add(NoteMarkdownBlock.TaskItem(checkbox))
                idx++
            }
            HR_BLOCK_REGEX.matches(line) -> {
                flushParagraph()
                blocks.add(NoteMarkdownBlock.HorizontalRule)
                idx++
            }
            HEADING_BLOCK_REGEX.matches(trimmed) -> {
                flushParagraph()
                val m = HEADING_BLOCK_REGEX.matchEntire(trimmed)!!
                blocks.add(NoteMarkdownBlock.Heading(m.groupValues[1].length, m.groupValues[2].trim()))
                idx++
            }
            trimmed.startsWith(">") -> {
                flushParagraph()
                blocks.addProse(trimmed.removePrefix(">").trim(), NoteMarkdownBlock::Quote, NoteMarkdownBlock::Quote)
                idx++
            }
            line.contains("|") && idx + 1 < lineEntries.size && NOTE_TABLE_SEP_REGEX.matches(lineEntries[idx + 1].first) -> {
                flushParagraph()
                val headers = parseNoteTableRow(line)
                idx += 2
                val rows = mutableListOf<List<String>>()
                while (idx < lineEntries.size) {
                    val rowLine = lineEntries[idx].first
                    if (rowLine.isBlank() || !rowLine.contains("|") || FENCE_REGEX.find(rowLine) != null) break
                    rows.add(parseNoteTableRow(rowLine))
                    idx++
                }
                blocks.add(NoteMarkdownBlock.Table(headers, rows))
            }
            BULLET_BLOCK_REGEX.matches(line) -> {
                flushParagraph()
                val m = BULLET_BLOCK_REGEX.matchEntire(line)!!
                blocks.addProse(m.groupValues[1].trim(), asBlock = NoteMarkdownBlock::BulletItem)
                idx++
            }
            else -> {
                paragraphBuffer.add(line)
                idx++
            }
        }
    }
    if (inFence != null && codeLines.isNotEmpty()) {
        blocks.add(NoteMarkdownBlock.CodeBlock(fenceLang, codeLines.joinToString("\n")))
    }
    flushParagraph()
    return blocks
}

private val REMOTE_IMAGE_REGEX = Regex("^https?://", RegexOption.IGNORE_CASE)
private val DATA_IMAGE_REGEX = Regex("^data:image/", RegexOption.IGNORE_CASE)
private const val REMOTE_IMAGE_TIMEOUT_MS = 15_000
private const val REMOTE_IMAGE_MAX_BYTES = 20 * 1024 * 1024

/** Whether the note can show [href] as an image. Anything else keeps its label (RN `useNoteFiles.ts:95-103`). */
internal fun isNoteImageSource(notePath: String, href: String): Boolean =
    REMOTE_IMAGE_REGEX.containsMatchIn(href) ||
        DATA_IMAGE_REGEX.containsMatchIn(href) ||
        resolveNoteFilePath(notePath, href) != null

/** A note attachment behind its signed URL: downloaded bytes, or an address another app has to open. */
internal sealed interface NoteFile {
    data class Downloaded(val payload: MediaBinaryPayload) : NoteFile
    data class External(val url: String) : NoteFile
}

/** Signs a URL for the attachment at [filePath] and downloads it over the host connection. */
internal suspend fun loadNoteFile(
    coreClient: GoatCoreClient,
    environmentId: String,
    filePath: String,
    disposition: String?,
): CoreValueResult<NoteFile> {
    val url = when (val minted = coreClient.mintNoteFileUrl(environmentId, filePath, disposition)) {
        is CoreValueResult.Failure -> return minted
        is CoreValueResult.Success -> minted.value.url.trim()
    }
    if (REMOTE_IMAGE_REGEX.containsMatchIn(url)) return CoreValueResult.Success(NoteFile.External(url))
    if (!url.startsWith("/")) return CoreValueResult.Failure("")
    val downloadEnvironmentId = resolveNoteAssetDownloadEnvId(environmentId, coreClient.newTaskCatalog.value)
    return when (val fetched = coreClient.fetchMediaBytes(downloadEnvironmentId, url)) {
        is CoreValueResult.Failure -> fetched
        is CoreValueResult.Success -> CoreValueResult.Success(NoteFile.Downloaded(fetched.value))
    }
}

/**
 * Loads the images of one note for `RichMarkdownImage`: attachments through a signed note-file URL, web images
 * directly and data images through the host client. RN: `useNoteImageSource` (`useNoteFiles.ts:87-105`).
 */
internal class NoteImageHost(
    private val coreClient: GoatCoreClient,
    private val notePath: String,
    private val fetchRemote: suspend (String) -> MediaBinaryPayload = ::fetchRemoteNoteImage,
) : GoatRichContentHost by coreClient, DirectDiskRichMediaHost {

    override suspend fun loadThreadImage(
        environmentId: String,
        threadId: String?,
        source: String,
    ): HostCallResult<HostMediaPayload> {
        val filePath = resolveNoteFilePath(notePath, source)
            ?: return if (REMOTE_IMAGE_REGEX.containsMatchIn(source)) {
                remoteImage(source, source)
            } else {
                coreClient.loadThreadImage(environmentId, threadId, source)
            }
        return when (val loaded = loadNoteFile(coreClient, environmentId, filePath, disposition = null)) {
            is CoreValueResult.Failure -> HostCallResult.Failure(HostCallError(loaded.errorCode, loaded.message))
            is CoreValueResult.Success -> when (val file = loaded.value) {
                is NoteFile.Downloaded -> HostCallResult.Success(payload(filePath, file.payload))
                is NoteFile.External -> remoteImage(file.url, filePath)
            }
        }
    }

    /** `RichMarkdownImage` calls this on its IO dispatcher. */
    override suspend fun fetchThreadImageToFile(
        environmentId: String,
        threadId: String?,
        source: String,
        sinkFile: File,
    ): HostCallResult<Pair<String, String>> = when (val loaded = loadThreadImage(environmentId, threadId, source)) {
        is HostCallResult.Failure -> loaded
        is HostCallResult.Success -> {
            sinkFile.writeBytes(loaded.value.bytes)
            HostCallResult.Success(loaded.value.name to loaded.value.mimeType)
        }
    }

    override suspend fun fetchThreadAttachmentToFile(
        environmentId: String,
        threadId: String?,
        attachmentId: String,
        sinkFile: File,
    ): HostCallResult<Pair<String, String>> = GoatRichContentHost.notAttached()

    private suspend fun remoteImage(url: String, nameSource: String): HostCallResult<HostMediaPayload> = try {
        HostCallResult.Success(payload(nameSource, fetchRemote(url)))
    } catch (error: java.io.IOException) {
        HostCallResult.Failure(HostCallError(message = error.message))
    }

    private fun payload(source: String, media: MediaBinaryPayload) = HostMediaPayload(
        name = source.substringBefore('?').substringBefore('#').substringAfterLast('/').ifBlank { "image" },
        mimeType = media.mimeType,
        bytes = media.bytes,
    )
}

private suspend fun fetchRemoteNoteImage(url: String): MediaBinaryPayload = withContext(Dispatchers.IO) {
    val connection = URL(url).openConnection() as HttpURLConnection
    try {
        connection.connectTimeout = REMOTE_IMAGE_TIMEOUT_MS
        connection.readTimeout = REMOTE_IMAGE_TIMEOUT_MS
        val mimeType = connection.contentType.orEmpty().substringBefore(';').trim()
        if (connection.responseCode !in 200..299) throw java.io.IOException("HTTP ${connection.responseCode}")
        if (!mimeType.startsWith("image/", ignoreCase = true)) throw java.io.IOException("Not an image.")
        val bytes = connection.inputStream.use { stream ->
            val out = java.io.ByteArrayOutputStream()
            val buffer = ByteArray(64 * 1024)
            while (true) {
                val read = stream.read(buffer)
                if (read < 0) break
                if (out.size() + read > REMOTE_IMAGE_MAX_BYTES) throw java.io.IOException("Image is too large.")
                out.write(buffer, 0, read)
            }
            out.toByteArray()
        }
        MediaBinaryPayload(bytes, mimeType)
    } finally {
        connection.disconnect()
    }
}
