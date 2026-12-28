package si.goat.mobile.core.ffi

import java.util.Locale
import kotlin.math.ln
import kotlin.math.pow
import si.goat.mobile.features.threads.agents.ComposerTriggerMenuLogic

/** Stands in for skill_ranking.rs and mention_usage.rs on a JVM without the Rust library. An app never contains it. SkillRankingVectorTest replays the vectors of the Rust tests. */
internal object DirectSkillRankingUniFfi : SkillRankingFfi {
    private const val DESCRIPTION_WEIGHT = 0.45
    private const val CLEAN_MATCH = 0.69
    private const val MAX_ZONE_ROWS = 50
    private const val DAY_MS = 86_400_000.0
    private const val MAX_AGE_MS = 180L * 86_400_000L
    private val whitespace = Regex("\\s+")
    private val harnessLabels = mapOf(
        "antigravity" to "Antigravity", "claude" to "Claude", "codex" to "Codex", "cursor" to "Cursor", "grok" to "Grok",
        "opencode" to "OpenCode", "pi" to "Pi", "muse" to "Muse Code",
    )

    private data class Origin(val kind: RustSkillSourceKind, val harness: String?)

    private class Entry(val index: Int, val skill: RustSkillInput, val name: String, var origin: Origin, val places: LinkedHashSet<String>) {
        val label: String = skill.displayName?.trim().orEmpty().ifEmpty { name }
        val isShown: Boolean = skill.enabled != false && skill.userInvocable != false
        val id: String get() = "skill:" + place(origin).replace("%", "%25").replace("/", "%2F") + "/" + name.lowercase(Locale.ROOT)
        val file: String = skill.path.trim().replace('\\', '/').lowercase(Locale.ROOT).removeSuffix("/skill.md").trimEnd('/')
        val tier: Int get() = when (origin.kind) {
            RustSkillSourceKind.HARNESS -> 1
            RustSkillSourceKind.BUILT_IN -> 2
            else -> 0
        }
        fun isHere(active: String?) = origin.kind != RustSkillSourceKind.HARNESS || origin.harness == active
    }

    private class Row(val entry: Entry, val score: Double, val byName: Boolean)

    private fun harnessOf(raw: String?): String? = when (val id = raw?.trim()?.lowercase(Locale.ROOT).orEmpty()) {
        "" -> null
        "claudeagent", "claude-code", "claude_code" -> "claude"
        "gemini" -> "antigravity"
        else -> id.takeIf { it.codePointCount(0, it.length) <= 64 }
    }

    private fun originOf(raw: String?): Origin? = when (val word = raw?.trim()?.lowercase(Locale.ROOT)) {
        "workspace", "repo", "repository", "project", "local" -> Origin(RustSkillSourceKind.WORKSPACE, null)
        "goat" -> Origin(RustSkillSourceKind.GOAT, null)
        "builtin", "built_in", "built-in" -> Origin(RustSkillSourceKind.BUILT_IN, null)
        "agents" -> Origin(RustSkillSourceKind.AGENTS, null)
        "antigravity", "codex", "claude" -> Origin(RustSkillSourceKind.HARNESS, word)
        else -> null
    }

    private fun place(origin: Origin): String = when (origin.kind) {
        RustSkillSourceKind.WORKSPACE -> "@workspace"
        RustSkillSourceKind.GOAT -> "@goat"
        RustSkillSourceKind.BUILT_IN -> "@builtin"
        else -> origin.harness ?: "@agents"
    }

    private fun read(index: Int, skill: RustSkillInput, active: String?): Entry? {
        val name = skill.name.trim().ifEmpty { return null }
        val said = originOf(skill.source) ?: originOf(skill.scope)
        var origin = said ?: Origin(RustSkillSourceKind.AGENTS, null)
        if (skill.providerDriver != null && name.lowercase(Locale.ROOT).startsWith("goat:") && origin.kind != RustSkillSourceKind.GOAT) return null
        if (origin.kind == RustSkillSourceKind.AGENTS || origin.kind == RustSkillSourceKind.HARNESS) {
            val harness = harnessOf(skill.harnessId) ?: origin.harness ?: if (said == null) harnessOf(skill.providerDriver) else null
            origin = Origin(if (harness == null) RustSkillSourceKind.AGENTS else RustSkillSourceKind.HARNESS, harness)
        }
        val others = skill.alsoIn.mapNotNull(::originOf) +
            skill.alsoInHarnesses.mapNotNull(::harnessOf).map { Origin(RustSkillSourceKind.HARNESS, it) }
        val places = linkedSetOf(place(origin)).apply { others.forEach { add(place(it)) } }
        if (origin.kind == RustSkillSourceKind.HARNESS && origin.harness != active) {
            others.filter { it.kind != RustSkillSourceKind.HARNESS || (it.harness != null && it.harness == active) }
                .minWithOrNull(compareBy({ it.kind != RustSkillSourceKind.HARNESS }, { it.kind.ordinal }))
                ?.let { origin = it }
        }
        return Entry(index, skill, name, origin, places)
    }

