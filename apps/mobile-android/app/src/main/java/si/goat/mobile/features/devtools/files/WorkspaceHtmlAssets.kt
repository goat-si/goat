package si.goat.mobile.features.devtools.files

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Modifier
import android.util.Base64
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.richcontent.media.LockedDownHtmlView

/** An HTML file with the images and styles of its own folder. The page itself still reaches no file and no network. */
@Composable
internal fun WorkspaceHtmlDocument(html: String, path: String?, modifier: Modifier = Modifier) {
    val preview = LocalWorkspacePreview.current
    val shown by produceState(html, html, path, preview) {
        value = html
        if (preview != null && path != null) {
            value = withContext(Dispatchers.Default) { WorkspaceHtmlAssets.inline(html, path, preview.loadAsset) }
        }
    }
    LockedDownHtmlView(html = shown, modifier = modifier)
}

/** Puts the workspace files an HTML page names into the page, since its view may not load anything. */
internal object WorkspaceHtmlAssets {
    private const val MAX_ASSETS = 40
    private const val MAX_TOTAL_BYTES = 4 * 1024 * 1024

    /** What all copies together may add to the page: a picture that many rules name is put in once for each. */
    internal const val MAX_ADDED_CHARS = 8 * 1024 * 1024
    private val TAG = Regex("""<(img|source|link|input|video)\b[^>]*>""", RegexOption.IGNORE_CASE)
    private val ADDRESS = Regex("""(\s(?:src|href|poster)\s*=\s*)("([^"]*)"|'([^']*)'|([^\s"'>]+))""", RegexOption.IGNORE_CASE)
    private val STYLESHEET = Regex("""\brel\s*=\s*["']?[^"'>]*\bstylesheet\b""", RegexOption.IGNORE_CASE)
    private val SRCSET = Regex("""\ssrcset\s*=\s*("[^"]*"|'[^']*'|[^\s"'>]+)""", RegexOption.IGNORE_CASE)

    /** The first picture of a srcset (group 1) and its size (group 2). */
    private val SRCSET_FIRST = Regex("""^[\s,]*(\S*[^\s,])(\s+[^,]*)?""")

