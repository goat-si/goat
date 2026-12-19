package si.goat.mobile.features.agentawareness

import java.text.Normalizer
import java.util.Locale
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow

/**
 * Mention ranking and slash menu.
 * composerTriggerParity.ts:450-760 and use-composer-command-menu.ts:136-309.
 */
object ComposerTriggerMenuLogic {
    private val prefixMap = mapOf(
        "capability" to MentionKind.CAPABILITY,
        "capabilities" to MentionKind.CAPABILITY,
        "skill" to MentionKind.SKILL,
        "skills" to MentionKind.SKILL,
        "app" to MentionKind.APP,
        "apps" to MentionKind.APP,
        "file" to MentionKind.FILE,
        "files" to MentionKind.FILE,
        "thread" to MentionKind.THREAD,
        "threads" to MentionKind.THREAD,
    )
    private val leadingWhitespace = Regex("^\\s+")
    private val leadingSlashes = Regex("^/+")
    private val combiningMarks = Regex("[\\u0300-\\u036f]")
    private val mentionPrefix = Regex("^([a-z]+):(.*)$", RegexOption.IGNORE_CASE)

    fun parseMentionQuery(query: String): MentionQuery {
        val trimmedStart = query.replace(leadingWhitespace, "")
        val match = mentionPrefix.find(trimmedStart)
        if (match != null) {
            val mapped = prefixMap[match.groupValues[1].lowercase(Locale.ROOT)]
            if (mapped != null) return MentionQuery(mapped, match.groupValues[2].trimStart())
        }
        return MentionQuery(null, trimmedStart)
    }

    /** composerTriggerParity.ts:103-134. */
    fun bareAtCategories(): TriggerMenuSection = TriggerMenuSection(
        label = "Categories",
        rows = listOf(
            category("category:skill", "Skills", "Browse available skills", "@skill:"),
            category("category:app", "Apps", "Mention a running application", "@app:"),
            category("category:file", "Files", "Search files and folders in this workspace", "@file:"),
            category("category:thread", "Threads", "Reference another conversation thread", "@thread:"),
        ),
    )

    /** composerTriggerParity.ts:482-485. */
    fun foldSearchText(value: String): String {
        if (value.isEmpty()) return ""
        val stripped = Normalizer.normalize(value, Normalizer.Form.NFD).replace(combiningMarks, "")
        return Normalizer.normalize(stripped, Normalizer.Form.NFC).lowercase(Locale.ROOT)
    }

    /** composerTriggerParity.ts:597-654. */
    fun scoreText(query: String, text: String, aliases: List<String> = emptyList()): Double? =
        ComposerTriggerScoring.scoreFields(query, text, aliases, emptyList(), null)

    /**
     * composerTriggerParity.ts:656-736.
     * Latch is 0. Model rows need an unprefixed query of at least two characters.
     */
    fun rankMentions(
        query: MentionQuery,
        candidates: List<TriggerCandidate>,
        nowMs: Long,
    ): List<TriggerMenuSection> {
        val trimmed = query.text.trim()
        val pool = if (query.kind == null && trimmed.length < 2) {
            candidates.filter { it.kind != MentionKind.MODEL }
        } else {
            candidates
        }
        fun scoreEntry(candidate: TriggerCandidate): Pair<TriggerCandidate, Double>? {
            val textMatch = if (trimmed.isEmpty()) {
                0.5
            } else {
                scoreText(trimmed, candidate.title, candidate.aliases) ?: return null
            }
            val recencyBonus = candidate.recencyMs?.let { recency ->
                val ageDays = max(0.0, (nowMs - recency) / 86_400_000.0)
                5.0 * 0.5.pow(ageDays / 3.0)
            } ?: 0.0
            val priorBlock = min(
                30.0,
                candidate.kind.prior.toDouble() + recencyBonus + 20.0 * candidate.frecency,
            )
            return candidate to (100.0 * textMatch + priorBlock)
        }
        if (query.kind != null) {
            val kind = query.kind
            val scored = pool.filter { it.kind == kind }
                .mapNotNull { scoreEntry(it) }
                .sortedWith(compareByDescending<Pair<TriggerCandidate, Double>> { it.second }.thenBy { it.first.sortKey })
                .take(20)
            if (scored.isEmpty()) return emptyList()
            return listOf(TriggerMenuSection(kind.sectionLabel, scored.map { rowFor(it.first) }))
        }
        val scored = pool.mapNotNull { scoreEntry(it) }
            .sortedWith(compareByDescending<Pair<TriggerCandidate, Double>> { it.second }.thenBy { it.first.sortKey })
        val kindCounts = HashMap<MentionKind, Int>()
        val kept = ArrayList<TriggerCandidate>()
        for ((candidate, _) in scored) {
            if (kept.size >= 8) break
            val count = kindCounts[candidate.kind] ?: 0
            if (count >= 3) continue
            kindCounts[candidate.kind] = count + 1
            kept += candidate
        }
        val buckets = LinkedHashMap<MentionKind, MutableList<TriggerCandidate>>()
        for (candidate in kept) buckets.getOrPut(candidate.kind) { mutableListOf() }.add(candidate)
        return buckets.map { (kind, rows) -> TriggerMenuSection(kind.sectionLabel, rows.map(::rowFor)) }
    }

