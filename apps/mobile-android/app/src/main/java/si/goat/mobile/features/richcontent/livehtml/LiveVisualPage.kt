package si.goat.mobile.features.richcontent.livehtml

/** The largest text the host keeps for one artifact (goat2-contracts ARTIFACT_MAX_TEXT_BYTES), so every stored page has a preview. */
const val ARTIFACT_PREVIEW_MAX_BYTES: Int = 1024 * 1024

/** Whether [html] is over the [maxBytes] of UTF-8 a surface shows. It is then not shown at all: a cut page has broken scripts. */
fun exceedsLiveVisualLimit(html: String, maxBytes: Int): Boolean = utf8ByteCountUpTo(html, maxBytes) > maxBytes

private const val DOCTYPE = "<!doctype"
private val PAGE_TAGS = listOf("<html", "<head", "<body")

/** Where the first tag of [html] starts, after white space, a byte order mark and comments. */
private fun firstTagIndex(html: String): Int {
    var at = 0
    while (at < html.length) {
        if (html[at].isWhitespace() || html[at] == '\uFEFF') {
            at += 1
        } else if (html.startsWith("<!--", at)) {
            val end = html.indexOf("-->", at + 4)
            if (end < 0) return html.length
            at = end + 3
        } else {
            return at
        }
    }
    return at
}

/** Whether [html] is a page of its own. Anything else is a fragment, which needs GOAT's styles around it. */
fun isHtmlPage(html: String): Boolean {
    val at = firstTagIndex(html)
    return hasHtmlDoctypeAt(html, at) || PAGE_TAGS.any { startsWithWord(html, it, at) }
}

private fun startsWithWord(html: String, word: String, at: Int): Boolean =
    html.startsWith(word, at, ignoreCase = true) && html.getOrNull(at + word.length)?.isLetterOrDigit() != true

private fun hasHtmlDoctypeAt(html: String, at: Int): Boolean {
    if (!html.startsWith(DOCTYPE, at, ignoreCase = true)) return false
    var name = at + DOCTYPE.length
    while (html.getOrNull(name)?.isWhitespace() == true) name += 1
    return startsWithWord(html, "html", name)
}

private val HOST_BOOTSTRAP_STYLE_IDS = setOf(
    "goat-viz-theme",
    "goat-viz-theme-overrides",
    "goat-viz-kit",
    "goat-theme",
)

private val HOST_BOOTSTRAP_SCRIPT_IDS = setOf(
    "goat-viz-chart-runtime",
    "goat-viz-bootstrap",
)

private val DOCTYPE_TAG_REGEX = Regex("""<!doctype\s+html\b[^>]*>""", RegexOption.IGNORE_CASE)
private val HTML_OPEN_TAG_REGEX = Regex("""<html\b[^>]*>""", RegexOption.IGNORE_CASE)
private val HTML_CLOSE_TAG_REGEX = Regex("""</html\s*>""", RegexOption.IGNORE_CASE)
private val HEAD_OPEN_REGEX = Regex("""<head\b[^>]*>""", RegexOption.IGNORE_CASE)
private val HEAD_CLOSE_REGEX = Regex("""</head\s*>""", RegexOption.IGNORE_CASE)
private val BODY_OPEN_REGEX = Regex("""<body\b[^>]*>""", RegexOption.IGNORE_CASE)
private val BODY_CLOSE_REGEX = Regex("""</body\s*>""", RegexOption.IGNORE_CASE)
private val STYLE_BLOCK_REGEX = Regex("""<style\b([^>]*)>([\s\S]*?)</style\s*>""", RegexOption.IGNORE_CASE)
private val SCRIPT_BLOCK_REGEX = Regex("""<script\b([^>]*)>([\s\S]*?)</script\s*>""", RegexOption.IGNORE_CASE)
private val ELEMENT_ID_ATTR_REGEX = Regex("""\bid\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))""", RegexOption.IGNORE_CASE)
private val VIZ_ROOT_OPEN_REGEX = Regex("""^<div\b[^>]*\bid\s*=\s*(?:"goat-viz-root"|'goat-viz-root'|goat-viz-root)[^>]*>""", RegexOption.IGNORE_CASE)

private fun extractElementId(attrs: String): String? {
    val match = ELEMENT_ID_ATTR_REGEX.find(attrs) ?: return null
    return match.groupValues.drop(1).firstOrNull { it.isNotEmpty() }?.trim()?.lowercase()
}

private fun isHostBootstrapStyleAttrs(attrs: String): Boolean {
    val id = extractElementId(attrs) ?: return false
    return id in HOST_BOOTSTRAP_STYLE_IDS
}

