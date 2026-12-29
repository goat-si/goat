package si.goat.mobile.features.threads.detail

import java.util.Locale
import si.goat.mobile.core.ffi.RustSkillContext
import si.goat.mobile.features.threads.ComposerSuggestion
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.agents.ComposerSkillZones
import si.goat.mobile.features.threads.agents.ComposerTriggerKind
import si.goat.mobile.features.threads.agents.ComposerTriggerMenuLogic
import si.goat.mobile.features.threads.agents.MentionKind
import si.goat.mobile.features.threads.agents.TriggerCandidate
import si.goat.mobile.features.threads.agents.TriggerMenuRow

/** The rows of the `@` menu, for a thread and for a new one (`mentionSections.ts`). */

private const val RECENT_ROWS = 5
private const val ROWS_PER_KIND = 3
private const val MERGED_ROWS = 8

/** A match on the start of a word, on initials or on Korean initials (`CLEAN_MATCH` of skill_ranking.rs). */
private const val CLEAN_MATCH = 0.69

private data class ComposerCapabilitySpec(
    val id: String,
    val title: String,
    val description: String,
    val insertText: String,
    val icon: ComposerPopoverIcon,
    val aliases: List<String>,
)

private val CAPABILITIES: List<ComposerCapabilitySpec> = listOf(
    ComposerCapabilitySpec(
        id = "capability:computer",
        title = "Computer",
        description = "See and operate apps on the connected computer for this turn",
        insertText = "[@Computer](capability:computer-use) ",
        icon = ComposerPopoverIcon.COMPUTER,
        aliases = listOf("computer", "computer-use", "desktop", "cua", "screen", "apps", "컴퓨터"),
    ),
    ComposerCapabilitySpec(
        id = "capability:browser",
        title = "Browser",
        description = "Use the built-in browser for this turn",
        insertText = "[@Browser](capability:browser) ",
        icon = ComposerPopoverIcon.BROWSER,
        aliases = listOf("browser", "web", "preview", "브라우저"),
    ),
    ComposerCapabilitySpec(
        id = "capability:phone",
        title = "Phone",
        description = "See and operate a connected device or simulator for this turn",
        insertText = "[@Phone](capability:phone) ",
        icon = ComposerPopoverIcon.PHONE,
        aliases = listOf("phone", "phone-use", "device", "ios", "android", "simulator", "emulator", "mobile", "폰", "휴대폰"),
    ),
)

/** What the `@` menu can offer now. */
internal data class ComposerMentionPool(
    val suggestions: List<ComposerSuggestion> = emptyList(),
    val skills: List<TriggerCandidate> = emptyList(),
    val bots: List<ComposerBotMention> = emptyList(),
    val records: Map<String, ComposerContextWireRecord> = emptyMap(),
    val computerUseUnavailableReason: String? = null,
    val isLoading: Boolean = false,
    val place: RustSkillContext = RustSkillContext(),
    /** The ids picked before, the most used lately first. */
    val recentIds: List<String> = emptyList(),
)

