package si.goat.mobile.features.richcontent.code

import si.goat.mobile.features.richcontent.RustWave2RichContentAdapter
import si.goat.mobile.features.richcontent.Wave2RichDocumentSegment
import si.goat.mobile.features.richcontent.livehtml.fencedCodeBlock
import si.goat.mobile.features.richcontent.markdown.MARKDOWN_FENCE_LINE
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownBridge
import si.goat.mobile.features.richcontent.markdown.isEcmaScriptWhitespace

/**
 * Fences RN's enriched-markdown colours natively (`cpp/highlight/CodeBlockLanguages.cpp` entries
 * with a default grammar). Ported from `apps/mobile/src/native/codeBlockMarkdown.ts`.
 */
val NATIVE_HIGHLIGHT_FENCES: Set<String> = setOf(
    "bash",
    "c",
    "css",
    "go",
    "golang",
    "html",
    "java",
    "javascript",
    "js",
    "json",
    "jsx",
    "markdown",
    "md",
    "py",
    "python",
    "rs",
    "rust",
    "sh",
    "shell",
    "ts",
    "tsx",
    "typescript",
    "yaml",
    "yml",
    "zsh",
)

/**
 * Above this character count a finished fence stays plain so large dumps never explode
 * Compose text spans. Matches RN `MAX_CHAT_HIGHLIGHT_CHARACTERS` (`codeBlockMarkdown.ts:39`).
 */
const val MAX_CHAT_HIGHLIGHT_CHARACTERS: Int = 16_000

/**
 * Single lines longer than this stay plain so minified bundles never generate thousands of spans.
 * Matches RN `MAX_HIGHLIGHTED_LINE_LENGTH` (`lib/highlights.ts:24`).
 */
const val MAX_HIGHLIGHTED_LINE_LENGTH: Int = 1_000

private val FENCE_LINE = MARKDOWN_FENCE_LINE

/**
 * Header display names matching RN's `CodeBlockLanguages.cpp` (`kLanguageNames`) and
 * `HighlightedCodeBlock.tsx` (`FENCE_DISPLAY_NAMES`).
 */
private val FENCE_DISPLAY_NAMES: Map<String, String> = mapOf(
    "bash" to "Bash",
    "c" to "C",
    "cc" to "C++",
    "cpp" to "C++",
    "cs" to "C#",
    "csharp" to "C#",
    "css" to "CSS",
    "cxx" to "C++",
    "dockerfile" to "Dockerfile",
    "go" to "Go",
    "golang" to "Go",
    "graphql" to "GraphQL",
    "html" to "HTML",
    "java" to "Java",
    "javascript" to "JavaScript",
    "js" to "JavaScript",
    "json" to "JSON",
    "jsx" to "JSX",
    "markdown" to "Markdown",
    "md" to "Markdown",
    "objc" to "Objective-C",
    "objectivec" to "Objective-C",
    "php" to "PHP",
    "py" to "Python",
    "python" to "Python",
    "rb" to "Ruby",
    "rs" to "Rust",
    "ruby" to "Ruby",
    "rust" to "Rust",
    "scss" to "SCSS",
    "sh" to "Shell",
    "shell" to "Shell",
    "sql" to "SQL",
    "swift" to "Swift",
    "toml" to "TOML",
    "ts" to "TypeScript",
    "tsx" to "TSX",
    "typescript" to "TypeScript",
    "xml" to "XML",
    "yaml" to "YAML",
    "yml" to "YAML",
    "zsh" to "Zsh",
)

/**
 * Returns a fenced markdown block for [code] using a backtick fence longer than any backtick run
 * contained inside [code]. Ported from `codeBlockMarkdown.ts:31-35`.
 */
fun fencedCodeMarkdown(code: String, language: String): String =
    fencedCodeBlock(language = language, code = code)

/**
 * Returns the code body of a fence left unclosed at the end of [markdown] (while streaming),
 * or null if every fence in [markdown] is closed. Delegates to Rust Wave-2 `rich_extract_segments_json`
 * and `parseRichMarkdownWithOptions` (`LANE-RS-7`) when available, falling back to the linear scanner.
 */
