package si.goat.mobile.features.bots.chat

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONArray
import org.json.JSONObject
import java.text.Normalizer
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.auth.NewTaskContextWireCodec
import si.goat.mobile.core.auth.NewTaskContextWireRecord
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.agents.ComposerTrigger
import si.goat.mobile.features.threads.agents.ComposerTriggerDetector
import si.goat.mobile.features.threads.agents.ComposerTriggerKind
import si.goat.mobile.features.threads.agents.ComposerTriggerMenuLogic
import si.goat.mobile.features.threads.agents.ProviderSlashCommand
import si.goat.mobile.features.threads.detail.CrossThreadBot
import si.goat.mobile.features.threads.detail.CrossThreadBots

/**
 * Pending draft handoff between `MemoryDetails.kt` ("Ask to change" / "Ask to forget")
 * and `GoatBotComposerBar` (`W5-P1-7`). Exposes [version] so already-mounted composers react
 * immediately and only consumes a draft once `tryApplyDraft` succeeds (`P2-1`).
 */
object GoatBotPendingDraftBridge {
    private val pendingByEnv = ConcurrentHashMap<String, String>()
    private val _version = MutableStateFlow(0L)
    val version: StateFlow<Long> = _version.asStateFlow()
    private const val DEFAULT_KEY = "__default__"

    fun stage(environmentId: String?, draft: String) {
        val clean = draft.trim()
        if (clean.isEmpty()) return
        val key = environmentId?.trim()?.takeIf { it.isNotEmpty() } ?: DEFAULT_KEY
        pendingByEnv[key] = clean
        _version.value += 1L
    }

    fun peek(environmentId: String?): String? {
        val key = environmentId?.trim()?.takeIf { it.isNotEmpty() }
        if (key != null) {
            pendingByEnv[key]?.let { return it }
        }
        return pendingByEnv[DEFAULT_KEY]
    }

    fun consumeIfMatches(environmentId: String?, expected: String): Boolean {
        val key = environmentId?.trim()?.takeIf { it.isNotEmpty() }
        if (key != null && pendingByEnv.remove(key, expected)) return true
        return pendingByEnv.remove(DEFAULT_KEY, expected)
    }

    fun take(environmentId: String?): String? {
        val key = environmentId?.trim()?.takeIf { it.isNotEmpty() }
        if (key != null) {
            pendingByEnv.remove(key)?.let { return it }
        }
        return pendingByEnv.remove(DEFAULT_KEY)
    }

    internal fun clearForTest() {
        pendingByEnv.clear()
        _version.value = 0L
    }
}

/**
 * Staged `contextRecords` + optional handle-stripped text for bot chat `send_input` (`P0-2`),
 * consumed inside `LiveGoatBotFullService.sendMessageInternal` so `expectedPoolOwner`, remote
 * `machine`, and uploaded `attachments` are always preserved.
 */
internal data class StagedBotSendContext(
    val contextRecords: JSONArray,
    val overrideText: String? = null,
)

internal object GoatBotSendContextBridge {
    private val staged = ConcurrentHashMap<String, StagedBotSendContext>()

    private fun key(environmentId: String?, threadId: String?): String {
        val env = environmentId?.trim().orEmpty()
        val rawTid = threadId?.trim()?.takeIf { it.isNotEmpty() }?.let {
            HostScopedThreadId.parse(it, env).threadId.trim()
        }.orEmpty()
        return "$env::$rawTid"
    }

    fun stage(
        environmentId: String?,
        threadId: String?,
        contextRecords: JSONArray,
        overrideText: String? = null,
    ) {
        val k = key(environmentId, threadId)
        if (contextRecords.length() == 0 && overrideText == null) {
            staged.remove(k)
            return
        }
        staged[k] = StagedBotSendContext(contextRecords, overrideText)
    }

    fun take(environmentId: String?, threadId: String?): StagedBotSendContext? =
        staged.remove(key(environmentId, threadId))

    /** Whether the message about to go is written to another bot than the one of its chat. */
    fun isRouted(environmentId: String?, threadId: String?): Boolean =
        staged[key(environmentId, threadId)]?.contextRecords?.let(::namesRecipient) == true

