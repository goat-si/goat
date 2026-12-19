package si.goat.mobile.features.pullrequests.detail

/**
 * Pure Kotlin Markdown parser and attachment extractor for PR descriptions, porting the subset
 * rendered by RN `PullRequestMarkdown.tsx`, `pullRequestDescriptionContent.ts`, `botBadgeImages.ts`,
 * and `markdownTaskList.ts` without adding any third-party dependency.
 */
enum class PullRequestAttachmentKind { IMAGE, VIDEO, UNKNOWN }

data class PullRequestDescriptionAttachment(
    val uri: String,
    val caption: String,
    val kind: PullRequestAttachmentKind,
)

sealed interface PullRequestMarkdownBlock {
    data class Heading(val level: Int, val text: String) : PullRequestMarkdownBlock
    data class Paragraph(val text: String) : PullRequestMarkdownBlock
    data class TaskItem(val text: String, val checked: Boolean, val markerOffset: Int) : PullRequestMarkdownBlock
    data class BulletItem(val text: String) : PullRequestMarkdownBlock
    data class OrderedItem(val number: String, val text: String) : PullRequestMarkdownBlock
    data class Blockquote(val text: String) : PullRequestMarkdownBlock
    data class CodeBlock(val language: String?, val code: String) : PullRequestMarkdownBlock
    data class Table(val headers: List<String>, val rows: List<List<String>>) : PullRequestMarkdownBlock
    data object HorizontalRule : PullRequestMarkdownBlock
}

sealed interface PullRequestInlineSpan {
    data class Plain(val text: String) : PullRequestInlineSpan
    data class Bold(val text: String) : PullRequestInlineSpan
    data class Italic(val text: String) : PullRequestInlineSpan
    data class Strike(val text: String) : PullRequestInlineSpan
    data class Code(val text: String) : PullRequestInlineSpan
    data class Link(val label: String, val url: String) : PullRequestInlineSpan
}

object PullRequestMarkdownLogic {
    private val BOT_BADGE_PREFIXES = listOf(
        "static.devin.ai/assets/",
        "cursor.com/assets/images/",
        "storage.googleapis.com/coderabbit_public_assets/",
        "greptile-static-assets.s3.amazonaws.com/badges/",
        "static.graphite.dev/",
        "qodo.ai/wp-content/uploads/",
        "cubic.dev/buttons/",
        "github.githubassets.com/static/images/icons/copilot-code-review/",
        "gstatic.com/codereviewagent/",
        "vercel.com/vercel-agent-view-suggestion-",
        "agents-vade-review.vercel.sh/",
        "new-codeant-butcket.s3.us-west-1.amazonaws.com/badges/",
        "pr-comments-assets.blacksmith.sh/",
        "app.roocode.com/cloud-agents/github/",
        "app.parameter.ai/_static/icons/",
        "img.shields.io/",
        "raster.shields.io/",
        "dependabot-badges.githubapp.com/",
        "developer.mend.io/api/mc/badges/",
        "api.securityscorecards.dev/projects/",
        "github-app-statics.socket.dev/",
        "static.deepsource.com/comment_artifacts/",
        "sonarsource.github.io/sonarcloud-github-static-resources/",
        "codescene.io/imgs/svg/",
        "app.codecov.io/gh/",
        "github.com/codecov/engineering-team/assets/",
        "codspeed.io/pr-report/",
        "static.trunk.io/assets/",
        "res.cloudinary.com/snyk/",
        "api.segment.io/v1/pixel/",
        "cla-assistant.io/pull/badge/",
        "vercel.com/static/status/",
        "vercel.com/api/www/avatar",
        "app.netlify.com/qr-code/",
        "workers.cloudflare.com/logo.svg",
        "user-images.githubusercontent.com/23264/106598434-9e719e00-654f-11eb-9e59-6167043cfa01.png",
        "qr.expo.dev/",
    )

