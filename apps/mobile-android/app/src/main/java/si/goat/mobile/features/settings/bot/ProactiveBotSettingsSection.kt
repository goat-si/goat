package si.goat.mobile.features.settings.bot

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import java.text.DateFormatSymbols
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.ensureLiveHostSettings
import si.goat.mobile.features.settings.proactiveActionImpl
import si.goat.mobile.features.settings.saveHostSettingImpl

private val BRIEFING_TIME = Regex("^([01]\\d|2[0-3]):[0-5]\\d$")
private const val FOLLOW_MS = 1_000L
private const val FOUR_HOURS_MS = 4L * 60 * 60 * 1000

/** 0 is Sunday (crates/goat2-contracts ProactiveBotSettings.morning_briefing_weekdays). */
private val WORKDAYS = (1..5).toList()
private val ALL_DAYS = (0..6).toList()

private val LEVELS = listOf(
    "off" to R.string.b21_proactive_level_off,
    "briefings_only" to R.string.b21_proactive_level_briefings,
    "balanced" to R.string.b21_proactive_level_balanced,
    "proactive" to R.string.b21_proactive_level_proactive,
)

/** A copy with [change] applied. Every field the computer sent is kept, because saving replaces the whole object. */
internal fun JSONObject.edited(change: JSONObject.() -> Unit): JSONObject = JSONObject(toString()).apply(change)

private fun JSONObject.editedSources(change: JSONObject.() -> Unit) = edited {
    put("sources", (optJSONObject("sources") ?: JSONObject()).edited(change))
}

internal fun parseChannelIds(raw: String): List<String> = raw.split(Regex("[\\s,]+")).filter { it.isNotEmpty() }.distinct()

private fun JSONArray?.strings(): List<String> = if (this == null) emptyList() else (0 until length()).map { optString(it) }

/** The proactive settings and actions of one computer. Values change on screen only after the computer accepted them. */
internal class ProactiveBotController(
    private val environmentId: String,
    private val scope: CoroutineScope,
    private val read: suspend () -> JSONObject?,
    private val save: suspend (JSONObject) -> M4CResult<Unit>,
    private val action: suspend (JSONObject) -> M4CResult<JSONObject>,
) {
    constructor(service: LiveSettingsSuiteService, environmentId: String, scope: CoroutineScope) : this(
        environmentId, scope,
        read = { service.ensureLiveHostSettings(environmentId)?.let { it.optJSONObject("proactiveBot") ?: JSONObject() } },
        save = { service.saveHostSettingImpl(environmentId, "proactiveBot", it) },
        action = { service.proactiveActionImpl(environmentId, it) },
    )

    /** Null until read. Empty when the computer's settings have no Proactive Bot, because its GOAT is too old. */
    var settings by mutableStateOf<JSONObject?>(null)
        private set
    val unsupported: Boolean get() = settings?.length() == 0
    var busy by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    var feedback by mutableStateOf<String?>(null)
        private set
    var audit by mutableStateOf<List<JSONObject>>(emptyList())
        private set
    var discordTokenSaved by mutableStateOf<Boolean?>(null)
        private set
    var loaded by mutableStateOf(false)
        private set

    fun load() = run {
        settings = readChanged() ?: settings
        loaded = true
        if (settings != null && !unsupported) {
            perform(JSONObject().put("action", "get_status"))
            perform(JSONObject().put("action", "list_audit").put("limit", 5))
        }
    }

    /** Follows changes made elsewhere while the page is open. The live settings map has no flow to collect. */
    suspend fun follow() {
        while (true) {
            delay(FOLLOW_MS)
            if (!busy && settings != null) readChanged()?.let { settings = it }
        }
    }

    fun update(change: JSONObject.() -> Unit) = replace { it.edited(change) }

    fun updateSources(change: JSONObject.() -> Unit) = replace { it.editedSources(change) }

    fun runNow(done: String) = run {
        val answer = perform(JSONObject().put("action", "run_now").put("forceIncludeRecent", true)) ?: return@run
        feedback = answer.optString("message").trim().ifEmpty { done }
        perform(JSONObject().put("action", "list_audit").put("limit", 5))
    }

    fun refreshAudit() = run { perform(JSONObject().put("action", "list_audit").put("limit", 5)) }

    /** Saves [token], or clears the saved one when it is null. The token is never kept or shown. */
    fun saveDiscordToken(token: String?, onSaved: () -> Unit) = run {
        val request = JSONObject().put("action", "update_discord_token")
        token?.let { request.put("token", it.trim()) }
        if (perform(request) != null) onSaved()
    }

    fun unmute(kind: String, sourceId: String, listKey: String) = run {
        perform(JSONObject().put("action", "mute_source").put("kind", kind).put("sourceId", sourceId).put("muted", false)) ?: return@run
        settings = settings?.edited { put(listKey, JSONArray(optJSONArray(listKey).strings() - sourceId)) }
    }

    fun reject(message: String) {
        error = message
    }

    private var lastReading: String? = null

    /** The computer's settings when they differ from the last reading, else null. */
    private suspend fun readChanged(): JSONObject? {
        val reading = read() ?: return null
        val text = reading.toString()
        return reading.takeIf { text != lastReading }.also { lastReading = text }
    }

    /** Applies [change] to the newest settings: saving replaces the whole object, so an old copy would undo others' edits. */
    private fun replace(change: (JSONObject) -> JSONObject) = run {
        val current = readChanged()?.also { settings = it } ?: settings ?: return@run
        if (unsupported) return@run
        val next = change(current)
        when (val saved = save(next)) {
            is M4CResult.Success -> settings = next
            is M4CResult.Failure -> error = saved.error.message
        }
    }

    private suspend fun perform(request: JSONObject): JSONObject? = when (val result = action(request)) {
        is M4CResult.Failure -> {
            error = result.error.message
            null
        }
        is M4CResult.Success -> result.value.also { value ->
            value.optJSONArray("audit")?.let { rows -> audit = (0 until rows.length()).mapNotNull(rows::optJSONObject) }
            value.optJSONObject("status")?.let { discordTokenSaved = it.optBoolean("discordTokenConfigured", false) }
        }
    }

    private fun run(block: suspend () -> Unit) {
        if (busy) return
        busy = true
        error = null
        feedback = null
        scope.launch {
            try {
                block()
            } finally {
                busy = false
            }
        }
    }
}