    fun namesRecipient(contextRecords: JSONArray): Boolean =
        (0 until contextRecords.length()).any { contextRecords.optJSONObject(it)?.optString("kind") == "bot" }

    fun clear(environmentId: String?, threadId: String?) {
        staged.remove(key(environmentId, threadId))
    }

    fun clearForTest() {
        staged.clear()
    }
}

data class GoatBotTriggerSkill(
    val name: String,
    val description: String = "",
)

data class GoatBotTriggerBot(
    val botId: String,
    val name: String,
    val purpose: String? = null,
    /** The bot's own chat, which a reference to the bot points at. */
    val sessionThreadId: String? = null,
    val face: CrossThreadBot? = null,
)

data class GoatBotTriggerMachine(
    val environmentId: String,
    val label: String,
)

data class GoatBotTriggerThread(
    val environmentId: String,
    val threadId: String,
    val title: String,
    val updatedAtMs: Long = 0L,
    val machine: String? = null,
)

data class GoatBotTriggerSources(
    val skills: List<GoatBotTriggerSkill> = emptyList(),
    val bots: List<GoatBotTriggerBot> = emptyList(),
    val currentBotId: String? = null,
    val machines: List<GoatBotTriggerMachine> = emptyList(),
    val threads: List<GoatBotTriggerThread> = emptyList(),
    val providerCommands: List<ProviderSlashCommand> = emptyList(),
)

data class GoatBotComposerTarget(
    val botId: String,
    val name: String,
)

sealed interface GoatBotTypedAddress {
    data object None : GoatBotTypedAddress
    data class Bot(val target: GoatBotComposerTarget, val text: String) : GoatBotTypedAddress
    data class Unknown(val handle: String) : GoatBotTypedAddress
}

enum class GoatBotSuggestionKind { BOT, MACHINE, THREAD, SKILL, COMMAND }

enum class GoatBotSuggestionAction { MODEL, CLEAR }

data class GoatBotSuggestionRow(
    val id: String,
    val kind: GoatBotSuggestionKind,
    val title: String,
    val description: String,
    val insertText: String? = null,
    val action: GoatBotSuggestionAction? = null,
    val botTarget: GoatBotComposerTarget? = null,
    val threadRecord: NewTaskContextWireRecord.Thread? = null,
    val face: CrossThreadBot? = null,
)

data class GoatBotSuggestionSection(
    val title: String,
    val rows: List<GoatBotSuggestionRow>,
)

/**
 * 1:1 port of RN `goatBotComposerTriggers.ts`, `goatBotAtTag.ts`, and `goatBotComposerTarget.ts` (`W5-P1-1`).
 */
object GoatBotTriggerEngine {
    const val MAX_SUGGESTIONS = 8
    private val CODING_ONLY_COMMANDS = setOf("plan", "default", "fork", "side", "status", "compact", "usage-limits")
    private val LEADING_AT_HANDLE = Regex("^@([\\p{L}\\p{N}_-]+)(?=[\\s,:]|$)")
    private val SESSION_COMMAND = Regex("^/(?:clear|compact)$", RegexOption.IGNORE_CASE)
    private val NON_HANDLE_CHARS = Regex("[^\\p{L}\\p{N}_-]+")

    fun detect(text: String, cursor: Int): ComposerTrigger? {
        val trigger = ComposerTriggerDetector.detect(text, cursor) ?: return null
        if (trigger.kind == ComposerTriggerKind.PULL_REQUEST) return null
        return trigger
    }

    fun formatAtHandle(name: String, fallbackId: String = "bot"): String {
        val cleaned = Normalizer.normalize(name, Normalizer.Form.NFC)
            .trim()
            .trimStart('@')
            .replace(Regex("\\s+"), "-")
            .replace(NON_HANDLE_CHARS, "")
            .replace(Regex("-+"), "-")
            .trim('-')
        if (cleaned.isNotEmpty()) return cleaned
        val fallback = Normalizer.normalize(fallbackId, Normalizer.Form.NFC)
            .trim()
            .trimStart('@')
            .replace(Regex("\\s+"), "-")
            .replace(NON_HANDLE_CHARS, "")
        return fallback.ifEmpty { "bot" }
    }

