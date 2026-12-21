package si.goat.mobile.features.richcontent.markdown

import android.content.Context
import android.graphics.BitmapFactory
import android.util.LruCache
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import java.text.Normalizer
import java.util.Collections
import java.util.Locale

/**
 * Resolved source-control brand mark bundled in `app/src/main/assets/link-icons/`.
 * Mirrors RN `MarkdownLinkIcon` (`apps/mobile/src/lib/markdownLinkIcons.ts`) and
 * `isMonochromeSourceControlIcon` (`packages/goat2-client/src/forge-definitions/definition.ts`).
 */
data class MarkdownSourceControlIcon(
    val kind: String,
    val assetPath: String,
    /** Monochrome marks (`currentColor` in RN) tint to the active link color; colored logos keep original pixels. */
    val tints: Boolean,
)

private val SOURCE_CONTROL_ICONS_BY_KIND: Map<String, MarkdownSourceControlIcon> = linkedMapOf(
    "github" to MarkdownSourceControlIcon("github", "link-icons/github.png", tints = true),
    "cursor-origin" to MarkdownSourceControlIcon("cursor-origin", "link-icons/cursor-origin.png", tints = true),
    "gitlab" to MarkdownSourceControlIcon("gitlab", "link-icons/gitlab.png", tints = false),
    "gitcafe" to MarkdownSourceControlIcon("gitcafe", "link-icons/gitcafe.png", tints = false),
    "forgejo" to MarkdownSourceControlIcon("forgejo", "link-icons/forgejo.png", tints = false),
    "bitbucket" to MarkdownSourceControlIcon("bitbucket", "link-icons/bitbucket.png", tints = false),
    "azure-devops" to MarkdownSourceControlIcon("azure-devops", "link-icons/azure-devops.png", tints = false),
)

private val PUBLIC_DOMAIN_TO_KIND: List<Pair<String, String>> = listOf(
    "github.com" to "github",
    "origin.cursor.com" to "cursor-origin",
    "gitlab.com" to "gitlab",
    "git.cafe" to "gitcafe",
    "codeberg.org" to "forgejo",
    "bitbucket.org" to "bitbucket",
    "dev.azure.com" to "azure-devops",
)

val ALL_LINK_ICON_ASSET_PATHS: List<String> = SOURCE_CONTROL_ICONS_BY_KIND.values.map { it.assetPath }

private val ALL_FILE_ICON_NAMES: List<String> = listOf(
    "agents", "astro", "babel", "bash", "biome", "bootstrap", "browserslist", "bun",
    "c", "claude", "cpp", "css", "database", "default", "docker", "eslint",
    "font", "git", "go", "graphql", "html", "image", "javascript", "json",
    "markdown", "mcp", "nextjs", "npm", "oxc", "pnpm", "postcss", "prettier",
    "python", "react", "ruby", "rust", "sass", "stylelint", "svelte", "svg",
    "svgo", "swift", "table", "tailwind", "terraform", "text", "typescript", "video",
    "vite", "vscode", "vue", "wasm", "webpack", "yml", "zig", "zip",
)

val ALL_FILE_ICON_ASSET_PATHS: List<String> = ALL_FILE_ICON_NAMES.map(::markdownFileIconAssetPath)

/** RN `VIDEO_FILE_EXTENSIONS` (`packages/goat2-client/src/shared/video.ts`). */
private val VIDEO_FILE_EXTENSIONS: Set<String> = setOf("avi", "m4v", "mkv", "mov", "mp4", "ogv", "webm")

private val FILE_POSITION_SUFFIX = Regex(""":\d+(?::\d+|-\d+)?$""")