@Composable
internal fun rememberProactiveBotController(
    service: LiveSettingsSuiteService?,
    environmentId: String?,
    connected: Boolean,
): ProactiveBotController? {
    val scope = rememberCoroutineScope()
    val controller = remember(service, environmentId, connected) {
        if (service == null || environmentId == null || !connected) null else ProactiveBotController(service, environmentId, scope)
    }
    LaunchedEffect(controller) {
        controller?.load()
        controller?.follow()
    }
    return controller
}

/** Settings > GOAT Bot > Proactive Bot (RN MobileProactiveBotSection.tsx). */
@Composable
internal fun ProactiveBotSettingsSection(
    controller: ProactiveBotController?,
    computer: String,
    canWrite: Boolean,
    nowMs: () -> Long = System::currentTimeMillis,
) {
    Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
        val settings = controller?.settings
        if (controller == null || settings == null || controller.unsupported) {
            AutomationInsetSection(title = stringResource(R.string.b21_proactive_title)) {
                Line(
                    if (controller == null) stringResource(R.string.b21_proactive_connect, computer)
                    else if (controller.unsupported) stringResource(R.string.b21_proactive_update, computer)
                    else stringResource(if (controller.loaded) R.string.b21_proactive_unreadable else R.string.b21_proactive_loading),
                )
                if (controller?.loaded == true) {
                    AutomationValueRow(stringResource(R.string.b21_retry), null, !controller.busy, controller::load)
                }
            }
            return@Column
        }
        controller.error?.let {
            Text(it, Modifier.semantics { liveRegion = LiveRegionMode.Assertive }, color = GoatTheme.colors.danger)
        }
        if (!canWrite) Line(stringResource(R.string.b21_proactive_no_permission))
        ProactiveControls(controller, settings, canWrite && !controller.busy, nowMs)
    }
}