    private val HEADING_REGEX = Regex("""^(#{1,6})\s+(.+?)\s*#*$""")
    private val TASK_REGEX = Regex("""^(\s*[-*+]\s+\[)([ xX])(\]\s*)(.*)$""")
    private val BULLET_REGEX = Regex("""^\s*[-*+]\s+(.+)$""")
    private val ORDERED_REGEX = Regex("""^\s*(\d+\.)\s+(.+)$""")
    private val HR_REGEX = Regex("""^\s*(?:[-*_]\s*){3,}$""")
    private val TABLE_SEP_REGEX = Regex("""^\s*\|?(\s*:?-{3,}:?\s*\|)+\s*:?-{3,}:?\s*\|?\s*$""")
    private val MD_IMAGE_REGEX = Regex("""!\[([^\]]*)]\((https?://[^)\s]+)(?:\s+"([^"]*)")?\)""", RegexOption.IGNORE_CASE)
    private val HTML_IMG_REGEX = Regex("""<img\b[^>]*\bsrc\s*=\s*["'](https?://[^"']+)["'][^>]*>""", RegexOption.IGNORE_CASE)
    private val HTML_ALT_REGEX = Regex("""\balt\s*=\s*["']([^"']*)["']""", RegexOption.IGNORE_CASE)
    private val HTML_VIDEO_REGEX = Regex("""<(?:video|source)\b[^>]*\bsrc\s*=\s*["'](https?://[^"']+)["'][^>]*>""", RegexOption.IGNORE_CASE)
    private val VIDEO_EXT = setOf("mp4", "mov", "webm", "m4v", "ogv")

    /** isBotBadgeImage (botBadgeImages.ts:43-46). */
    fun isBotBadgeImage(href: String): Boolean {
        val path = href.replace(Regex("^https?://(?:www\\.)?", RegexOption.IGNORE_CASE), "").lowercase()
        return BOT_BADGE_PREFIXES.any { path.startsWith(it) }
    }

    /** pullRequestDescriptionContent (pullRequestDescriptionContent.ts:13-57). */
    fun extractAttachments(markdown: String): List<PullRequestDescriptionAttachment> {
        val seen = LinkedHashMap<String, PullRequestDescriptionAttachment>()
        fun add(url: String, caption: String?, fallbackKind: PullRequestAttachmentKind) {
            if (!isWebUrl(url) || isBotBadgeImage(url) || url in seen) return
            val ext = url.substringBefore('?').substringBefore('#').substringAfterLast('.', "").lowercase()
            val kind = if (ext in VIDEO_EXT) PullRequestAttachmentKind.VIDEO else fallbackKind
            val cleanCaption = caption?.trim().takeIf { !it.isNullOrEmpty() }
                ?: if (kind == PullRequestAttachmentKind.VIDEO) {
                    "Video"
                } else {
                    fileNameFromUrl(url) ?: "Image"
                }
            seen[url] = PullRequestDescriptionAttachment(uri = url, caption = cleanCaption, kind = kind)
        }
        MD_IMAGE_REGEX.findAll(markdown).forEach { m ->
            add(m.groupValues[2], m.groupValues[1].ifBlank { m.groupValues[3] }, PullRequestAttachmentKind.IMAGE)
        }
        HTML_IMG_REGEX.findAll(markdown).forEach { m ->
            val alt = HTML_ALT_REGEX.find(m.value)?.groupValues?.get(1)
            add(m.groupValues[1], alt, PullRequestAttachmentKind.IMAGE)
        }
        HTML_VIDEO_REGEX.findAll(markdown).forEach { m ->
            add(m.groupValues[1], "Video", PullRequestAttachmentKind.VIDEO)
        }
        return seen.values.toList()
    }

    /** setMarkdownTaskChecked: toggles the marker character at [markerOffset] between ' ' and 'x'. */
    fun setTaskChecked(markdown: String, markerOffset: Int, checked: Boolean): String {
        if (markerOffset !in markdown.indices) return markdown
        val current = markdown[markerOffset]
        if (current != ' ' && current != 'x' && current != 'X') return markdown
        val replacement = if (checked) 'x' else ' '
        if (current == replacement) return markdown
        return markdown.substring(0, markerOffset) + replacement + markdown.substring(markerOffset + 1)
    }