/** Exact 1:1 mirror of RN `FILE_ICON_BY_NAME` (`apps/mobile/src/lib/markdownLinks.ts:34-130`). */
private val FILE_ICON_BY_NAME: Map<String, String> = mapOf(
    ".babelrc" to "babel",
    ".babelrc.json" to "babel",
    ".bash_profile" to "bash",
    ".bashrc" to "bash",
    ".browserslistrc" to "browserslist",
    ".dockerignore" to "docker",
    ".eslintignore" to "eslint",
    ".eslintrc" to "eslint",
    ".eslintrc.cjs" to "eslint",
    ".eslintrc.js" to "eslint",
    ".eslintrc.json" to "eslint",
    ".eslintrc.yaml" to "eslint",
    ".eslintrc.yml" to "eslint",
    ".gitattributes" to "git",
    ".gitignore" to "git",
    ".gitkeep" to "git",
    ".gitmodules" to "git",
    ".oxlintrc.json" to "oxc",
    ".postcssrc" to "postcss",
    ".postcssrc.json" to "postcss",
    ".postcssrc.yaml" to "postcss",
    ".postcssrc.yml" to "postcss",
    ".prettierignore" to "prettier",
    ".prettierrc" to "prettier",
    ".prettierrc.json" to "prettier",
    ".prettierrc.cjs" to "prettier",
    ".prettierrc.js" to "prettier",
    ".prettierrc.mjs" to "prettier",
    ".prettierrc.toml" to "prettier",
    ".prettierrc.yaml" to "prettier",
    ".prettierrc.yml" to "prettier",
    ".stylelintignore" to "stylelint",
    ".stylelintrc" to "stylelint",
    ".stylelintrc.cjs" to "stylelint",
    ".stylelintrc.js" to "stylelint",
    ".stylelintrc.json" to "stylelint",
    ".stylelintrc.mjs" to "stylelint",
    ".stylelintrc.yaml" to "stylelint",
    ".stylelintrc.yml" to "stylelint",
    ".terraform.lock.hcl" to "terraform",
    ".zprofile" to "bash",
    ".zshenv" to "bash",
    ".zshrc" to "bash",
    "agents.md" to "agents",
    "babel.config.js" to "babel",
    "babel.config.cjs" to "babel",
    "babel.config.json" to "babel",
    "babel.config.mjs" to "babel",
    "biome.json" to "biome",
    "biome.jsonc" to "biome",
    "bun.lock" to "bun",
    "bun.lockb" to "bun",
    "bunfig.toml" to "bun",
    "claude.md" to "claude",
    "compose.yaml" to "docker",
    "compose.yml" to "docker",
    "docker-compose.yaml" to "docker",
    "docker-compose.yml" to "docker",
    "docker-compose.override.yml" to "docker",
    "dockerfile" to "docker",
    "eslint.config.js" to "eslint",
    "eslint.config.cjs" to "eslint",
    "eslint.config.mjs" to "eslint",
    "eslint.config.mts" to "eslint",
    "eslint.config.ts" to "eslint",
    "gemfile" to "ruby",
    "next.config.js" to "nextjs",
    "next.config.mjs" to "nextjs",
    "next.config.mts" to "nextjs",
    "next.config.ts" to "nextjs",
    "package.json" to "npm",
    "pnpm-lock.yaml" to "pnpm",
    "pnpm-workspace.yaml" to "pnpm",
    "postcss.config.js" to "postcss",
    "postcss.config.cjs" to "postcss",
    "postcss.config.mjs" to "postcss",
    "postcss.config.ts" to "postcss",
    "prettier.config.js" to "prettier",
    "prettier.config.cjs" to "prettier",
    "prettier.config.mjs" to "prettier",
    "rakefile" to "ruby",
    "readme.md" to "markdown",
    "stylelint.config.js" to "stylelint",
    "stylelint.config.cjs" to "stylelint",
    "stylelint.config.mjs" to "stylelint",
    "svgo.config.js" to "svgo",
    "svgo.config.cjs" to "svgo",
    "svgo.config.mjs" to "svgo",
    "svgo.config.ts" to "svgo",
    "tailwind.config.js" to "tailwind",
    "tailwind.config.cjs" to "tailwind",
    "tailwind.config.mjs" to "tailwind",
    "tailwind.config.ts" to "tailwind",
    "tsconfig.json" to "typescript",
    "vite.config.js" to "vite",
    "vite.config.mjs" to "vite",
    "vite.config.mts" to "vite",
    "vite.config.ts" to "vite",
    "webpack.config.js" to "webpack",
    "webpack.config.babel.js" to "webpack",
    "webpack.config.cjs" to "webpack",
    "webpack.config.mjs" to "webpack",
    "webpack.config.ts" to "webpack",
)