    private fun mentionKey(value: String): String =
        Normalizer.normalize(value, Normalizer.Form.NFC).trim().trimStart('@').lowercase(Locale.ROOT)

    fun readTypedBotAddress(
        text: String,
        bots: List<GoatBotTriggerBot>,
        currentBotId: String?,
        machines: List<GoatBotTriggerMachine> = emptyList(),
    ): GoatBotTypedAddress {
        val trimmed = text.trimStart()
        val match = LEADING_AT_HANDLE.find(trimmed) ?: return GoatBotTypedAddress.None
        val handle = match.groupValues[1]
        val key = mentionKey(handle)
        val matchedBot = KoreanAddressParticles.match(key) { named -> bots.firstOrNull { isNamed(it, named) } }
        if (matchedBot != null) {
            if (matchedBot.botId == currentBotId) return GoatBotTypedAddress.None
            val rest = trimmed.substring(match.range.last + 1).trimStart(' ', '\t', ',', ':')
            return GoatBotTypedAddress.Bot(
                target = GoatBotComposerTarget(matchedBot.botId, matchedBot.name.trim().ifEmpty { matchedBot.botId }),
                text = rest,
            )
        }
        if (machines.any { mentionKey(it.label.trim().replace(Regex("\\s+"), "-")) == key }) {
            return GoatBotTypedAddress.None
        }
        // "@GOAT에게서 받은 …" talks about the bot and stays with the bot of this chat.
        val source = KoreanAddressParticles.source(key)
        if (source != null && bots.any { isNamed(it, source) }) return GoatBotTypedAddress.None
        return GoatBotTypedAddress.Unknown("@$handle")
    }

    private fun isNamed(bot: GoatBotTriggerBot, key: String): Boolean =
        mentionKey(formatAtHandle(bot.name, bot.botId)) == key || mentionKey(bot.name) == key || mentionKey(bot.botId) == key

    /** A message of "/clear" or "/compact" acts on one bot's session. Written to another bot it would only reach it as words. */
    fun isSessionCommand(text: String): Boolean = SESSION_COMMAND.matches(text.trim())

    fun buildSections(
        trigger: ComposerTrigger?,
        sources: GoatBotTriggerSources,
        canOpenModel: Boolean,
        canClear: Boolean,
    ): List<GoatBotSuggestionSection> {
        if (trigger == null) return emptyList()
        return when (trigger.kind) {
            ComposerTriggerKind.SKILL -> buildSkillSections(trigger.query, sources.skills)
            ComposerTriggerKind.PATH -> buildMentionSections(trigger, sources)
            ComposerTriggerKind.SLASH_COMMAND -> buildSlashSections(trigger, sources, canOpenModel, canClear)
            ComposerTriggerKind.PULL_REQUEST -> emptyList()
        }
    }

    fun applySuggestion(
        text: String,
        trigger: ComposerTrigger,
        row: GoatBotSuggestionRow,
    ): Pair<String, Int> {
        val insert = row.insertText
        return if (insert == null) {
            ComposerTriggerMenuLogic.replaceTrigger(text, trigger, "", trailingSpace = false)
        } else {
            ComposerTriggerMenuLogic.replaceTrigger(text, trigger, insert, trailingSpace = true)
        }
    }

    fun caretAfterEdit(previous: String, next: String): Int {
        var start = 0
        while (start < previous.length && start < next.length && previous[start] == next[start]) start += 1
        var fromEnd = 0
        while (
            fromEnd < previous.length - start &&
            fromEnd < next.length - start &&
            previous[previous.length - 1 - fromEnd] == next[next.length - 1 - fromEnd]
        ) {
            fromEnd += 1
        }
        return (next.length - fromEnd).coerceIn(0, next.length)
    }

    private fun buildSkillSections(
        query: String,
        skills: List<GoatBotTriggerSkill>,
    ): List<GoatBotSuggestionSection> {
        val needle = query.trim().lowercase(Locale.ROOT)
        val rows = skills
            .distinctBy { it.name.lowercase(Locale.ROOT) }
            .filter { needle.isEmpty() || it.name.lowercase(Locale.ROOT).contains(needle) || it.description.lowercase(Locale.ROOT).contains(needle) }
            .take(MAX_SUGGESTIONS)
            .map { skill ->
                GoatBotSuggestionRow(
                    id = "skill:${skill.name}",
                    kind = GoatBotSuggestionKind.SKILL,
                    title = "\$${skill.name}",
                    description = skill.description,
                    insertText = "\$${skill.name}",
                )
            }
        return if (rows.isEmpty()) emptyList() else listOf(GoatBotSuggestionSection("Skills", rows))
    }