    /** Splits PR description markdown into blocks while tracking exact task-list marker offsets. */
    fun parseBlocks(markdown: String): List<PullRequestMarkdownBlock> {
        if (markdown.isBlank()) return emptyList()
        val lineEntries = splitLinesWithOffsets(markdown)
        val blocks = mutableListOf<PullRequestMarkdownBlock>()
        var i = 0
        while (i < lineEntries.size) {
            val (line, lineOffset) = lineEntries[i]
            val trimmed = line.trim()
            if (trimmed.isEmpty()) {
                i++
                continue
            }
            if (trimmed.startsWith("```") || trimmed.startsWith("~~~")) {
                val fence = trimmed.take(3)
                val lang = trimmed.drop(3).trim().takeIf { it.isNotEmpty() }
                val codeLines = mutableListOf<String>()
                i++
                while (i < lineEntries.size && !lineEntries[i].first.trimStart().startsWith(fence)) {
                    codeLines.add(lineEntries[i].first)
                    i++
                }
                if (i < lineEntries.size) i++
                blocks.add(PullRequestMarkdownBlock.CodeBlock(lang, codeLines.joinToString("\n")))
                continue
            }
            if (HR_REGEX.matches(line)) {
                blocks.add(PullRequestMarkdownBlock.HorizontalRule)
                i++
                continue
            }
            val headingMatch = HEADING_REGEX.matchEntire(trimmed)
            if (headingMatch != null) {
                blocks.add(
                    PullRequestMarkdownBlock.Heading(
                        headingMatch.groupValues[1].length,
                        headingMatch.groupValues[2].trim(),
                    ),
                )
                i++
                continue
            }
            val taskMatch = TASK_REGEX.matchEntire(line)
            if (taskMatch != null) {
                val markerOffset = lineOffset + taskMatch.groupValues[1].length
                val checked = taskMatch.groupValues[2].equals("x", ignoreCase = true)
                blocks.add(PullRequestMarkdownBlock.TaskItem(taskMatch.groupValues[4].trim(), checked, markerOffset))
                i++
                continue
            }
            val bulletMatch = BULLET_REGEX.matchEntire(line)
            if (bulletMatch != null) {
                blocks.add(PullRequestMarkdownBlock.BulletItem(bulletMatch.groupValues[1].trim()))
                i++
                continue
            }
            val orderedMatch = ORDERED_REGEX.matchEntire(line)
            if (orderedMatch != null) {
                blocks.add(
                    PullRequestMarkdownBlock.OrderedItem(
                        orderedMatch.groupValues[1],
                        orderedMatch.groupValues[2].trim(),
                    ),
                )
                i++
                continue
            }
            if (trimmed.startsWith(">")) {
                val quoteLines = mutableListOf<String>()
                while (i < lineEntries.size && lineEntries[i].first.trimStart().startsWith(">")) {
                    quoteLines.add(lineEntries[i].first.trimStart().removePrefix(">").trimStart())
                    i++
                }
                blocks.add(PullRequestMarkdownBlock.Blockquote(quoteLines.joinToString("\n")))
                continue
            }
            if (line.contains("|") && i + 1 < lineEntries.size && TABLE_SEP_REGEX.matches(lineEntries[i + 1].first)) {
                val headers = parseTableRow(line)
                i += 2
                val rows = mutableListOf<List<String>>()
                while (i < lineEntries.size && lineEntries[i].first.contains("|") && lineEntries[i].first.isNotBlank()) {
                    rows.add(parseTableRow(lineEntries[i].first))
                    i++
                }
                blocks.add(PullRequestMarkdownBlock.Table(headers, rows))
                continue
            }
            val paragraphLines = mutableListOf<String>()
            while (i < lineEntries.size) {
                val cur = lineEntries[i].first
                val curTrimmed = cur.trim()
                if (curTrimmed.isEmpty() ||
                    curTrimmed.startsWith("```") ||
                    curTrimmed.startsWith("~~~") ||
                    curTrimmed.startsWith(">") ||
                    HR_REGEX.matches(cur) ||
                    HEADING_REGEX.matches(curTrimmed) ||
                    TASK_REGEX.matches(cur) ||
                    BULLET_REGEX.matches(cur) ||
                    ORDERED_REGEX.matches(cur)
                ) {
                    break
                }
                val cleaned = stripStandaloneHtmlMedia(cur)
                if (cleaned.isNotBlank()) paragraphLines.add(cleaned)
                i++
            }
            if (paragraphLines.isNotEmpty()) {
                blocks.add(PullRequestMarkdownBlock.Paragraph(paragraphLines.joinToString("\n")))
            }
        }
        return blocks
    }

    private val INLINE_TOKEN_REGEX = Regex(
        """`([^`\n]+)`|\[([^\]]+)]\((https?://[^)\s]+)\)|\*\*([^*]+)\*\*|~~([^~]+)~~|\*([^*]+)\*|(https?://[^\s<>()]+)|(?<![\w/])([#!])(\d+)\b""",
    )