internal fun buildMentionPopoverState(trigger: ActiveTriggerQuery, pool: ComposerMentionPool): ComposerPopoverState {
    val parsed = ComposerTriggerMenuLogic.parseMentionQuery(trigger.query)
    val needle = parsed.text.trim().lowercase(Locale.ROOT)
    val kind = parsed.kind
    val mentions = pool.suggestions.filter { it.trigger == SuggestionTrigger.MENTION }
    val categories = categoryRows(includeTabs = mentions.any { mentionKindOf(it.id) == MentionKind.TAB })
    val bots = botMentionSection(parsed, pool.bots)
    if (kind == null && needle.isEmpty()) {
        val recent = recentRows(pool, bots, mentions)
        val recentIds = recent.mapTo(HashSet()) { it.id }
        // A bot already listed as recent is not listed twice.
        val otherBots = bots?.let { it.copy(rows = it.rows.filterNot { row -> row.id in recentIds }) }?.takeIf { it.rows.isNotEmpty() }
        return ComposerPopoverState(
            trigger = trigger,
            sections = listOfNotNull(
                ComposerPopoverSection("Recent", recent).takeIf { recent.isNotEmpty() },
                otherBots,
                ComposerPopoverSection(MentionKind.CAPABILITY.sectionLabel, capabilityRows("", pool)),
                ComposerPopoverSection("Categories", categories),
            ),
            emptyMessage = null,
        )
    }

    val sections = ArrayList<ComposerPopoverSection>()
    fun add(title: String, rows: List<ComposerPopoverRow>) {
        if (rows.isNotEmpty()) sections += ComposerPopoverSection(title, rows)
    }
    // A bot and a thread of the same name: the bot is the one to talk to, so it comes first.
    bots?.let(sections::add)
    if (kind == null || kind == MentionKind.CAPABILITY) add(MentionKind.CAPABILITY.sectionLabel, capabilityRows(needle, pool))
    var merged = 0
    if (kind == MentionKind.SKILL) {
        ComposerSkillZones.sections(parsed.text, pool.skills, pool.place).forEach { add(it.label, it.rows.map(TriggerMenuRow::toSkillRow)) }
    } else if (kind == null) {
        val rows = ComposerSkillZones.sections(parsed.text, pool.skills, pool.place).flatMap { it.rows }.take(ROWS_PER_KIND)
        add(MentionKind.SKILL.sectionLabel, rows.map(TriggerMenuRow::toSkillRow))
        merged += rows.size
    }

    val matches = mentions.mapNotNull { item ->
        val itemKind = mentionKindOf(item.id) ?: kind ?: MentionKind.FILE
        val isOffered = when (kind) {
            null -> itemKind != MentionKind.MODEL || needle.length >= 2
            // The windows of an app are found with it, as on the web.
            MentionKind.APP -> itemKind == MentionKind.APP || (itemKind == MentionKind.WINDOW && needle.isNotEmpty())
            else -> itemKind == kind
        }
        val quality = if (isOffered) matchQuality(needle, item) else null
        quality?.let { Triple(itemKind, 100 * it + itemKind.prior, mentionRow(item, itemKind, pool.records)) }
    }
    if (kind != null) {
        add(kind.sectionLabel, matches.sortedBy { if (it.first == kind) 0 else 1 }.map { it.third })
    } else {
        val buckets = LinkedHashMap<MentionKind, MutableList<ComposerPopoverRow>>()
        for ((itemKind, _, row) in matches.sortedByDescending { it.second }) {
            if (merged >= MERGED_ROWS) break
            val bucket = buckets.getOrPut(itemKind) { mutableListOf() }
            if (bucket.size >= ROWS_PER_KIND) continue
            bucket += row
            merged += 1
        }
        buckets.forEach { (itemKind, rows) -> add(itemKind.sectionLabel, rows) }
        add("Categories", categories.filter { row -> row.title.lowercase(Locale.ROOT).contains(needle) || row.description.lowercase(Locale.ROOT).contains(needle) })
    }

    val empty = if (sections.isNotEmpty()) {
        null
    } else if (pool.isLoading && kind != MentionKind.FILE) {
        "Loading…"
    } else {
        ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.PATH, trigger.query, loading = pool.isLoading)
    }
    return ComposerPopoverState(trigger = trigger, sections = sections, emptyMessage = empty)
}

/** Only what can be offered now is recent: a closed window or a skill that was turned off is not. */
private fun recentRows(pool: ComposerMentionPool, bots: ComposerPopoverSection?, mentions: List<ComposerSuggestion>): List<ComposerPopoverRow> {
    if (pool.recentIds.isEmpty()) return emptyList()
    val offered = HashMap<String, ComposerPopoverRow>()
    bots?.rows?.forEach { offered[it.id] = it }
    capabilityRows("", pool).filterNot { it.inactive }.forEach { offered[it.id] = it }
    ComposerSkillZones.sections("", pool.skills, pool.place).forEach { section -> section.rows.forEach { offered[it.id] = it.toSkillRow() } }
    mentions.forEach { item -> mentionKindOf(item.id)?.let { offered[item.id] = mentionRow(item, it, pool.records) } }
    return pool.recentIds.asSequence().mapNotNull(offered::get).take(RECENT_ROWS).toList()
}

