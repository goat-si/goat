package si.goat.mobile.features.richcontent.media

import android.net.Uri
import android.widget.MediaController
import android.widget.VideoView
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.io.File
import java.util.Locale
import si.goat.mobile.R
import si.goat.mobile.core.ffi.DirectRichMarkdownUniFfi
import si.goat.mobile.designsystem.l10n.describedAs
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.threads.attach.inferVideoMimeType

private val MARKDOWN_VIDEO_EXTENSIONS = setOf(
    "mp4",
    "m4v",
    "mov",
    "webm",
    "mkv",
    "avi",
    "ogv",
    "3gp",
)

/**
 * Segment of a Markdown paragraph after splitting inline images (`![alt](img.png)`),
 * inline Markdown/HTML videos (`![alt](clip.mp4)`, `<video src="...">`, standalone video links),
 * and surrounding prose.
 */
sealed interface MarkdownParagraphSegment {
    data class Text(val text: String) : MarkdownParagraphSegment
    data class Image(val ref: MarkdownImageRef) : MarkdownParagraphSegment
    data class Video(
        val source: String,
        val label: String,
        val mimeType: String,
    ) : MarkdownParagraphSegment
}

private data class ParagraphMediaMatch(
    val range: IntRange,
    val segment: MarkdownParagraphSegment,
)

/**
 * Returns true when [source] resolves to a playable video asset matching RN
 * `resolveMarkdownMediaPreview` (`apps/mobile/src/lib/markdownMedia.ts`) +
 * `createMarkdownMediaRenderer.tsx`. Rejects `:line` file links (e.g. `clip.mp4:12`) and non-video
 * extensions such as `.ts` TypeScript files.
 */
fun isMarkdownVideoSource(source: String): Boolean {
    val trimmed = unwrapAngleSource(source)
    if (trimmed.isEmpty()) return false
    if (trimmed.startsWith("data:video/", ignoreCase = true)) return true
    val withoutQuery = trimmed.substringBefore('?').substringBefore('#')
    val lastSegment = withoutQuery.substringAfterLast('/')
    // Reject file-line links like `clip.mp4:12` or `clip.mp4:12:4` (RN parseMarkdownFileLink).
    if (hasLineNumberSuffix(lastSegment)) return false
    val dot = lastSegment.lastIndexOf('.')
    if (dot < 0 || dot == lastSegment.lastIndex) return false
    val ext = lastSegment.substring(dot + 1).lowercase(Locale.US)
    return ext in MARKDOWN_VIDEO_EXTENSIONS
}

internal fun isDirectRemoteVideoUrl(source: String): Boolean {
    val trimmed = unwrapAngleSource(source)
    if (trimmed.isEmpty()) return false
    if (trimmed.any { it.isWhitespace() || it.code < 0x20 || it.code == 0x7F }) return false
    val rest = when {
        trimmed.startsWith("https://", ignoreCase = true) -> trimmed.substring(8)
        trimmed.startsWith("http://", ignoreCase = true) -> trimmed.substring(7)
        else -> return false
    }
    if (rest.isEmpty()) return false
    val authorityEnd = rest.indexOfFirst { it == '/' || it == '?' || it == '#' }.let { if (it < 0) rest.length else it }
    val authority = rest.substring(0, authorityEnd)
    // Reject empty host, backslash authority termination, or userinfo@ spoofing.
    if (authority.isEmpty() || '\\' in authority || '@' in authority) return false
    val host = if (authority.startsWith("[")) {
        authority.substringBefore(']').removePrefix("[")
    } else {
        authority.substringBefore(':')
    }
    return host.isNotBlank()
}

/**
 * Validates that an HTML `<video>` or `<source>` href is either a safe direct remote video URL
 * or a host/workspace-relative video path (never `javascript:`, `file://`, `content://`,
 * `intent:`, control chars, or `..` traversal).
 */