fun openFenceCode(markdown: String): String? {
    RustWave2RichContentAdapter.extractSegmentsOrNull(markdown)?.let { extracted ->
        if (!extracted.endsInsideOpenFence) return null
        val tailBlock = extracted.segments.lastOrNull() as? Wave2RichDocumentSegment.RichBlock
        if (tailBlock != null && !tailBlock.isClosed) return tailBlock.rawContent
    }
    val rustDoc = RustRichMarkdownBridge.parseRichMarkdownOrNull(
        markdown = markdown,
        options = si.goat.mobile.features.richcontent.markdown.RustRichMarkdownOptions(
            maskFrontmatter = false,
            enableDetails = false,
            enableMath = false,
            enableGithubAlerts = false,
        ),
    )
    if (rustDoc != null) {
        return RustRichMarkdownBridge.extractOpenFenceCode(rustDoc)
    }
    var openMarker: String? = null
    var openStart = 0
    val lines = markdown.split("\n")
    for ((index, line) in lines.withIndex()) {
        val match = FENCE_LINE.matchEntire(line) ?: continue
        val marker = match.groupValues[1]
        val rest = match.groupValues[2]
        if (openMarker == null) {
            openMarker = marker
            openStart = index + 1
        } else if (
            marker[0] == openMarker[0] &&
            marker.length >= openMarker.length &&
            rest.all(::isEcmaScriptWhitespace)
        ) {
            openMarker = null
        }
    }
    return if (openMarker == null) null else lines.subList(openStart, lines.size).joinToString("\n")
}

/**
 * Returns true when a code fence is finished and within [MAX_CHAT_HIGHLIGHT_CHARACTERS].
 * [openCode] is the result of [openFenceCode] or [streamingFenceCode].
 * Ported from `codeBlockMarkdown.ts:62-64`.
 */
fun fenceHighlightable(code: String, openCode: String?): Boolean =
    code.length <= MAX_CHAT_HIGHLIGHT_CHARACTERS && openCode?.trimEnd() != code.trimEnd()

/**
 * Returns the open fence's code while [streaming] is true; a finished message's unclosed fence
 * is treated as complete. Ported from `codeBlockMarkdown.ts:67-69`.
 */
fun streamingFenceCode(markdown: String, streaming: Boolean): String? =
    if (streaming) openFenceCode(markdown) else null

/** Renderer kind selected for a markdown code fence (`codeBlockMarkdown.ts:71-75`). */
sealed interface CodeFenceRenderer {
    data object Mermaid : CodeFenceRenderer
    data object Math : CodeFenceRenderer
    data class Highlight(val language: String) : CodeFenceRenderer
    data object Native : CodeFenceRenderer
}

/**
 * Selects the renderer for a code fence: mermaid first, math only when [mathRenderingEnabled],
 * then [NATIVE_HIGHLIGHT_FENCES], otherwise [resolveHighlightLanguage].
 * Ported from `codeBlockMarkdown.ts:78-85`.
 */
fun codeFenceRenderer(fence: String, mathRenderingEnabled: Boolean): CodeFenceRenderer {
    if (fence == "mermaid") return CodeFenceRenderer.Mermaid
    if (fence == "math" && mathRenderingEnabled) return CodeFenceRenderer.Math
    val name = fence.lowercase()
    if (name in NATIVE_HIGHLIGHT_FENCES) return CodeFenceRenderer.Native
    val language = resolveHighlightLanguage(language = name)
    return if (language == "text") CodeFenceRenderer.Native else CodeFenceRenderer.Highlight(language)
}

/**
 * Display label for a code block frame header, matching RN's `CodeBlockLanguages.cpp` and
 * `HighlightedCodeBlock.tsx`. Returns `""` when [language] is null or blank.
 */
fun displayLanguageName(language: String?): String {
    val trimmed = language?.trim().orEmpty()
    if (trimmed.isEmpty()) return ""
    val lower = trimmed.lowercase()
    return FENCE_DISPLAY_NAMES[lower] ?: lower.replaceFirstChar { it.uppercaseChar() }
}