    /**
     * Builds the `/` command menu: built-in + provider commands in `"Commands"`, and slash skills
     * in a separate `"Skills"` section labelled `"/skill:<name>"` with `skill:` prefix stripping
     * and `"skill".startsWith(q)` expansion.
     * RN truth: apps/mobile/src/features/threads/use-composer-command-menu.ts:136-314,693-741.
     */
    fun slashCommands(
        query: String,
        context: SlashCommandContext,
        skills: List<TriggerCandidate> = emptyList(),
    ): List<TriggerMenuSection> {
        val commandSeeds = buildSlashSeeds(context)
        val q = ComposerTriggerScoring.normalizeQuery(query, leadingSlashes)
        val shownCommands = if (q.isEmpty()) {
            commandSeeds
        } else {
            commandSeeds.mapIndexedNotNull { index, seed ->
                val score = scoreSlashName(seed.name, seed.description, q) ?: return@mapIndexedNotNull null
                IndexedSeed(seed, score, index)
            }.sortedWith(compareByDescending<IndexedSeed> { it.score }.thenBy { it.index })
                .map { it.seed }
        }

        val skillQuery = when {
            q == "skill" -> ""
            q.startsWith("skill:") -> q.removePrefix("skill:")
            else -> q
        }
        val matchedSkills = if (skillQuery.isEmpty()) {
            skills.map(::slashSkillRow)
        } else {
            skills.mapNotNull { skill ->
                val textMatch = scoreText(skillQuery, skill.title, skill.aliases) ?: return@mapNotNull null
                val score = 100.0 * textMatch + min(30.0, 6.0 + 20.0 * skill.frecency)
                skill to score
            }.sortedWith(
                compareByDescending<Pair<TriggerCandidate, Double>> { it.second }.thenBy { it.first.sortKey },
            ).map { slashSkillRow(it.first) }
        }
        // Typing a prefix of "skill" (e.g. `/sk`) also surfaces all visible skills (use-composer-command-menu.ts:727-739).
        val shownSkills = if (
            q.isNotEmpty() &&
            q != "skill" &&
            !q.startsWith("skill:") &&
            "skill".startsWith(q)
        ) {
            val matchedIds = matchedSkills.mapTo(HashSet()) { it.id }
            matchedSkills + skills.map(::slashSkillRow).filter { it.id !in matchedIds }
        } else {
            matchedSkills
        }

        return buildList {
            if (shownCommands.isNotEmpty()) {
                // ComposerCommandPopover.tsx:195
                add(TriggerMenuSection("Commands", shownCommands.map { it.toRow() }))
            }
            if (shownSkills.isNotEmpty()) {
                // use-composer-command-menu.ts:699
                add(TriggerMenuSection("Skills", shownSkills))
            }
        }
    }

    private fun slashSkillRow(skill: TriggerCandidate): TriggerMenuRow = TriggerMenuRow(
        id = skill.id,
        title = "/skill:${skill.title}",
        description = skill.description?.takeIf { it.isNotBlank() },
        insertText = skill.insertText,
    )

    /** composerTriggerParity.ts:764-783. */
    fun emptyMessage(kind: ComposerTriggerKind, query: String, loading: Boolean): String {
        if (loading) return if (kind == ComposerTriggerKind.PATH) "Searching files…" else "Loading…"
        val trimmed = query.trim()
        return when (kind) {
            ComposerTriggerKind.PULL_REQUEST ->
                if (trimmed.isEmpty()) "No matching pull requests." else "No pull requests matching \"#" + trimmed + "\"."
            ComposerTriggerKind.PATH ->
                if (trimmed.isEmpty()) "No matching mentions." else "No matching mentions for \"@" + trimmed + "\"."
            ComposerTriggerKind.SKILL ->
                if (trimmed.isEmpty()) "No skills found." else "No skills matching \"" + "$" + trimmed + "\"."
            ComposerTriggerKind.SLASH_COMMAND ->
                if (trimmed.isEmpty()) "No matching commands." else "No command or skill matching \"/" + trimmed + "\"."
        }
    }

    /** composerTrigger.ts:16-52, simplified to the basename link the mobile menu inserts. */
    fun serializeFileLink(path: String): String {
        val cut = max(path.lastIndexOf('/'), path.lastIndexOf('\\'))
        val base = if (cut >= 0) path.substring(cut + 1) else path
        return "[" + escapeMarkdownLabel(base) + "](" + encodeDestination(path) + ")"
    }

