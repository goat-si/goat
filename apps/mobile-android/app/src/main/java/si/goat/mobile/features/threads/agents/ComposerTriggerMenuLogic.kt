package si.goat.mobile.features.threads.agents

import java.text.Normalizer
import java.util.Locale
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import si.goat.mobile.core.ffi.DirectSharedRuleUniFfi
import si.goat.mobile.features.secrets.SecretVaultStrings

/**
 * Mention ranking and slash menu.
 * composerTriggerParity.ts:450-760 and use-composer-command-menu.ts:136-309.
 */
object ComposerTriggerMenuLogic {
    /** The row that opens the secret sheet. The composer handles it by id and removes the typed command. */
    const val SECRET_COMMAND_ID = "cmd:secret"

    private val prefixMap = mapOf(
        "bot" to MentionKind.BOT,
        "bots" to MentionKind.BOT,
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
    private val whitespaceRun = Regex("\\s+")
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
        scoreFields(query, text, aliases)

    /** The rule is composer_scoring.rs. */
    private fun scoreFields(
        query: String,
        text: String,
        aliases: List<String> = emptyList(),
        secondary: List<Pair<String, Double>> = emptyList(),
    ): Double? = DirectSharedRuleUniFfi.composerScore(query, text, aliases, secondary)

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

    /** use-composer-command-menu.ts:136-309 & 685-745. */
    fun slashCommands(
        query: String,
        context: SlashCommandContext,
        skills: List<TriggerCandidate> = emptyList(),
        providerOffersPlan: Boolean = context.offersPlanMode,
        reservesFork: Boolean = context.offersFork,
        hasCompactableConversation: Boolean = true,
        offersUsageLimits: Boolean = false,
        hasThread: Boolean = true,
        providerDriver: String? = null,
        offersSecret: Boolean = false,
    ): List<TriggerMenuSection> {
        val commandSeeds = buildSlashSeeds(
            context = context,
            providerOffersPlan = providerOffersPlan,
            reservesFork = reservesFork,
            hasCompactableConversation = hasCompactableConversation,
            offersUsageLimits = offersUsageLimits,
            hasThread = hasThread,
            providerDriver = providerDriver,
            offersSecret = offersSecret,
        )
        val normalized = foldSearchText(query.trim().replace(leadingSlashes, "")).replace(whitespaceRun, " ").trim()
        val shownCommands = if (normalized.isEmpty()) {
            commandSeeds
        } else {
            commandSeeds.mapIndexedNotNull { index, seed ->
                val score = scoreSlashName(seed.name, seed.description, normalized) ?: return@mapIndexedNotNull null
                IndexedSeed(seed, score, index)
            }.sortedWith(compareByDescending<IndexedSeed> { it.score }.thenBy { it.index })
                .map { it.seed }
        }
        val skillRows = rankSlashSkills(normalized, skills)
        val combined = shownCommands.map { it.toRow() } + skillRows
        if (combined.isEmpty()) return emptyList()
        // ComposerCommandPopover.tsx:195 + use-composer-command-menu.ts:749
        return listOf(TriggerMenuSection("Commands", combined))
    }

    /** Ranks `$` skills trigger candidates (composerTriggerParity.ts:656-736). */
    fun rankSkills(
        query: String,
        skills: List<TriggerCandidate>,
        nowMs: Long = 0L,
    ): List<TriggerMenuSection> {
        val trimmed = query.trim()
        val scored = skills.mapNotNull { candidate ->
            val textMatch = if (trimmed.isEmpty()) {
                0.5
            } else {
                val secondary = candidate.description?.takeIf { it.isNotBlank() }?.let { listOf(it to 0.45) }.orEmpty()
                scoreFields(trimmed, candidate.title, candidate.aliases, secondary)
                    ?: return@mapNotNull null
            }
            val recencyBonus = candidate.recencyMs?.let { recency ->
                val ageDays = max(0.0, (nowMs - recency) / 86_400_000.0)
                5.0 * 0.5.pow(ageDays / 3.0)
            } ?: 0.0
            val priorBlock = min(30.0, MentionKind.SKILL.prior.toDouble() + recencyBonus + 20.0 * candidate.frecency)
            candidate to (100.0 * textMatch + priorBlock)
        }.sortedWith(compareByDescending<Pair<TriggerCandidate, Double>> { it.second }.thenBy { it.first.sortKey })
            .take(30)
        if (scored.isEmpty()) return emptyList()
        return listOf(TriggerMenuSection("Skills", scored.map { rowFor(it.first) }))
    }

    private fun rankSlashSkills(normalizedQuery: String, skills: List<TriggerCandidate>): List<TriggerMenuRow> {
        if (skills.isEmpty()) return emptyList()
        val skillQuery = when {
            normalizedQuery == "skill" -> ""
            normalizedQuery.startsWith("skill:") -> normalizedQuery.removePrefix("skill:")
            else -> normalizedQuery
        }
        fun toSlashSkillRow(skill: TriggerCandidate): TriggerMenuRow {
            val cleanName = skill.title.removePrefix("/skill:").removePrefix("$").trim()
            val insert = skill.insertText.ifBlank { "$$cleanName " }
            return TriggerMenuRow(
                id = skill.id,
                title = "/skill:$cleanName",
                description = skill.description,
                insertText = if (insert.endsWith(" ")) insert else "$insert ",
                action = null,
            )
        }
        val matched = if (skillQuery.isEmpty()) {
            skills.map(::toSlashSkillRow)
        } else {
            skills.mapNotNull { skill ->
                val secondary = skill.description?.takeIf { it.isNotBlank() }?.let { listOf(it to 0.45) }.orEmpty()
                val score = scoreFields(skillQuery, skill.title, skill.aliases, secondary)
                    ?: return@mapNotNull null
                skill to score
            }.sortedWith(compareByDescending<Pair<TriggerCandidate, Double>> { it.second }.thenBy { it.first.sortKey })
                .map { toSlashSkillRow(it.first) }
        }
        if (
            normalizedQuery.isNotEmpty() &&
            normalizedQuery != "skill" &&
            !normalizedQuery.startsWith("skill:") &&
            "skill".startsWith(normalizedQuery)
        ) {
            val seenIds = matched.mapTo(HashSet()) { it.id }
            val extra = skills.map(::toSlashSkillRow).filter { it.id !in seenIds }
            return matched + extra
        }
        return matched
    }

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

    private fun buildSlashSeeds(
        context: SlashCommandContext,
        providerOffersPlan: Boolean,
        reservesFork: Boolean,
        hasCompactableConversation: Boolean,
        offersUsageLimits: Boolean,
        hasThread: Boolean,
        providerDriver: String?,
        offersSecret: Boolean,
    ): List<SlashSeed> {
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
        if (offersSecret) add("secret", SecretVaultStrings.of().slashDescription, null, id = SECRET_COMMAND_ID)
        if (context.offersPlanMode && providerOffersPlan) {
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
            val reserved = buildSet {
                if (context.offersFork || reservesFork) add("fork")
                if (context.offersClear) add("clear")
                if (context.offersBoard) add("board")
                if (offersSecret) add("secret")
                add("model")
                add("status")
                if (context.offersSideChat) { add("side"); add("btw") }
                if (context.offersPlanMode && providerOffersPlan) { add("plan"); add("default") }
            }
            for (command in context.providerCommands) {
                val lower = command.name.trim().lowercase(Locale.ROOT)
                if (lower.isEmpty() || lower in reserved) continue
                if (lower == "compact" && !hasCompactableConversation) continue
                if (lower == "usage-limits" && offersUsageLimits && !hasThread) continue
                if (!hasThread && providerDriver.equals("codex", ignoreCase = true) && lower == "feedback") continue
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
        return scoreFields(normalized, name, emptyList(), secondary)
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