internal fun isAllowedMarkdownVideoHref(source: String, explicitMimeType: String? = null): Boolean {
    val trimmed = unwrapAngleSource(source)
    if (trimmed.isEmpty()) return false
    if (trimmed.any { it.code < 0x20 || it.code == 0x7F }) return false
    if ('\\' in trimmed) return false
    val isVideoData = trimmed.startsWith("data:video/", ignoreCase = true)
    val isRefused = if (isVideoData) trimmed.any { it.code > 0x7E } else DirectRichMarkdownUniFfi.isDangerousAddress(trimmed)
    if (isRefused) return false

    val hasExplicitVideoMime = explicitMimeType?.trim()?.lowercase(Locale.US)
        ?.let { it.startsWith("video/") && it != "video/mp2t" && it != "video/vnd.dlna.mpeg-tts" } == true

    if (trimmed.startsWith("https://", ignoreCase = true) || trimmed.startsWith("http://", ignoreCase = true)) {
        return isDirectRemoteVideoUrl(trimmed) && (isMarkdownVideoSource(trimmed) || hasExplicitVideoMime)
    }

    // Reject any other URI scheme (`javascript:`, `file:`, `content:`, `intent:`, `ftp:`, `data:text/html`, etc.).
    val colonIdx = trimmed.indexOf(':')
    val slashIdx = trimmed.indexOf('/')
    if (colonIdx >= 0 && (slashIdx < 0 || colonIdx < slashIdx)) {
        return isVideoData
    }

    val cleanPath = trimmed.substringBefore('?').substringBefore('#')
    if (cleanPath.split('/').any { it == ".." }) return false
    return isMarkdownVideoSource(trimmed) || hasExplicitVideoMime
}

/**
 * Splits a Markdown paragraph into prose, image, and inline video segments matching RN
 * `createMarkdownMediaRenderer.tsx`, `goatBotMediaSegments.ts`, and `markdownMedia.ts`:
 * - `![alt](clip.mp4)` -> [MarkdownParagraphSegment.Video] (images stay [MarkdownParagraphSegment.Image])
 * - `<video src="clip.mp4"></video>` and `<video><source src="clip.mp4"></video>` -> [MarkdownParagraphSegment.Video]
 * - Standalone `[label](clip.mp4)` or standalone bare `https://.../clip.mp4` -> [MarkdownParagraphSegment.Video]
 * - Inline `[label](clip.mp4)` mixed with prose stays [MarkdownParagraphSegment.Text] (clickable link)
 * - Inline backtick code spans are skipped so literal examples are never promoted to players.
 * - Without the Rust core everything is text, so nothing loads.
 */
fun splitMarkdownParagraphMedia(paragraph: String): List<MarkdownParagraphSegment> {
    if (paragraph.isEmpty()) return emptyList()
    if (!DirectRichMarkdownUniFfi.isAvailable) return listOf(MarkdownParagraphSegment.Text(paragraph))
    val matches = mutableListOf<ParagraphMediaMatch>()

    // 1. Collect Markdown `![alt](src)` matches (already skips escaped chars and backtick code spans).
    for (img in parseMarkdownImageMatches(paragraph)) {
        val src = unwrapAngleSource(img.ref.source)
        val isVideo = isMarkdownVideoSource(src)
        if (isVideo && !isAllowedMarkdownVideoHref(src)) continue
        val segment = if (isVideo) {
            MarkdownParagraphSegment.Video(
                source = src,
                label = img.ref.alt.trim().ifEmpty {
                    img.ref.title?.trim().orEmpty().ifEmpty { videoFileNameFromSource(src) }
                },
                mimeType = inferVideoMimeType(src, null),
            )
        } else {
            MarkdownParagraphSegment.Image(img.ref)
        }
        matches += ParagraphMediaMatch(range = img.range, segment = segment)
    }

    // 2. Collect HTML `<video ...>...</video>` tags outside backtick code spans (linear scan).
    val htmlVideos = scanHtmlVideoTags(paragraph)
    for (vid in htmlVideos) {
        val overlaps = matches.any { existing ->
            vid.range.first <= existing.range.last && existing.range.first <= vid.range.last
        }
        if (!overlaps) matches += vid
    }

    if (matches.isNotEmpty()) {
        matches.sortBy { it.range.first }
        return buildList {
            var cursor = 0
            for (match in matches) {
                val before = paragraph.substring(cursor, match.range.first).trim()
                if (before.isNotEmpty()) add(MarkdownParagraphSegment.Text(before))
                add(match.segment)
                cursor = match.range.last + 1
            }
            val after = paragraph.substring(cursor).trim()
            if (after.isNotEmpty()) add(MarkdownParagraphSegment.Text(after))
        }
    }

    // 3. Standalone video link paragraph (`[label](clip.mp4)` or bare `https://.../clip.mp4`).
    tryParseStandaloneVideoLink(paragraph.trim())?.let { return listOf(it) }

    return listOf(MarkdownParagraphSegment.Text(paragraph))
}

private fun unwrapAngleSource(raw: String): String {
    val trimmed = raw.trim()
    return if (trimmed.startsWith("<") && trimmed.endsWith(">") && trimmed.length >= 2) {
        trimmed.substring(1, trimmed.length - 1).trim()
    } else {
        trimmed
    }
}