/** Exact 1:1 mirror of RN `FILE_ICON_BY_EXTENSION` (`apps/mobile/src/lib/markdownLinks.ts:132-227`). */
private val FILE_ICON_BY_EXTENSION: Map<String, String> = mapOf(
    "7z" to "zip",
    "astro" to "astro",
    "avif" to "image",
    "code-workspace" to "vscode",
    "bash" to "bash",
    "bmp" to "image",
    "bz2" to "zip",
    "c" to "c",
    "cc" to "cpp",
    "cjs" to "javascript",
    "cpp" to "cpp",
    "cxx" to "cpp",
    "css" to "css",
    "csv" to "table",
    "cts" to "typescript",
    "db" to "database",
    "env" to "text",
    "env.development" to "text",
    "env.local" to "text",
    "env.production" to "text",
    "eot" to "font",
    "erb" to "ruby",
    "fish" to "bash",
    "gif" to "image",
    "go" to "go",
    "gql" to "graphql",
    "graphql" to "graphql",
    "gz" to "zip",
    "h" to "c",
    "hh" to "cpp",
    "hpp" to "cpp",
    "hxx" to "cpp",
    "htm" to "html",
    "html" to "html",
    "ico" to "image",
    "icns" to "image",
    "ini" to "text",
    "inl" to "cpp",
    "jar" to "zip",
    "jpeg" to "image",
    "jpg" to "image",
    "js" to "javascript",
    "jsx" to "react",
    "json" to "json",
    "jsonc" to "json",
    "less" to "css",
    "md" to "markdown",
    "mdx" to "markdown",
    "mdx.tsx" to "markdown",
    "mjs" to "javascript",
    "mts" to "typescript",
    "png" to "image",
    "postcss" to "css",
    "py" to "python",
    "pyi" to "python",
    "pyw" to "python",
    "pyx" to "python",
    "rake" to "ruby",
    "rar" to "zip",
    "rb" to "ruby",
    "rs" to "rust",
    "sass" to "sass",
    "scss" to "sass",
    "sh" to "bash",
    "sql" to "database",
    "sqlite" to "database",
    "sqlite3" to "database",
    "svelte" to "svelte",
    "svg" to "svg",
    "swift" to "swift",
    "tar" to "zip",
    "tf" to "terraform",
    "tfstate" to "terraform",
    "tfvars" to "terraform",
    "tgz" to "zip",
    "ts" to "typescript",
    "tsv" to "table",
    "tsx" to "react",
    "txt" to "text",
    "woff" to "font",
    "woff2" to "font",
    "vue" to "vue",
    "wasm" to "wasm",
    "webp" to "image",
    "yml" to "yml",
    "yaml" to "yml",
    "zig" to "zig",
    "zip" to "zip",
    "zsh" to "bash",
)

fun resolveSourceControlLinkIconByKind(kind: String): MarkdownSourceControlIcon? =
    SOURCE_CONTROL_ICONS_BY_KIND[kind]

/**
 * Resolves a public source-control hostname (subdomains included) to its bundled icon metadata,
 * mirroring RN `sourceControlClients.findByPublicDomain` plus Azure DevOps (`dev.azure.com`,
 * `*.dev.azure.com`, `*.visualstudio.com`).
 */
fun resolveSourceControlLinkIconForHost(host: String): MarkdownSourceControlIcon? {
    val normalized = host.trim().trimEnd('.').lowercase(Locale.ROOT)
    if (normalized.isEmpty()) return null
    for ((publicDomain, kind) in PUBLIC_DOMAIN_TO_KIND) {
        if (normalized == publicDomain || normalized.endsWith(".$publicDomain")) {
            return SOURCE_CONTROL_ICONS_BY_KIND[kind]
        }
    }
    if (normalized.endsWith(".visualstudio.com") && normalized.length > ".visualstudio.com".length) {
        return SOURCE_CONTROL_ICONS_BY_KIND["azure-devops"]
    }
    return null
}

/** Extracts the lowercase hostname from an `http://`, `https://`, or protocol-relative `//` URL. */
fun extractHttpUrlHost(href: String): String? {
    val trimmed = href.trim().let {
        if (it.startsWith('<') && it.endsWith('>') && it.length >= 2) it.substring(1, it.length - 1) else it
    }
    val afterScheme = when {
        trimmed.startsWith("https://", ignoreCase = true) -> trimmed.substring(8)
        trimmed.startsWith("http://", ignoreCase = true) -> trimmed.substring(7)
        trimmed.startsWith("//") -> trimmed.substring(2)
        else -> return null
    }
    var authorityEnd = afterScheme.length
    for (idx in afterScheme.indices) {
        when (afterScheme[idx]) {
            '/', '\\', '?', '#' -> {
                authorityEnd = idx
                break
            }
        }
    }
    val authority = afterScheme.substring(0, authorityEnd).substringAfterLast('@')
    if (authority.isEmpty()) return null
    val host = if (authority.startsWith('[')) {
        val close = authority.indexOf(']')
        if (close > 1) authority.substring(1, close) else return null
    } else {
        authority.substringBefore(':')
    }
    return host.trim().trimEnd('.').lowercase(Locale.ROOT).ifEmpty { null }
}

fun resolveSourceControlLinkIcon(href: String): MarkdownSourceControlIcon? {
    val host = extractHttpUrlHost(href) ?: return null
    return resolveSourceControlLinkIconForHost(host)
}