@Composable
private fun ProactiveControls(controller: ProactiveBotController, settings: JSONObject, writable: Boolean, nowMs: () -> Long) {
    val on = settings.optBoolean("enabled", true)
    val usable = writable && on
    val sources = settings.optJSONObject("sources") ?: JSONObject()
    val indefinitely = settings.optBoolean("paused", false)
    val paused = indefinitely || settings.optLong("pausedUntilMs", 0L) > nowMs()
    val done = stringResource(R.string.b21_proactive_run_done)

    AutomationInsetSection(title = stringResource(R.string.b21_proactive_title)) {
        Toggle(R.string.b21_proactive_enable, R.string.b21_proactive_enable_detail, on, writable) { controller.update { put("enabled", it) } }
        HorizontalDivider(color = GoatTheme.colors.divider)
        Toggle(R.string.b21_proactive_briefing, R.string.b21_proactive_briefing_detail, settings.optBoolean("morningBriefingEnabled", true), usable) {
            controller.update { put("morningBriefingEnabled", it) }
        }
        HorizontalDivider(color = GoatTheme.colors.divider)
        Toggle(R.string.b21_proactive_nudges, R.string.b21_proactive_nudges_detail, settings.optBoolean("contextualNudgesEnabled", true), usable) {
            controller.update { put("contextualNudgesEnabled", it) }
        }
        HorizontalDivider(color = GoatTheme.colors.divider)
        AutomationValueRow(stringResource(R.string.b21_proactive_run), null, usable, { controller.runNow(done) }, subtitle = controller.feedback)
        HorizontalDivider(color = GoatTheme.colors.divider)
        if (paused) {
            AutomationValueRow(
                stringResource(R.string.b21_proactive_resume),
                stringResource(if (indefinitely) R.string.b21_proactive_paused else R.string.b21_proactive_paused_for_now),
                writable,
                { controller.update { remove("pausedUntilMs"); put("paused", false) } },
            )
        } else {
            AutomationValueRow(stringResource(R.string.b21_proactive_pause_hours), null, usable, {
                controller.update { put("paused", false).put("pausedUntilMs", nowMs() + FOUR_HOURS_MS) }
            })
            HorizontalDivider(color = GoatTheme.colors.divider)
            AutomationValueRow(stringResource(R.string.b21_proactive_pause), null, usable, {
                controller.update { remove("pausedUntilMs"); put("paused", true) }
            })
        }
    }

    AutomationInsetSection(title = stringResource(R.string.b21_proactive_level)) {
        Column(Modifier.padding(16.dp)) {
            Choices(LEVELS, settings.optString("proactivityLevel", "balanced"), usable) { controller.update { put("proactivityLevel", it) } }
        }
    }

    val badTime = stringResource(R.string.b21_proactive_time_invalid)
    val days = (settings.optJSONArray("morningBriefingWeekdays") ?: JSONArray(WORKDAYS)).let { d -> (0 until d.length()).map(d::optInt).sorted() }
    AutomationInsetSection(title = stringResource(R.string.b21_proactive_schedule)) {
        SavedField(settings.optString("morningBriefingTime", "08:30"), R.string.b21_proactive_time, usable) {
            if (BRIEFING_TIME.matches(it.trim())) controller.update { put("morningBriefingTime", it.trim()) } else controller.reject(badTime)
        }
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(stringResource(R.string.b21_proactive_days), style = MaterialTheme.typography.bodyLarge, color = GoatTheme.colors.foreground)
            // Days chosen on the computer that match neither set stay as they are until the person picks one.
            if (days != WORKDAYS && days != ALL_DAYS) {
                val names = DateFormatSymbols.getInstance().shortWeekdays
                Text(
                    days.mapNotNull { names.getOrNull(it + 1) }.joinToString(", "),
                    style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foregroundMuted,
                )
            }
            Choices(listOf(WORKDAYS to R.string.b21_proactive_weekdays, ALL_DAYS to R.string.b21_proactive_every_day), days, usable) {
                controller.update { put("morningBriefingWeekdays", JSONArray(it)) }
            }
        }
    }

    AutomationInsetSection(title = stringResource(R.string.b21_proactive_sources), footer = stringResource(R.string.b21_proactive_sources_footer)) {
        listOf(
            Triple("threadsEnabled", R.string.b21_proactive_threads, R.string.b21_proactive_threads_detail),
            Triple("githubEnabled", R.string.b21_proactive_github, R.string.b21_proactive_github_detail),
            Triple("slackEnabled", R.string.b21_proactive_slack, R.string.b21_proactive_slack_detail),
            Triple("discordEnabled", R.string.b21_proactive_discord, R.string.b21_proactive_discord_detail),
        ).forEach { (key, label, detail) ->
            // A source the computer left out has the host's default: threads and GitHub on, Slack and Discord off.
            val fallback = key == "threadsEnabled" || key == "githubEnabled"
            Toggle(label, detail, sources.optBoolean(key, fallback), usable) { controller.updateSources { put(key, it) } }
            HorizontalDivider(color = GoatTheme.colors.divider)
        }
        SavedField(sources.optJSONArray("slackChannelIds").strings().joinToString(", "), R.string.b21_proactive_slack_ids, usable) {
            controller.updateSources { put("slackChannelIds", JSONArray(parseChannelIds(it))) }
        }
        SavedField(sources.optJSONArray("discordChannelIds").strings().joinToString(", "), R.string.b21_proactive_discord_ids, usable) {
            controller.updateSources { put("discordChannelIds", JSONArray(parseChannelIds(it))) }
        }
        DiscordToken(controller, writable)
    }

    val muted = listOf("mutedProjects" to "threads", "mutedRepos" to "github", "mutedChannels" to null).flatMap { (key, kind) ->
        settings.optJSONArray(key).strings().map { Triple(key, kind ?: if (it.startsWith("discord:")) "discord" else "slack", it) }
    }
    if (muted.isNotEmpty()) {
        AutomationInsetSection(title = stringResource(R.string.b21_proactive_muted)) {
            muted.forEach { (key, kind, id) ->
                AutomationValueRow(id, stringResource(R.string.b21_proactive_unmute), writable, { controller.unmute(kind, id, key) })
            }
        }
    }

    AutomationInsetSection(title = stringResource(R.string.b21_proactive_log)) {
        AutomationValueRow(stringResource(R.string.b21_proactive_log_refresh), null, !controller.busy, controller::refreshAudit)
        if (controller.audit.isEmpty()) Line(stringResource(R.string.b21_proactive_log_empty))
        controller.audit.take(5).forEach { row ->
            HorizontalDivider(color = GoatTheme.colors.divider)
            Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp).semantics(mergeDescendants = true) {}) {
                Text(stringResource(outcomeLabel(row.optString("outcome"))), style = MaterialTheme.typography.bodyLarge, color = GoatTheme.colors.foreground)
                row.optString("detail").trim().takeIf { it.isNotEmpty() }?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted)
                }
            }
        }
    }
}