    /** Parses inline markdown spans + GitHub/GitLab issue/PR reference autolinks. */
    fun parseInline(
        text: String,
        provider: String? = null,
        changeRequestUrl: String? = null,
    ): List<PullRequestInlineSpan> {
        if (text.isEmpty()) return emptyList()
        val spans = mutableListOf<PullRequestInlineSpan>()
        var cursor = 0
        for (match in INLINE_TOKEN_REGEX.findAll(text)) {
            if (match.range.first > cursor) {
                spans.add(PullRequestInlineSpan.Plain(text.substring(cursor, match.range.first)))
            }
            val code = match.groupValues[1]
            val linkLabel = match.groupValues[2]
            val linkUrl = match.groupValues[3]
            val bold = match.groupValues[4]
            val strike = match.groupValues[5]
            val italic = match.groupValues[6]
            val bareUrl = match.groupValues[7]
            val refPrefix = match.groupValues[8]
            val refNum = match.groupValues[9]
            when {
                code.isNotEmpty() -> spans.add(PullRequestInlineSpan.Code(code))
                linkLabel.isNotEmpty() && linkUrl.isNotEmpty() ->
                    spans.add(PullRequestInlineSpan.Link(linkLabel, linkUrl))
                bold.isNotEmpty() -> spans.add(PullRequestInlineSpan.Bold(bold))
                strike.isNotEmpty() -> spans.add(PullRequestInlineSpan.Strike(strike))
                italic.isNotEmpty() -> spans.add(PullRequestInlineSpan.Italic(italic))
                bareUrl.isNotEmpty() -> {
                    val trimmedUrl = bareUrl.trimEnd('.', ',', ';', ')', ']')
                    spans.add(PullRequestInlineSpan.Link(trimmedUrl, trimmedUrl))
                    if (trimmedUrl.length < bareUrl.length) {
                        spans.add(PullRequestInlineSpan.Plain(bareUrl.substring(trimmedUrl.length)))
                    }
                }
                refPrefix.isNotEmpty() && refNum.isNotEmpty() -> {
                    val resolved = resolveReferenceUrl(provider, changeRequestUrl, refPrefix, refNum)
                    val label = "$refPrefix$refNum"
                    if (resolved != null) {
                        spans.add(PullRequestInlineSpan.Link(label, resolved))
                    } else {
                        spans.add(PullRequestInlineSpan.Plain(label))
                    }
                }
            }
            cursor = match.range.last + 1
        }
        if (cursor < text.length) {
            spans.add(PullRequestInlineSpan.Plain(text.substring(cursor)))
        }
        return spans
    }

    private fun resolveReferenceUrl(
        provider: String?,
        changeRequestUrl: String?,
        prefix: String,
        number: String,
    ): String? {
        if (changeRequestUrl.isNullOrBlank()) return null
        return when {
            provider == "github" && prefix == "#" -> {
                val repoBase = changeRequestUrl.substringBefore("/pull/")
                if (repoBase != changeRequestUrl) "$repoBase/issues/$number" else null
            }
            provider == "gitlab" && (prefix == "#" || prefix == "!") -> {
                val repoBase = changeRequestUrl.substringBefore("/-/merge_requests/")
                if (repoBase != changeRequestUrl) {
                    val seg = if (prefix == "!") "merge_requests" else "issues"
                    "$repoBase/-/$seg/$number"
                } else {
                    null
                }
            }
            else -> null
        }
    }

    private fun splitLinesWithOffsets(source: String): List<Pair<String, Int>> {
        val result = mutableListOf<Pair<String, Int>>()
        var start = 0
        var i = 0
        while (i < source.length) {
            if (source[i] == '\n') {
                val end = if (i > start && source[i - 1] == '\r') i - 1 else i
                result.add(source.substring(start, end) to start)
                start = i + 1
            }
            i++
        }
        if (start <= source.length) {
            result.add(source.substring(start) to start)
        }
        return result
    }

    private fun parseTableRow(line: String): List<String> =
        line.trim().removePrefix("|").removeSuffix("|").split("|").map { it.trim() }

    private fun stripStandaloneHtmlMedia(line: String): String =
        line.replace(HTML_IMG_REGEX, "")
            .replace(HTML_VIDEO_REGEX, "")
            .replace(Regex("</?(?:video|source|details|summary|p|div|br)\\b[^>]*>", RegexOption.IGNORE_CASE), "")
            .replace(Regex("<!--.*?-->"), "")
            .trim()

    private fun isWebUrl(url: String): Boolean =
        url.startsWith("https://", ignoreCase = true) || url.startsWith("http://", ignoreCase = true)

    private fun fileNameFromUrl(url: String): String? =
        url.substringBefore('?').substringBefore('#').substringAfterLast('/').takeIf { it.isNotBlank() }
}