    private fun merge(skills: List<RustSkillInput>, active: String?): List<Entry> {
        val merged = ArrayList<Entry>()
        val byId = HashMap<String, Entry>()
        val byFile = HashMap<Pair<String, String>, Entry>()
        skills.forEachIndexed { index, skill ->
            val entry = read(index, skill, active) ?: return@forEachIndexed
            val fileKey = entry.file.takeIf { it.isNotEmpty() }?.let { it to entry.name.lowercase(Locale.ROOT) }
            val first = byId[entry.id] ?: byFile[fileKey]?.takeIf { it.isShown || it.skill.providerDriver == null }
            if (first == null) {
                byId[entry.id] = entry
                if (fileKey != null) byFile.putIfAbsent(fileKey, entry)
                merged += entry
                return@forEachIndexed
            }
            first.places += entry.places
            if (entry.isHere(active) && !first.isHere(active)) {
                first.origin = entry.origin
                byId.putIfAbsent(first.id, first)
            }
        }
        return merged
    }

    private fun match(entry: Entry, query: String): Row? {
        val aliases = entry.skill.aliases + listOfNotNull(
            entry.name.takeIf { it != entry.label }, entry.name.takeIf { it.startsWith("goat:") }?.removePrefix("goat:"), entry.skill.pluginName,
        )
        DirectSharedRuleUniFfi.composerScore(query, entry.label, aliases, emptyList())?.let { return Row(entry, it, true) }
        val description = entry.skill.description.ifEmpty { return null }
        return DirectSharedRuleUniFfi.composerScore(query, entry.label, aliases, listOf(description to DESCRIPTION_WEIGHT))?.let { Row(entry, it, false) }
    }

    override fun rankSkillMenu(query: String, skills: List<RustSkillInput>, context: RustSkillContext): List<RustRankedSkill> {
        val active = harnessOf(context.providerDriver)
        val typed = ComposerTriggerMenuLogic.foldSearchText(query.trim().trimStart('/')).replace(whitespace, " ").trim()
        val shown = merge(skills, active).filter { it.isShown }
        var rows: List<Row>
        val first: Comparator<Row>
        if (typed.isEmpty()) {
            rows = shown.map { Row(it, 0.5, true) }
            first = compareBy({ it.entry.tier }, { it.entry.origin.harness.orEmpty() })
        } else {
            rows = shown.mapNotNull { match(it, typed) }.filter { it.entry.isHere(active) || (it.byName && it.score >= CLEAN_MATCH) }
            if (rows.any { it.byName && it.score >= CLEAN_MATCH && it.entry.isHere(active) }) rows = rows.filter { it.byName && it.score > 0.5 }
            first = compareByDescending<Row> { it.byName }.thenByDescending { it.score }.thenBy { it.entry.tier }
        }
        val frecency = context.usage.associate { it.id to frecency(it, context.nowMs) }
        val order = compareByDescending<Row> { it.entry.isHere(active) }.then(first)
            .thenByDescending { frecency[it.entry.id] ?: 0.0 }
            .thenBy { it.entry.origin.kind.ordinal }.thenBy { it.entry.label.lowercase(Locale.ROOT) }
            .thenBy { it.entry.origin.harness.orEmpty() }.thenBy { it.entry.index }
        return rows.sortedWith(order).groupBy { it.entry.isHere(active) }.values.flatMap { it.take(MAX_ZONE_ROWS) }.map { row ->
            val entry = row.entry
            RustRankedSkill(
                index = entry.index,
                id = entry.id,
                zone = if (entry.isHere(active)) RustSkillZone.AVAILABLE else RustSkillZone.OTHER,
                source = entry.origin.kind,
                harnessId = entry.origin.harness,
                badge = entry.skill.pluginName?.trim()?.takeIf { it.isNotEmpty() } ?: entry.origin.harness?.let { harnessLabels[it] ?: it },
                alsoInCount = entry.places.size - 1,
                score = row.score,
            )
        }
    }

    private fun halfLifeDays(id: String): Double = when (id.substringBefore(':')) {
        "window", "tab" -> 1.0
        "thread" -> 3.0
        "app" -> 7.0
        "file", "model" -> 14.0
        else -> 30.0
    }

    private fun frecency(usage: RustMentionUsage, nowMs: Long): Double {
        val sum = usage.pickedAtMs.sumOf { 2.0.pow(-((nowMs - it).coerceAtLeast(0L) / DAY_MS) / halfLifeDays(usage.id)) }
        return (ln(1.0 + sum) / ln(9.0)).coerceAtMost(1.0)
    }

    override fun rankRecentMentions(usage: List<RustMentionUsage>, nowMs: Long): List<String> = usage
        .filter { entry -> entry.pickedAtMs.maxOrNull()?.let { nowMs - it <= MAX_AGE_MS } == true }
        .sortedWith(compareByDescending<RustMentionUsage> { frecency(it, nowMs) }.thenByDescending { it.pickedAtMs.max() }.thenBy { it.id })
        .map { it.id }

    override fun recordMentionPick(usage: List<RustMentionUsage>, id: String, nowMs: Long): List<RustMentionUsage> {
        fun isFresh(at: Long) = nowMs - at <= MAX_AGE_MS
        val kept = usage.filter { it.id != id && it.pickedAtMs.any(::isFresh) }
        if (id.isEmpty()) return kept.takeLast(400)
        val picks = usage.filter { it.id == id }.flatMap { it.pickedAtMs.filter(::isFresh) } + nowMs
        return (kept + RustMentionUsage(id, picks.takeLast(24))).takeLast(400)
    }
}