private fun hasLineNumberSuffix(segment: String): Boolean {
    val colon = segment.lastIndexOf(':')
    if (colon <= 0 || colon == segment.lastIndex) return false
    val tail = segment.substring(colon + 1)
    if (tail.isEmpty() || !tail.all { it.isDigit() }) return false
    val before = segment.substring(0, colon)
    return '.' in before
}

internal fun videoFileNameFromSource(source: String): String {
    val clean = unwrapAngleSource(source).substringBefore('?').substringBefore('#')
    return clean.substringAfterLast('/').ifBlank { "video.mp4" }
}

private fun tryParseStandaloneVideoLink(trimmed: String): MarkdownParagraphSegment.Video? {
    if (trimmed.isEmpty() || trimmed.any { it == '\n' || it == '\r' }) return null

    // Case A: Bare standalone direct video URL (`https://.../clip.mp4` or `<https://.../clip.mp4>`).
    if (!trimmed.any { it.isWhitespace() }) {
        val candidate = unwrapAngleSource(trimmed)
        if (isDirectRemoteVideoUrl(candidate) && isAllowedMarkdownVideoHref(candidate)) {
            return MarkdownParagraphSegment.Video(
                source = candidate,
                label = videoFileNameFromSource(candidate),
                mimeType = inferVideoMimeType(candidate, null),
            )
        }
    }

    // Case B: Standalone Markdown link `[label](href)` spanning the entire trimmed paragraph.
    if (!trimmed.startsWith("[")) return null
    val closeBracket = findMatchingBracket(trimmed, 0)
    if (closeBracket < 0 || closeBracket + 1 >= trimmed.length || trimmed[closeBracket + 1] != '(') {
        return null
    }
    val parsedLink = parseLinkDestinationAt(trimmed, closeBracket + 1) ?: return null
    if (parsedLink.closeParenIndex != trimmed.lastIndex) return null
    val label = trimmed.substring(1, closeBracket).trim()
    val href = parsedLink.href
    if (!isMarkdownVideoSource(href) || !isAllowedMarkdownVideoHref(href)) return null
    return MarkdownParagraphSegment.Video(
        source = href,
        label = label.ifEmpty { videoFileNameFromSource(href) },
        mimeType = inferVideoMimeType(href, null),
    )
}

private data class ParsedLinkDestination(
    val href: String,
    val closeParenIndex: Int,
)

private fun parseLinkDestinationAt(text: String, openParenIndex: Int): ParsedLinkDestination? {
    val len = text.length
    var i = openParenIndex + 1
    while (i < len && text[i].isWhitespace()) i++
    if (i >= len) return null

    val destBuilder = StringBuilder()
    if (text[i] == '<') {
        i++
        var closedAngle = false
        while (i < len) {
            val c = text[i]
            if (c == '\n' || c == '\r') return null
            if (c == '\\' && i + 1 < len) {
                destBuilder.append(text[i + 1])
                i += 2
                continue
            }
            if (c == '>') {
                closedAngle = true
                i++
                break
            }
            destBuilder.append(c)
            i++
        }
        if (!closedAngle) return null
    } else {
        var parenDepth = 0
        while (i < len) {
            val c = text[i]
            if (c.isWhitespace() || c.code < 0x20) break
            if (c == '\\' && i + 1 < len) {
                destBuilder.append(text[i + 1])
                i += 2
                continue
            }
            if (c == '(') {
                parenDepth++
                destBuilder.append(c)
            } else if (c == ')') {
                if (parenDepth == 0) break
                parenDepth--
                destBuilder.append(c)
            } else {
                destBuilder.append(c)
            }
            i++
        }
    }

    val href = destBuilder.toString().trim()
    if (href.isEmpty()) return null

    while (i < len && text[i].isWhitespace()) i++
    if (i >= len) return null

    // Optional link title: "title", 'title', or (title).
    if (text[i] == '"' || text[i] == '\'' || text[i] == '(') {
        val closeQuote = if (text[i] == '(') ')' else text[i]
        i++
        var closedTitle = false
        while (i < len) {
            val c = text[i]
            if (c == '\\' && i + 1 < len) {
                i += 2
                continue
            }
            if (c == closeQuote) {
                closedTitle = true
                i++
                break
            }
            i++
        }
        if (!closedTitle) return null
        while (i < len && text[i].isWhitespace()) i++
    }

    if (i >= len || text[i] != ')') return null
    return ParsedLinkDestination(href = href, closeParenIndex = i)
}