/**
 * Pure Kotlin RN 1:1 port of `resolveMarkdownFileIcon` (`apps/mobile/src/lib/markdownLinks.ts:239-253`).
 * Returns the Pierre icon key (e.g. `"typescript"`, `"agents"`, `"video"`, `"default"`).
 */
fun resolveMarkdownFileIcon(value: String): String {
    val basename = markdownFileBasename(value)
        .replace(FILE_POSITION_SUFFIX, "")
        .lowercase(Locale.ROOT)
    val lastDot = basename.lastIndexOf('.')
    if (lastDot >= 0 && basename.substring(lastDot + 1) in VIDEO_FILE_EXTENSIONS) {
        return "video"
    }
    FILE_ICON_BY_NAME[basename]?.let { return it }
    if (basename.startsWith("tsconfig.") && basename.endsWith(".json")) {
        return "typescript"
    }
    val segments = basename.split('.')
    for (index in 1 until segments.size) {
        val ext = segments.subList(index, segments.size).joinToString(".")
        FILE_ICON_BY_EXTENSION[ext]?.let { return it }
    }
    return "default"
}

fun markdownFileIconAssetPath(icon: String): String = "file-icons/pierre_$icon.png"

fun allMappedMarkdownFileIconNames(): Set<String> = buildSet {
    add("default")
    add("video")
    addAll(FILE_ICON_BY_NAME.values)
    addAll(FILE_ICON_BY_EXTENSION.values)
}

internal fun markdownFileBasename(path: String): String {
    var end = path.length
    while (end > 0 && (path[end - 1] == '/' || path[end - 1] == '\\')) end--
    if (end == 0) return path
    val trimmed = path.substring(0, end)
    val sep = maxOf(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'))
    return if (sep >= 0) trimmed.substring(sep + 1) else trimmed
}

/** Formats a parsed file link like RN `fileLinkLabel` (`packages/goat2-client/src/shared/fileLinks.ts:174-191`). */
internal fun formatFileLinkLabel(parsed: ParsedMarkdownFileLink): String {
    val base = markdownFileBasename(parsed.path)
    val pos = parsed.line?.let { line ->
        when {
            parsed.endLine != null -> "L$line\u2013${parsed.endLine}"
            parsed.column != null -> "L$line:C${parsed.column}"
            else -> "L$line"
        }
    }
    val raw = if (pos != null) "$base \u00B7 $pos" else base
    return Normalizer.normalize(raw, Normalizer.Form.NFC)
}

/**
 * Chooses the inline file chip's display label: short custom prose labels (`[app](...)`,
 * `[AGENTS.md](AGENTS.md)`) stay verbatim, while path-like labels (`apps/mobile/src/index.ts:10`,
 * `file:///repo/src/app.ts`) compact to RN's `basename · Lline` format so chips stay readable.
 */
internal fun formatFileLinkChipLabel(parsed: ParsedMarkdownFileLink, authoredLabel: String): String {
    val trimmed = authoredLabel.trim()
    if (trimmed.isEmpty()) return formatFileLinkLabel(parsed)
    val looksLikePathLabel = trimmed.contains('/') ||
        trimmed.contains('\\') ||
        trimmed.startsWith("file:", ignoreCase = true) ||
        FILE_POSITION_SUFFIX.containsMatchIn(trimmed)
    return if (looksLikePathLabel) formatFileLinkLabel(parsed) else trimmed
}

/**
 * Bounded in-memory LRU cache (64 entries — holds all 63 bundled link + file PNG icons with zero
 * eviction churn) so LazyColumn scrolling runs at 120Hz with zero per-frame disk I/O.
 */
internal object MarkdownLinkIconBitmapCache {
    private const val MAX_ENTRIES = 64
    private val bitmaps = LruCache<String, ImageBitmap>(MAX_ENTRIES)
    private val missingPaths: MutableSet<String> = Collections.synchronizedSet(HashSet())

    fun getCached(assetPath: String): ImageBitmap? = bitmaps.get(assetPath)

    fun getOrLoad(context: Context, assetPath: String): ImageBitmap? {
        bitmaps.get(assetPath)?.let { return it }
        if (assetPath in missingPaths) return null
        val appContext = context.applicationContext ?: context
        val decoded = runCatching {
            appContext.assets.open(assetPath).use { stream ->
                BitmapFactory.decodeStream(stream)?.asImageBitmap()
            }
        }.getOrNull()
        if (decoded != null) {
            bitmaps.put(assetPath, decoded)
            return decoded
        }
        synchronized(missingPaths) {
            if (missingPaths.size < MAX_ENTRIES) {
                missingPaths.add(assetPath)
            }
        }
        return null
    }

    internal fun clearForTests() {
        bitmaps.evictAll()
        missingPaths.clear()
    }
}