private fun mentionKindOf(id: String): MentionKind? = when (id.substringBefore(':')) {
    "file" -> MentionKind.FILE
    "app" -> MentionKind.APP
    "window" -> MentionKind.WINDOW
    "tab" -> MentionKind.TAB
    "thread" -> MentionKind.THREAD
    "model" -> MentionKind.MODEL
    else -> null
}

/** How well [item] fits, or null when it does not. A name counts more than what stands beside it. */
private fun matchQuality(needle: String, item: ComposerSuggestion): Double? {
    if (needle.isEmpty()) return 0.5
    val name = ComposerTriggerMenuLogic.scoreText(needle, item.title, item.aliases)
    if (name != null && name >= CLEAN_MATCH) return name
    val holds = (item.aliases + item.title).any { it.lowercase(Locale.ROOT).contains(needle) }
    return if (holds) name ?: 0.5 else 0.3.takeIf { item.subtitle.lowercase(Locale.ROOT).contains(needle) }
}

private fun mentionRow(item: ComposerSuggestion, kind: MentionKind, records: Map<String, ComposerContextWireRecord>) = ComposerPopoverRow(
    id = item.id,
    title = item.title,
    description = item.subtitle,
    insertText = item.insertText,
    icon = when (kind) {
        MentionKind.FILE -> ComposerPopoverIcon.FOLDER
        MentionKind.APP, MentionKind.WINDOW -> ComposerPopoverIcon.COMPUTER
        MentionKind.TAB -> ComposerPopoverIcon.BROWSER
        MentionKind.THREAD -> ComposerPopoverIcon.THREAD
        else -> ComposerPopoverIcon.MENTION
    },
    contextRecord = records[item.id],
)

internal fun TriggerMenuRow.toSkillRow() = ComposerPopoverRow(
    id = id,
    title = title,
    description = description.orEmpty(),
    insertText = insertText,
    icon = ComposerPopoverIcon.SKILL,
    badge = badge,
)

private fun capabilityRows(needle: String, pool: ComposerMentionPool): List<ComposerPopoverRow> = CAPABILITIES.mapNotNull { spec ->
    val reason = pool.computerUseUnavailableReason?.takeIf { spec.id == "capability:computer" && it.isNotBlank() }
    val row = ComposerPopoverRow(spec.id, spec.title, reason ?: spec.description, spec.insertText, spec.icon, inactive = reason != null)
    row.takeIf {
        needle.isEmpty() || spec.aliases.any { it.contains(needle) } ||
            listOf(row.title, row.description).any { it.lowercase(Locale.ROOT).contains(needle) }
    }
}

private fun categoryRows(includeTabs: Boolean): List<ComposerPopoverRow> = ComposerTriggerMenuLogic.bareAtCategories(includeTabs).rows.map { row ->
    ComposerPopoverRow(
        id = row.id,
        title = row.title,
        description = row.description.orEmpty(),
        insertText = row.insertText,
        icon = when (row.insertText) {
            "@skill:" -> ComposerPopoverIcon.SKILL
            "@app:" -> ComposerPopoverIcon.COMPUTER
            "@file:" -> ComposerPopoverIcon.FOLDER
            "@thread:" -> ComposerPopoverIcon.THREAD
            "@tab:" -> ComposerPopoverIcon.BROWSER
            else -> ComposerPopoverIcon.MENTION
        },
        trailingHint = row.insertText,
        keepsMenuOpen = true,
    )
}