    private fun buildMentionSections(
        trigger: ComposerTrigger,
        sources: GoatBotTriggerSources,
    ): List<GoatBotSuggestionSection> {
        val rawQuery = trigger.query
        val orderedBots = if (sources.currentBotId != null) {
            val others = sources.bots.filter { it.botId != sources.currentBotId }
            val current = sources.bots.filter { it.botId == sources.currentBotId }
            others + current
        } else {
            sources.bots
        }
        val firstSpace = rawQuery.indexOf(' ')
        if (firstSpace > 0 && orderedBots.isNotEmpty()) {
            val leading = mentionKey(rawQuery.substring(0, firstSpace))
            if (KoreanAddressParticles.match(leading) { named -> orderedBots.firstOrNull { isNamed(it, named) } } != null) {
                return emptyList()
            }
        }
        val query = rawQuery.trim().lowercase(Locale.ROOT)
        val sortedThreads = sources.threads.sortedByDescending { it.updatedAtMs }
        fun matching(words: String) = orderedBots.filter { bot ->
            words.isEmpty() ||
                bot.name.lowercase(Locale.ROOT).contains(words) ||
                formatAtHandle(bot.name, bot.botId).lowercase(Locale.ROOT).contains(words) ||
                bot.purpose.orEmpty().lowercase(Locale.ROOT).contains(words)
        }
        val botRows = matching(query).ifEmpty { KoreanAddressParticles.strip(query)?.let(::matching).orEmpty() }
            .take(if (query.isEmpty()) 3 else 4)
            .map { botRow(it, isRecipient = trigger.rangeStart == 0) }
        val machineRows = sources.machines
            .filter { query.isEmpty() || it.label.lowercase(Locale.ROOT).contains(query) }
            .take(if (query.isEmpty()) 2 else 3)
            .map { m ->
                val slug = m.label.trim().replace(Regex("\\s+"), "-")
                GoatBotSuggestionRow(
                    id = "machine:${m.environmentId}",
                    kind = GoatBotSuggestionKind.MACHINE,
                    title = m.label,
                    description = "Machine",
                    insertText = "@$slug",
                )
            }
        val threadRows = sortedThreads
            .filter { t ->
                query.isEmpty() ||
                    t.title.lowercase(Locale.ROOT).contains(query) ||
                    t.threadId.lowercase(Locale.ROOT).contains(query)
            }
            .take(if (query.isEmpty()) 3 else 4)
            .map { t ->
                val title = t.title.trim().ifEmpty { t.threadId }
                val safeTitle = title.replace("[", "&#91;").replace("]", "&#93;")
                val link = "[$safeTitle](goat-thread://v1/${t.threadId})"
                val remoteNodeId = t.machine?.let { t.environmentId }
                    ?.takeIf { NewTaskContextWireCodec.isValidMachineNodeId(it) }
                GoatBotSuggestionRow(
                    id = "thread:${t.environmentId}:${t.threadId}",
                    kind = GoatBotSuggestionKind.THREAD,
                    title = title,
                    description = t.machine?.let { "Thread · $it" } ?: "Thread",
                    insertText = if (t.machine == null) link else "$link (on ${t.machine})",
                    threadRecord = NewTaskContextWireRecord.Thread(
                        mentionId = NewTaskContextWireCodec.sanitizeMentionId("thr_${t.threadId}"),
                        threadId = t.threadId,
                        title = title,
                        machineNodeId = remoteNodeId,
                        machineName = if (remoteNodeId != null) t.machine else null,
                    ),
                )
            }
        return buildList {
            if (botRows.isNotEmpty()) add(GoatBotSuggestionSection("Bots", botRows))
            if (machineRows.isNotEmpty()) add(GoatBotSuggestionSection("Machines", machineRows))
            if (threadRows.isNotEmpty()) add(GoatBotSuggestionSection("Threads", threadRows))
        }
    }