private fun isHostBootstrapScript(attrs: String, body: String): Boolean {
    val id = extractElementId(attrs)
    if (id != null && id in HOST_BOOTSTRAP_SCRIPT_IDS) return true
    return body.contains("__goatTakeBridgeSecret") ||
        body.contains("__goatSandboxEgressLocked") ||
        body.contains("goat-viz-theme-overrides") ||
        body.contains("window.__goatVizPatch") ||
        body.contains(""""__goatVizPatch"""")
}

/**
 * Prepares a host-stored `html.render` attachment document for injection into Android's
 * sandboxed [LiveVisualWebViewSurface] shell:
 * - Plain HTML/SVG fragments (including ones whose JS strings mention `"<body>"` or `"<html>"`)
 *   pass through unchanged.
 * - Full host-bootstrapped documents (`<!doctype html><html>...`, with or without `<body>`) strip
 *   ONLY the host's `html_bootstrap.html` / egress-lockdown / pre-injected chart-runtime boilerplate
 *   while preserving author `<style>` and `<script>` blocks from `<head>` and all `<body>` content.
 */
fun extractHtmlRenderVisualFragment(rawHtml: String): String {
    if (rawHtml.isBlank()) return ""
    if (!isHtmlPage(rawHtml)) return rawHtml

    val headOpen = HEAD_OPEN_REGEX.find(rawHtml)
    val headClose = headOpen?.let { HEAD_CLOSE_REGEX.find(rawHtml, it.range.last + 1) }
    val authorHeadBlocks = if (headOpen != null && headClose != null) {
        val headContent = rawHtml.substring(headOpen.range.last + 1, headClose.range.first)
        val preserved = mutableListOf<Pair<Int, String>>()
        for (match in STYLE_BLOCK_REGEX.findAll(headContent)) {
            if (!isHostBootstrapStyleAttrs(match.groupValues[1])) {
                preserved.add(match.range.first to match.value)
            }
        }
        for (match in SCRIPT_BLOCK_REGEX.findAll(headContent)) {
            if (!isHostBootstrapScript(match.groupValues[1], match.groupValues[2])) {
                preserved.add(match.range.first to match.value)
            }
        }
        preserved.sortBy { it.first }
        preserved.joinToString(separator = "") { it.second }
    } else {
        ""
    }

    val searchAfterHead = headClose?.let { it.range.last + 1 } ?: 0
    val bodyOpen = BODY_OPEN_REGEX.find(rawHtml, searchAfterHead)
    val bodyClose = bodyOpen?.let { open ->
        BODY_CLOSE_REGEX.findAll(rawHtml, open.range.last + 1).lastOrNull()
    }
    val rawBody = when {
        bodyOpen != null && bodyClose != null -> rawHtml.substring(bodyOpen.range.last + 1, bodyClose.range.first)
        bodyOpen != null -> rawHtml.substring(bodyOpen.range.last + 1)
        else -> {
            // Document without explicit <body>: strip document/head wrappers so <title> and head boilerplate never leak.
            val withoutHead = if (headOpen != null && headClose != null) {
                rawHtml.substring(0, headOpen.range.first) + rawHtml.substring(headClose.range.last + 1)
            } else {
                rawHtml
            }
            withoutHead
                .replace(DOCTYPE_TAG_REGEX, "")
                .replace(HTML_OPEN_TAG_REGEX, "")
                .replace(HTML_CLOSE_TAG_REGEX, "")
        }
    }

    val cleanedBody = rawBody
        .replace(STYLE_BLOCK_REGEX) { match ->
            if (isHostBootstrapStyleAttrs(match.groupValues[1])) "" else match.value
        }
        .replace(SCRIPT_BLOCK_REGEX) { match ->
            if (isHostBootstrapScript(match.groupValues[1], match.groupValues[2])) "" else match.value
        }
        .trim()

    val unwrappedBody = unwrapLoneVizRootDiv(cleanedBody)

    return buildString(authorHeadBlocks.length + unwrappedBody.length + 1) {
        if (authorHeadBlocks.isNotEmpty()) {
            append(authorHeadBlocks)
        }
        append(unwrappedBody)
    }.trim()
}

private val DIV_TAG_REGEX = Regex("""<(/?)div\b[^>]*>""", RegexOption.IGNORE_CASE)

private fun unwrapLoneVizRootDiv(html: String): String {
    val openMatch = VIZ_ROOT_OPEN_REGEX.find(html) ?: return html
    if (!html.endsWith("</div>", ignoreCase = true)) return html
    var depth = 1
    var cursor = openMatch.range.last + 1
    while (cursor < html.length) {
        val next = DIV_TAG_REGEX.find(html, cursor) ?: break
        val isClosing = next.groupValues[1] == "/"
        if (isClosing) {
            depth -= 1
            if (depth == 0) {
                return if (next.range.last == html.lastIndex) {
                    html.substring(openMatch.range.last + 1, next.range.first).trim()
                } else {
                    html
                }
            }
        } else {
            depth += 1
        }
        cursor = next.range.last + 1
    }
    return html
}