private fun findMatchingBracket(text: String, openIndex: Int): Int {
    var depth = 0
    var i = openIndex
    while (i < text.length) {
        val ch = text[i]
        if (ch == '\\' && i + 1 < text.length) {
            i += 2
            continue
        }
        if (ch == '[') depth++
        else if (ch == ']') {
            depth--
            if (depth == 0) return i
        }
        i++
    }
    return -1
}

private fun scanHtmlVideoTags(text: String): List<ParagraphMediaMatch> {
    if (!text.contains("<video", ignoreCase = true)) return emptyList()
    val results = mutableListOf<ParagraphMediaMatch>()
    val len = text.length
    var i = 0
    while (i < len) {
        val ch = text[i]
        if (ch == '\\' && i + 1 < len) {
            i += 2
            continue
        }
        if (ch == '`') {
            var ticks = 0
            while (i + ticks < len && text[i + ticks] == '`') ticks++
            val close = findClosingTicks(text, i + ticks, ticks)
            i = if (close >= 0) close + ticks else i + ticks
            continue
        }
        if (ch == '<' && text.regionMatches(i, "<video", 0, 6, ignoreCase = true)) {
            val afterTagName = i + 6
            val boundaryOk = afterTagName < len &&
                (text[afterTagName].isWhitespace() || text[afterTagName] == '>' || text[afterTagName] == '/')
            if (boundaryOk) {
                val openEnd = text.indexOf('>', afterTagName)
                if (openEnd >= 0) {
                    val selfClosing = text[openEnd - 1] == '/'
                    val openAttrs = text.substring(afterTagName, if (selfClosing) openEnd - 1 else openEnd)
                    val endIdx: Int
                    val innerBody: String
                    if (selfClosing) {
                        endIdx = openEnd
                        innerBody = ""
                    } else {
                        val closeStart = text.indexOf("</video>", openEnd + 1, ignoreCase = true)
                        if (closeStart >= 0) {
                            innerBody = text.substring(openEnd + 1, closeStart)
                            endIdx = closeStart + "</video>".length - 1
                        } else {
                            innerBody = ""
                            endIdx = openEnd
                        }
                    }
                    val directSrc = extractHtmlAttribute(openAttrs, "src")
                    val sourceTag = if (directSrc == null) findSourceTagAttrs(innerBody) else null
                    val resolvedSrc = (directSrc ?: sourceTag?.let { extractHtmlAttribute(it, "src") })
                        ?.let(::unwrapAngleSource)
                        ?.takeIf { it.isNotEmpty() }
                    val explicitType = extractHtmlAttribute(openAttrs, "type")
                        ?: sourceTag?.let { extractHtmlAttribute(it, "type") }
                    if (resolvedSrc != null && isAllowedMarkdownVideoHref(resolvedSrc, explicitType)) {
                        val title = extractHtmlAttribute(openAttrs, "title")
                            ?: extractHtmlAttribute(openAttrs, "aria-label")
                        results += ParagraphMediaMatch(
                            range = i..endIdx,
                            segment = MarkdownParagraphSegment.Video(
                                source = resolvedSrc,
                                label = title?.trim().orEmpty().ifEmpty { videoFileNameFromSource(resolvedSrc) },
                                mimeType = inferVideoMimeType(resolvedSrc, explicitType),
                            ),
                        )
                        i = endIdx + 1
                        continue
                    }
                }
            }
        }
        i++
    }
    return results
}

private fun findClosingTicks(text: String, start: Int, count: Int): Int {
    var i = start
    while (i < text.length) {
        if (text[i] == '`') {
            var run = 0
            while (i + run < text.length && text[i + run] == '`') run++
            if (run == count) return i
            i += run
        } else {
            i++
        }
    }
    return -1
}

private fun findSourceTagAttrs(innerHtml: String): String? {
    val start = innerHtml.indexOf("<source", ignoreCase = true)
    if (start < 0) return null
    val end = innerHtml.indexOf('>', start + 7)
    if (end < 0) return null
    return innerHtml.substring(start + 7, end).trimEnd().removeSuffix("/")
}

