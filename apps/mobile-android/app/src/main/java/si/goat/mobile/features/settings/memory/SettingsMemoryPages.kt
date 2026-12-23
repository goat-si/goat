package si.goat.mobile.features.settings.memory

import androidx.annotation.StringRes
import java.text.Normalizer
import java.time.Instant
import java.time.temporal.ChronoUnit
import java.util.Locale
import si.goat.mobile.R
import si.goat.mobile.features.settings.SettingsMemoryItem

/** A memory page that does not exist yet, with its first text. */
data class NewMemoryPage(val path: String, val content: String)

/** Where a new page can go (web memoryViewModel.ts NEW_PAGE_FOLDER_OPTIONS). */
internal enum class MemoryPageFolder(val prefix: String, val kind: String, @StringRes val label: Int) {
    PROJECTS("projects/", "project", R.string.b25_mem_folder_projects),
    MACHINES("machines/", "machine", R.string.b25_mem_folder_machines),
    COMPANIES("companies/", "company", R.string.b25_mem_folder_companies),
    PEOPLE("people/", "people", R.string.b25_mem_folder_people),
    CONCEPTS("concepts/", "concept", R.string.b25_mem_folder_concepts),
    SITES("sites/", "site", R.string.b25_mem_folder_sites),
    AGENT("agent/", "agent", R.string.b25_mem_folder_agent),
    BOTS("bots/", "bot", R.string.b25_mem_folder_bots),
    ENTITIES("entities/", "concept", R.string.b25_mem_folder_entities),
    WORK("work/", "concept", R.string.b25_mem_folder_work),
    PLAYBOOKS("playbooks/", "concept", R.string.b25_mem_folder_playbooks),
    TASKS("tasks/", "concept", R.string.b25_mem_folder_tasks),
}

/** Names and first text of new pages, as Web writes them (memoryPageSlug.ts, MemoryFileTree.tsx, memoryViewModel.ts). */
internal object MemoryNewPages {
    const val USER_MD = "USER.md"
    private const val SLUG_MAX_BYTES = 120
    private val RESERVED = setOf("CON", "PRN", "AUX", "NUL") + (1..9).flatMap { listOf("COM$it", "LPT$it") }

    fun userMd(title: String, now: Instant = Instant.now()) = NewMemoryPage(USER_MD, template("concept", title, now))

    /** Null while [rawName] holds nothing a file name can be made of. */
    fun page(folder: MemoryPageFolder, rawName: String, now: Instant = Instant.now()): NewMemoryPage? {
        val name = rawName.trim().trimStart('/')
        val bare = name.withoutExtension()
        val title = bare.replace('-', ' ').replace('_', ' ').replace('/', ' ').split(' ').filter { it.isNotBlank() }.joinToString(" ")
        val path = if (folder == MemoryPageFolder.BOTS) {
            val parts = bare.split('/').filter { it.isNotBlank() }
            val slugs = parts.map { slug(it) ?: return null }.ifEmpty { return null }
            val nested = name != bare || slugs.size > 1
            slugs.joinToString("/") + if (nested) ".md" else "/MEMORY.md"
        } else {
            (slug(name) ?: return null) + ".md"
        }
        val kind = if (folder == MemoryPageFolder.BOTS && "/routines/" in path) "routine" else folder.kind
        return NewMemoryPage(folder.prefix + path, template(kind, title.ifEmpty { name }, now))
    }

    /** The host's rule for a file name (goat2_memory::paths::validate_slug): letters, digits, "-", "_" and "." only. */
    fun slug(rawName: String): String? {
        val source = Normalizer.normalize(rawName.trim().withoutExtension(), Normalizer.Form.NFC)
        val out = StringBuilder()
        var bytes = 0
        var gap = false
        var index = 0
        while (index < source.length) {
            val point = source.codePointAt(index)
            index += Character.charCount(point)
            if (!isNamePoint(point)) {
                gap = true
                continue
            }
            val piece = (if (gap && out.isNotEmpty()) "-" else "") + String(Character.toChars(point))
            val size = piece.toByteArray(Charsets.UTF_8).size
            if (bytes + size > SLUG_MAX_BYTES) break
            out.append(piece)
            bytes += size
            gap = false
        }
        val slug = out.split('-').filter { it.isNotEmpty() }.joinToString("-").trim('-', '.')
        if (slug.isEmpty()) return null
        return if (slug.substringBefore('.').uppercase(Locale.ROOT) in RESERVED) "page-$slug" else slug
    }

    private fun isNamePoint(point: Int): Boolean = when (Character.getType(point).toByte()) {
        Character.DECIMAL_DIGIT_NUMBER, Character.LETTER_NUMBER, Character.OTHER_NUMBER -> true
        else -> Character.isAlphabetic(point) || point == '_'.code || point == '.'.code || point == '-'.code
    }

    private fun String.withoutExtension(): String = if (endsWith(".md", ignoreCase = true)) dropLast(3) else this

    private fun template(kind: String, title: String, now: Instant): String {
        val at = now.truncatedTo(ChronoUnit.SECONDS).toString()
        // One line only: a line break would end the title and start a field of its own.
        val line = title.replace('\n', ' ').replace('\r', ' ').trim()
        return listOf(
            "---", "kind: $kind", "title: $line", "updated: $at", "provenance: user", "---", "",
            "# $line", "", "## Current", "", "## History", "- [${at.take(10)}] Page created.", "",
        ).joinToString("\n")
    }
}

/** Whose memory the overview lists (RN MemoryV2Screen.tsx:1003-1008): every file, the shared ones, or one bot's own. */
internal object MemoryScopes {
    const val ALL = "all"
    const val SHARED = "shared"
    private const val BOT = "bot:"
    private const val BOT_FOLDER = "bots/"

    fun ofBot(botId: String): String = BOT + botId

    /** The bots that keep files of their own on this computer. */
    fun botsIn(files: List<SettingsMemoryItem>): List<String> =
        files.mapNotNull { file ->
            file.normalPath.takeIf { it.startsWith(BOT_FOLDER) }?.removePrefix(BOT_FOLDER)?.substringBefore('/', "")?.ifEmpty { null }
        }.distinct().sorted()

    fun filter(files: List<SettingsMemoryItem>, scope: String): List<SettingsMemoryItem> = when {
        scope == SHARED -> files.filterNot { it.normalPath.startsWith(BOT_FOLDER) }
        scope.startsWith(BOT) -> files.filter { it.normalPath.startsWith(BOT_FOLDER + scope.removePrefix(BOT) + "/") }
        else -> files
    }

    private val SettingsMemoryItem.normalPath: String get() = path.ifBlank { id }.trim().trimStart('/')
}