    /** At the start of the message a bot is who it goes to. Anywhere else it is only named, as a thread is. */
    private fun botRow(bot: GoatBotTriggerBot, isRecipient: Boolean): GoatBotSuggestionRow {
        val handle = formatAtHandle(bot.name, bot.botId)
        val name = bot.name.trim().ifEmpty { bot.botId }
        val session = bot.sessionThreadId?.let { HostScopedThreadId.parse(it).threadId.trim() }?.takeIf { it.isNotEmpty() }
        val row = GoatBotSuggestionRow(
            id = "bot:${bot.botId}",
            kind = GoatBotSuggestionKind.BOT,
            title = "@$handle",
            description = bot.purpose?.takeIf { it.isNotBlank() } ?: bot.name.ifBlank { "Bot" },
            face = bot.face,
        )
        return when {
            isRecipient -> row.copy(botTarget = GoatBotComposerTarget(bot.botId, name))
            session == null -> row.copy(insertText = "@$handle")
            else -> row.copy(
                insertText = "[${name.replace("[", "&#91;").replace("]", "&#93;")}](goat-thread://v1/$session)",
                threadRecord = NewTaskContextWireRecord.Thread(
                    mentionId = NewTaskContextWireCodec.sanitizeMentionId("thr_$session"),
                    threadId = session,
                    title = name,
                    botId = bot.botId,
                    botName = name,
                ),
            )
        }
    }

    private fun buildSlashSections(
        trigger: ComposerTrigger,
        sources: GoatBotTriggerSources,
        canOpenModel: Boolean,
        canClear: Boolean,
    ): List<GoatBotSuggestionSection> {
        val query = trigger.query.trimStart('/').trim().lowercase(Locale.ROOT)
        val commands = ArrayList<GoatBotSuggestionRow>()
        if (canClear && trigger.rangeStart == 0) {
            commands += GoatBotSuggestionRow(
                id = "command:clear",
                kind = GoatBotSuggestionKind.COMMAND,
                title = "/clear",
                description = "Clear context and start a fresh session",
                action = GoatBotSuggestionAction.CLEAR,
            )
        }
        if (canOpenModel) {
            commands += GoatBotSuggestionRow(
                id = "command:model",
                kind = GoatBotSuggestionKind.COMMAND,
                title = "/model",
                description = "Switch the bot's model",
                action = GoatBotSuggestionAction.MODEL,
            )
        }
        if (trigger.rangeStart == 0) {
            val skillNames = sources.skills.mapTo(HashSet()) { it.name.trim().lowercase(Locale.ROOT) }
            val seen = commands.mapTo(HashSet()) { it.title.removePrefix("/").lowercase(Locale.ROOT) }
            for (cmd in sources.providerCommands) {
                val name = cmd.name.trim()
                val key = name.lowercase(Locale.ROOT)
                if (name.isEmpty() || key in CODING_ONLY_COMMANDS || key in skillNames || !seen.add(key)) continue
                commands += GoatBotSuggestionRow(
                    id = "command:$name",
                    kind = GoatBotSuggestionKind.COMMAND,
                    title = "/$name",
                    description = cmd.description,
                    insertText = "/$name",
                )
            }
        }
        val matchedCommands = commands.filter { cmd ->
            query.isEmpty() || cmd.title.removePrefix("/").lowercase(Locale.ROOT).contains(query)
        }
        val matchedSkills = if (query.isEmpty()) {
            emptyList()
        } else {
            sources.skills
                .distinctBy { it.name.lowercase(Locale.ROOT) }
                .filter { it.name.lowercase(Locale.ROOT).contains(query) }
                .take(4)
                .map { skill ->
                    GoatBotSuggestionRow(
                        id = "skill:${skill.name}",
                        kind = GoatBotSuggestionKind.SKILL,
                        title = "\$${skill.name}",
                        description = skill.description,
                        insertText = "\$${skill.name}",
                    )
                }
        }
        return buildList {
            if (matchedCommands.isNotEmpty()) add(GoatBotSuggestionSection("Commands", matchedCommands.take(MAX_SUGGESTIONS)))
            if (matchedSkills.isNotEmpty()) add(GoatBotSuggestionSection("Skills", matchedSkills))
        }
    }
}

/**
 * Builds canonical Rust `ComposerContextRecord[]` JSON for bot chat `send_input` (`W5-P1-1`):
 * - `kind: "bot"` (`mentionId: "bot-target"`, `botId`, `name`) when addressing another bot
 * - `kind: "thread"` for any mentioned threads referenced in [text].
 */
fun buildBotSendContextRecords(
    targetBot: GoatBotComposerTarget?,
    text: String,
    stagedThreads: List<NewTaskContextWireRecord.Thread> = emptyList(),
): JSONArray {
    val records = ArrayList<NewTaskContextWireRecord>()
    if (targetBot != null && targetBot.botId.isNotBlank()) {
        records += NewTaskContextWireRecord.Bot(
            mentionId = "bot-target",
            botId = targetBot.botId,
            name = targetBot.name.takeIf { it.isNotBlank() },
        )
    }
    val inlineThreads = NewTaskContextWireCodec.extractThreadContextRecordsFromText(text)
    val stagedById = stagedThreads.associateBy { it.threadId }
    val seen = HashSet<String>()
    for (inline in inlineThreads) {
        if (seen.add(inline.threadId)) {
            records += stagedById[inline.threadId] ?: inline
        }
    }
    return NewTaskContextWireCodec.encodeContextRecordsJson(records)
}

/** A computer passes a message only between its own bots, so a chat offers the ones it lives with. */
private fun addressableBots(bots: List<BotSummary>, environmentId: String?): List<GoatBotTriggerBot> = bots
    .filter { bot -> environmentId.isNullOrBlank() || bot.rosterEnvironmentId.isNullOrBlank() || bot.rosterEnvironmentId == environmentId }
    .map { bot ->
        GoatBotTriggerBot(
            botId = bot.id,
            name = bot.name.ifBlank { bot.id },
            purpose = bot.roleSummary.takeIf { it.isNotBlank() },
            sessionThreadId = bot.sessionThreadId,
            face = CrossThreadBots.of(bot),
        )
    }

internal fun resolveSyncBotAddressRoster(
    coreClient: GoatCoreClient?,
    fallback: GoatBotTriggerSources,
    environmentId: String? = null,
): Pair<List<GoatBotTriggerBot>, List<GoatBotTriggerMachine>> {
    val ws = coreClient?.workspace?.value ?: return fallback.bots to fallback.machines
    val bots = addressableBots(ws.bots, environmentId).ifEmpty { fallback.bots }
    val machines = ws.hosts.map { host ->
        GoatBotTriggerMachine(environmentId = host.id, label = host.name.ifBlank { host.id })
    }.ifEmpty { fallback.machines }
    return bots to machines
}

internal suspend fun loadBotTriggerSourcesFromClient(
    coreClient: GoatCoreClient,
    environmentId: String?,
    currentBotId: String?,
): GoatBotTriggerSources {
    val ws = coreClient.workspace.value
    val hostsById = ws.hosts.associateBy { it.id }
    val bots = addressableBots(ws.bots, environmentId)
    val machines = ws.hosts.map { host ->
        GoatBotTriggerMachine(environmentId = host.id, label = host.name.ifBlank { host.id })
    }
    val threads = ws.threads
        .filterNot { it.isArchived }
        .take(30)
        .map { summary ->
            val parsed = HostScopedThreadId.parse(summary.id, summary.environmentId)
            val env = parsed.environmentId.ifBlank { environmentId.orEmpty() }
            GoatBotTriggerThread(
                environmentId = env,
                threadId = parsed.threadId,
                title = summary.title.ifBlank { parsed.threadId },
                updatedAtMs = summary.updatedEpochMs,
                machine = if (environmentId != null && env.isNotBlank() && env != environmentId) hostsById[env]?.name else null,
            )
        }
    val envForSkills = environmentId?.takeIf { it.isNotBlank() } ?: ws.hosts.firstOrNull { it.isOnline }?.id
    val skills = if (envForSkills != null) loadBotSkillsCached(coreClient, envForSkills) else emptyList()
    return GoatBotTriggerSources(
        skills = skills,
        bots = bots,
        currentBotId = currentBotId,
        machines = machines,
        threads = threads,
    )
}