private fun outcomeLabel(outcome: String): Int = when (outcome) {
    "surfaced" -> R.string.b21_proactive_outcome_surfaced
    "nothing_to_do" -> R.string.b21_proactive_outcome_nothing
    "deferred_quiet_hours" -> R.string.b21_proactive_outcome_quiet
    "paused" -> R.string.b21_proactive_outcome_paused
    "budget_paused" -> R.string.b21_proactive_outcome_budget
    "missed_beyond_grace" -> R.string.b21_proactive_outcome_missed
    "pool_not_primary" -> R.string.b21_proactive_outcome_standby
    "conflict_skipped" -> R.string.b21_proactive_outcome_conflict
    else -> R.string.b21_proactive_outcome_failed
}

@Composable
private fun DiscordToken(controller: ProactiveBotController, enabled: Boolean) {
    var token by remember { mutableStateOf("") }
    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        val saved = controller.discordTokenSaved
        if (saved != null) {
            Text(
                stringResource(if (saved) R.string.b21_proactive_token_saved else R.string.b21_proactive_token_missing),
                style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted,
            )
        }
        Input(token, R.string.b21_proactive_token, enabled, secret = true) { token = it }
        AutomationPillButton(stringResource(R.string.b21_proactive_token_save), enabled = enabled && token.isNotBlank(), onClick = {
            controller.saveDiscordToken(token) { token = "" }
        })
        if (saved == true) {
            AutomationPillButton(stringResource(R.string.b21_proactive_token_clear), destructive = true, enabled = enabled, onClick = {
                controller.saveDiscordToken(null) { token = "" }
            })
        }
    }
}

@Composable
private fun Toggle(label: Int, detail: Int, checked: Boolean, enabled: Boolean, onChange: (Boolean) -> Unit) =
    AutomationToggleRow(stringResource(label), stringResource(detail), checked, enabled, onChange)

/**
 * A text setting with its own Save. Only typed text is kept, with the value it started from: a restored field must not
 * offer an older saved value as an edit.
 */
@Composable
internal fun SavedField(saved: String, label: Int, enabled: Boolean, onSave: (String) -> Unit) {
    var edit by rememberSaveable { mutableStateOf<Pair<String, String>?>(null) }
    // Once the saved value moves on, the typed text is done with, even if the computer later goes back to the old value.
    LaunchedEffect(saved) { if (edit?.first != saved) edit = null }
    val draft = edit?.takeIf { it.first == saved }?.second ?: saved
    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Input(draft, label, enabled) { edit = saved to it }
        if (draft != saved) AutomationPillButton(stringResource(R.string.b21_bot_save), enabled = enabled, onClick = { onSave(draft) })
    }
}

@Composable
private fun Input(value: String, label: Int, enabled: Boolean, secret: Boolean = false, onChange: (String) -> Unit) = OutlinedTextField(
    value = value,
    onValueChange = onChange,
    label = { Text(stringResource(label)) },
    singleLine = true,
    enabled = enabled,
    visualTransformation = if (secret) PasswordVisualTransformation() else VisualTransformation.None,
    keyboardOptions = KeyboardOptions(
        capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false,
        keyboardType = if (secret) KeyboardType.Password else KeyboardType.Text,
    ),
    modifier = Modifier.fillMaxWidth(),
)

@Composable
private fun Line(text: String) =
    Text(text, Modifier.padding(16.dp), style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foregroundMuted)
