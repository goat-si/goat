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
    private val TAG = Regex("""<(img|source|link|input|video)\b[^>]*>""", RegexOption.IGNORE_CASE)
    private val ADDRESS = Regex("""(\s(?:src|href|poster)\s*=\s*)("([^"]*)"|'([^']*)'|([^\s"'>]+))""", RegexOption.IGNORE_CASE)
    private val STYLESHEET = Regex("""\brel\s*=\s*["']?[^"'>]*\bstylesheet\b""", RegexOption.IGNORE_CASE)
    private val CSS_URL = Regex("""url\(\s*(?:"([^"]*)"|'([^']*)'|([^)"'\s]+))\s*\)""", RegexOption.IGNORE_CASE)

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

        private suspend fun file(path: String): HostMediaPayload? {
            if (path in loaded) return loaded[path]
            if (loaded.size >= MAX_ASSETS || bytesLeft <= 0) return null
            val payload = (load(path) as? CoreValueResult.Success)?.value?.takeIf { it.bytes.size <= bytesLeft }
            if (payload != null) bytesLeft -= payload.bytes.size
            loaded[path] = payload
            return payload
        }

        suspend fun page(html: String, folder: List<String>): String = replaceEach(TAG, html) { tag ->
            val isLink = tag.groupValues[1].equals("link", ignoreCase = true)
            val address = ADDRESS.find(tag.value) ?: return@replaceEach null
            val path = resolve(address.groupValues.drop(3).first { it.isNotEmpty() || address.groupValues.drop(3).all(String::isEmpty) }, folder)
                ?: return@replaceEach null
            if (isLink && !STYLESHEET.containsMatchIn(tag.value)) return@replaceEach null
            val payload = file(path) ?: return@replaceEach null
            if (isLink) {
                val css = styles(payload.bytes.toString(Charsets.UTF_8), folderOf(path))
                "<style>" + css.replace("</style", "<\\/style", ignoreCase = true) + "</style>"
            } else {
                tag.value.replaceRange(address.range, address.groupValues[1] + '"' + dataUri(payload) + '"')
            }
        }

        private suspend fun styles(css: String, folder: List<String>): String = replaceEach(CSS_URL, css) { match ->
            val address = match.groupValues.drop(1).firstOrNull { it.isNotEmpty() } ?: return@replaceEach null
            val payload = resolve(address, folder)?.let { file(it) } ?: return@replaceEach null
            "url(\"" + dataUri(payload) + "\")"
        }

        private fun dataUri(payload: HostMediaPayload): String {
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