    /** composerTriggerParity.ts:426-441. Swallows one existing space when [trailingSpace] is set. */
    fun replaceTrigger(
        text: String,
        trigger: ComposerTrigger,
        insert: String,
        trailingSpace: Boolean = true,
    ): Pair<String, Int> {
        val safeStart = trigger.rangeStart.coerceIn(0, text.length)
        val safeEnd = trigger.rangeEnd.coerceIn(safeStart, text.length)
        val end = if (trailingSpace && safeEnd < text.length && text[safeEnd] == ' ') safeEnd + 1 else safeEnd
        val replacement = if (trailingSpace) insert + " " else insert
        val next = text.substring(0, safeStart) + replacement + text.substring(end)
        return next to (safeStart + replacement.length)
    }

    private fun category(id: String, title: String, description: String, insertText: String) = TriggerMenuRow(
        id = id,
        title = title,
        description = description,
        insertText = insertText,
        keepsMenuOpen = true,
    )

    private fun rowFor(candidate: TriggerCandidate) = TriggerMenuRow(
        id = candidate.id,
        title = candidate.title,
        description = candidate.description,
        insertText = candidate.insertText,
    )

    private data class SlashSeed(
        val name: String,
        val title: String,
        val description: String,
        val insertText: String,
        val action: ComposerTriggerAction?,
        val id: String,
    ) {
        fun toRow() = TriggerMenuRow(id, title, description.ifEmpty { null }, insertText, action)
    }

    private data class IndexedSeed(val seed: SlashSeed, val score: Double, val index: Int)

    private fun buildSlashSeeds(context: SlashCommandContext): List<SlashSeed> {
        val seeds = ArrayList<SlashSeed>()
        fun add(
            name: String,
            description: String,
            action: ComposerTriggerAction?,
            insertText: String = "",
            id: String = "cmd:$name",
        ) {
            seeds += SlashSeed(name, "/$name", description, insertText, action, id)
        }
        add("model", "Switch model", ComposerTriggerAction.OPEN_MODEL_PICKER)
        add("status", "Show session status", ComposerTriggerAction.OPEN_STATUS)
        if (context.offersBoard) add("board", "Open the board", ComposerTriggerAction.OPEN_BOARD)
        if (context.offersPlanMode) {
            add("plan", "Switch to plan mode", ComposerTriggerAction.SET_PLAN_MODE)
            add("default", "Switch to default mode", ComposerTriggerAction.SET_DEFAULT_MODE)
        }
        if (context.atMessageStart) {
            if (context.offersSideChat) {
                add("side", "Ask a side question", null, "/side ")
                add("btw", "Same as /side", null, "/btw ")
            }
            if (context.offersFork) add("fork", "Fork this thread", ComposerTriggerAction.FORK)
            if (context.offersClear) {
                add("clear", "Clear context and start a fresh session", ComposerTriggerAction.CLEAR)
            }
            // use-composer-command-menu.ts:273-300
            for (command in context.providerCommands) {
                if (command.name == "compact" && !context.hasCompactableConversation) continue
                if (command.name == "fork" && context.reservesFork) continue
                if (command.name == "clear" && context.offersClear) continue
                if (command.name == "board" && context.offersBoard) continue
                if (command.name == "usage-limits" && context.offersUsageLimits && !context.hasThread) continue
                if (!context.hasThread && context.providerDriver == "codex" && command.name == "feedback") continue
                add(
                    name = command.name,
                    description = command.description,
                    action = null,
                    insertText = "/" + command.name + " ",
                    id = "pcmd:" + command.name,
                )
            }
        }
        return seeds
    }

    private fun scoreSlashName(name: String, description: String, normalized: String): Double? {
        if (normalized.isEmpty()) return 1.0
        val secondary = if (normalized.length >= 2 && description.isNotEmpty()) {
            listOf(description to 0.45)
        } else {
            emptyList()
        }
        return ComposerTriggerScoring.scoreFields(normalized, name, emptyList(), secondary, null)
    }

    private fun escapeMarkdownLabel(label: String): String {
        val out = StringBuilder()
        for (ch in label) {
            when (ch) {
                '[' -> out.append("&#91;")
                ']' -> out.append("&#93;")
                '\\', '*', '_', '~', '&' -> {
                    out.append('\\')
                    out.append(ch)
                }
                else -> out.append(ch)
            }
        }
        return out.toString()
    }

    private fun encodeDestination(path: String): String {
        val out = StringBuilder()
        for (ch in path) {
            if (isUriSafe(ch)) out.append(ch) else {
                for (byte in ch.toString().toByteArray(Charsets.UTF_8)) {
                    out.append('%')
                    out.append(String.format(Locale.US, "%02X", byte.toInt() and 0xFF))
                }
            }
        }
        return out.toString()
            .replace("(", "%28")
            .replace(")", "%29")
            .replace("&", "%26")
            .replace("#", "%23")
            .replace("?", "%3F")
            .replace("\\", "%5C")
    }

    private fun isUriSafe(ch: Char): Boolean {
        if (ch.isLetterOrDigit()) return true
        return when (ch) {
            ';', ',', '/', '?', ':', '@', '&', '=', '+', '$', '-', '_', '.', '!', '~', '*', '\'', '(', ')', '#' -> true
            else -> false
        }
    }
}