    /** The start of the conditions of an @import. */
    private val IMPORT_LAYER = Regex("""^layer\b(?:\(([^)]*)\))?""", RegexOption.IGNORE_CASE)
    private val IMPORT_SUPPORTS = Regex("""^supports(?=\()""", RegexOption.IGNORE_CASE)
    private val STYLE_TEXT = Regex("""(<style\b[^>]*>)(.*?)(</style)""", setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL))
    private val STYLE_ATTRIBUTE = Regex("""(\sstyle\s*=\s*)("[^"]*"|'[^']*')""", RegexOption.IGNORE_CASE)

    /** `@import "a.css" print;` (groups 1 to 4) or `url(a.png)` (groups 5 to 7). */
    private val CSS_ADDRESS = Regex(
        """@import\s+(?:url\(\s*)?(?:"([^"]*)"|'([^']*)'|([^)"'\s;]+))\s*\)?([^;]*);|url\(\s*(?:"([^"]*)"|'([^']*)'|([^)"'\s]+))\s*\)""",
        RegexOption.IGNORE_CASE,
    )
    private const val MAX_IMPORT_DEPTH = 4

    suspend fun inline(html: String, documentPath: String, load: suspend (String) -> CoreValueResult<HostMediaPayload>): String =
        Inliner(load).page(html, folderOf(documentPath))

    private fun folderOf(path: String): List<String> = path.trim('/').split('/').dropLast(1).filter { it.isNotEmpty() }

    /** The workspace file [address] names from [folder], or null for a web, data or outside address. */
    internal fun resolve(address: String, folder: List<String>): String? {
        val target = WorkspaceMarkdownPaths.workspacePath(address.trim().replace("&amp;", "&")) ?: return null
        val segments = folder.toMutableList()
        for (segment in target.split('/')) {
            when (segment) {
                "", "." -> Unit
                ".." -> if (segments.removeLastOrNull() == null) return null
                else -> segments += segment
            }
        }
        return segments.joinToString("/").takeIf { it.isNotEmpty() }
    }

    private class Inliner(private val load: suspend (String) -> CoreValueResult<HostMediaPayload>) {
        private val loaded = HashMap<String, HostMediaPayload?>()
        private var bytesLeft = MAX_TOTAL_BYTES
        private var charsLeft = MAX_ADDED_CHARS

        /** Takes [chars] of what may still be added; false when they do not fit. */
        private fun fits(chars: Int): Boolean = (chars <= charsLeft).also { if (it) charsLeft -= chars }

        private suspend fun file(path: String): HostMediaPayload? {
            if (path in loaded) return loaded[path]
            if (loaded.size >= MAX_ASSETS || bytesLeft <= 0) return null
            val payload = (load(path) as? CoreValueResult.Success)?.value?.takeIf { it.bytes.size <= bytesLeft }
            if (payload != null) bytesLeft -= payload.bytes.size
            loaded[path] = payload
            return payload
        }

        suspend fun page(html: String, folder: List<String>): String {
            // The page's own styles first: a stylesheet put into the page below is relative to its own folder.
            val own = replaceEach(STYLE_TEXT, html) { it.groupValues[1] + styles(it.groupValues[2], folder) + it.groupValues[3] }
            return tags(replaceEach(STYLE_ATTRIBUTE, own) { it.groupValues[1] + styles(it.groupValues[2], folder) }, folder)
        }

        private suspend fun tags(html: String, folder: List<String>): String = replaceEach(TAG, html) { tag ->
            val isLink = tag.groupValues[1].equals("link", ignoreCase = true)
            val address = ADDRESS.find(tag.value) ?: return@replaceEach if (isLink) null else firstOfSrcset(tag.value, folder)
            val path = resolve(address.groupValues.drop(3).first { it.isNotEmpty() || address.groupValues.drop(3).all(String::isEmpty) }, folder)
                ?: return@replaceEach null
            if (isLink && !STYLESHEET.containsMatchIn(tag.value)) return@replaceEach null
            val payload = file(path) ?: return@replaceEach null
            if (isLink) {
                "<style>" + (stylesheet(payload, path, emptyList()) ?: return@replaceEach null) + "</style>"
            } else {
                // A srcset would win over the picture and cannot load here.
                val picture = dataUri(payload) ?: return@replaceEach null
                tag.value.replaceRange(address.range, address.groupValues[1] + '"' + picture + '"').replace(SRCSET, "")
            }
        }

        /** A tag with only a srcset keeps its first picture. */
        private suspend fun firstOfSrcset(tag: String, folder: List<String>): String? {
            val value = SRCSET.find(tag)?.groups?.get(1) ?: return null
            val (address, size) = SRCSET_FIRST.find(value.value.trim('"', '\''))?.destructured ?: return null
            val picture = resolve(address, folder)?.let { file(it) }?.let(::dataUri) ?: return null
            return tag.replaceRange(value.range, '"' + picture + size.trimEnd() + '"')
        }

        /** The rules of the stylesheet [path]; null when it is too much, or imports itself through [importing]. */
        private suspend fun stylesheet(payload: HostMediaPayload, path: String, importing: List<String>): String? {
            if (path in importing || importing.size > MAX_IMPORT_DEPTH) return null
            val css = payload.bytes.toString(Charsets.UTF_8)
            if (!fits(css.length)) return null
            return styles(css, folderOf(path), importing + path).replace("</style", "<\\/style", ignoreCase = true)
        }

        private suspend fun styles(css: String, folder: List<String>, importing: List<String> = emptyList()): String = replaceEach(CSS_ADDRESS, css) { match ->
            val groups = match.groupValues
            val imported = groups.subList(1, 4).firstOrNull { it.isNotEmpty() }
            val path = resolve(imported ?: groups.subList(5, 8).firstOrNull { it.isNotEmpty() } ?: return@replaceEach null, folder)
            val payload = path?.let { file(it) } ?: return@replaceEach null
            if (imported == null) return@replaceEach dataUri(payload)?.let { "url($it)" }
            stylesheet(payload, path, importing)?.let { conditioned(it, groups[4].trim()) }
        }

        /** [rules] under the conditions of their @import: a layer, then supports(), then media. */
        private fun conditioned(rules: String, conditions: String): String {
            var media = conditions
            val layer = IMPORT_LAYER.find(media)?.also { media = media.substring(it.value.length).trim() }
            val supports = IMPORT_SUPPORTS.find(media)?.let { start ->
                var depth = 0
                val end = media.indices.firstOrNull { at ->
                    if (media[at] == '(') depth++ else if (media[at] == ')') depth--
                    at >= start.value.length && depth == 0
                } ?: return@let null
                media.substring(start.value.length, end + 1).also { media = media.substring(end + 1).trim() }
            }
            var shown = rules
            if (layer != null) shown = "@layer ${layer.groupValues[1].trim()}{$shown}"
            if (supports != null) shown = "@supports $supports{$shown}"
            return if (media.isEmpty()) shown else "@media $media{$shown}"
        }

        /** Null when the page has taken in as much as it may. */
        private fun dataUri(payload: HostMediaPayload): String? {
            if (!fits((payload.bytes.size + 2) / 3 * 4)) return null
            val type = payload.mimeType.substringBefore(';').trim().ifEmpty { "application/octet-stream" }
            return "data:" + type.filter { it.isLetterOrDigit() || it in "/+-." } + ";base64," + Base64.encodeToString(payload.bytes, Base64.NO_WRAP)
        }

        /** [Regex.replace] with a suspending [change]; null keeps the match. */
        private suspend fun replaceEach(regex: Regex, text: String, change: suspend (MatchResult) -> String?): String {
            val out = StringBuilder(text.length)
            var end = 0
            for (match in regex.findAll(text)) {
                out.append(text, end, match.range.first).append(change(match) ?: match.value)
                end = match.range.last + 1
            }
            return out.append(text, end, text.length).toString()
        }
    }
}