private fun extractHtmlAttribute(attrs: String, name: String): String? {
    val len = attrs.length
    var i = 0
    while (i < len) {
        while (i < len && (attrs[i].isWhitespace() || attrs[i] == '/')) i++
        if (i >= len) break
        val nameStart = i
        while (i < len && !attrs[i].isWhitespace() && attrs[i] != '=' && attrs[i] != '/' && attrs[i] != '>') i++
        if (i == nameStart) {
            i++
            continue
        }
        val attrName = attrs.substring(nameStart, i)
        while (i < len && attrs[i].isWhitespace()) i++
        var attrValue: String? = null
        if (i < len && attrs[i] == '=') {
            i++
            while (i < len && attrs[i].isWhitespace()) i++
            if (i < len && (attrs[i] == '"' || attrs[i] == '\'')) {
                val quote = attrs[i++]
                val valStart = i
                while (i < len && attrs[i] != quote) i++
                attrValue = attrs.substring(valStart, i)
                if (i < len) i++
            } else {
                val valStart = i
                while (i < len && !attrs[i].isWhitespace() && attrs[i] != '>' && attrs[i] != '/') i++
                attrValue = attrs.substring(valStart, i)
            }
        }
        if (attrName.equals(name, ignoreCase = true) && !attrValue.isNullOrBlank()) {
            return attrValue.trim()
        }
    }
    return null
}

/**
 * Renders an inline Markdown video embed (`![alt](clip.mp4)`, `<video src="...">`, or standalone
 * video link) inside Thread Detail, Bot Chat, or Artifact Markdown using [ThreadInlineVideoCard].
 */
@Composable
internal fun ThreadInlineMarkdownVideoCard(
    source: String,
    label: String,
    mimeType: String,
    scope: RichContentScope?,
    modifier: Modifier = Modifier,
) {
    ThreadInlineMarkdownVideoCardImpl(
        source = source,
        label = label,
        mimeType = mimeType,
        scope = scope,
        modifier = modifier,
    )
}

/**
 * Fullscreen modal video player launched from [ThreadInlineVideoCard] so both sent video
 * attachments and inline Markdown videos support full-screen playback with native scrub controls.
 */
@Composable
internal fun InlineVideoFullscreenDialog(
    file: File?,
    directUri: String?,
    title: String,
    initialPositionMs: Int,
    onDismiss: (Int) -> Unit,
    onError: () -> Unit = {},
) {
    val lifecycleOwner = LocalLifecycleOwner.current
    var videoViewRef by remember { mutableStateOf<VideoView?>(null) }
    var lastPositionMs by remember { mutableIntStateOf(initialPositionMs.coerceAtLeast(0)) }

    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_PAUSE || event == Lifecycle.Event.ON_STOP) {
                runCatching {
                    val view = videoViewRef
                    if (view != null) {
                        lastPositionMs = view.currentPosition.coerceAtLeast(0)
                        if (view.isPlaying) view.pause()
                    }
                }
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    fun dismissWithPosition() {
        val livePos = runCatching { videoViewRef?.currentPosition?.takeIf { it > 0 } }.getOrNull()
        val pos = livePos ?: lastPositionMs
        runCatching { videoViewRef?.stopPlayback() }
        onDismiss(pos)
    }

    Dialog(
        onDismissRequest = ::dismissWithPosition,
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(Color.Black),
            contentAlignment = Alignment.Center,
        ) {
            val sourceTag = file?.absolutePath ?: directUri.orEmpty()
            AndroidView(
                modifier = Modifier.fillMaxSize(),
                factory = { ctx ->
                    VideoView(ctx).apply {
                        val mediaController = MediaController(ctx)
                        mediaController.setAnchorView(this)
                        setMediaController(mediaController)
                        setOnPreparedListener { mp ->
                            mp.isLooping = false
                            if (lastPositionMs > 0) seekTo(lastPositionMs)
                            start()
                        }
                        setOnErrorListener { _, _, _ ->
                            onError()
                            true
                        }
                        tag = sourceTag
                        if (file != null) {
                            setVideoPath(file.absolutePath)
                        } else if (!directUri.isNullOrBlank()) {
                            setVideoURI(Uri.parse(directUri))
                        }
                        videoViewRef = this
                    }
                },
                onRelease = { view ->
                    runCatching {
                        view.setMediaController(null)
                        view.stopPlayback()
                    }
                    if (videoViewRef === view) videoViewRef = null
                },
            )
            Box(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .statusBarsPadding()
                    .padding(12.dp)
                    .size(GoatTokens.MinTouchTarget)
                    .clip(CircleShape)
                    .background(Color.Black.copy(alpha = 0.65f))
                    .clickable(role = Role.Button, onClick = ::dismissWithPosition)
                    .describedAs(stringResource(R.string.label_close_video, title)),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.Close,
                    contentDescription = null,
                    tint = Color.White,
                    modifier = Modifier.size(22.dp),
                )
            }
        }
    }
}
