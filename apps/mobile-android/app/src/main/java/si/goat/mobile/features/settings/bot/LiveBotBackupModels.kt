package si.goat.mobile.features.settings.bot

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.WeakHashMap
import java.util.concurrent.ConcurrentHashMap
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.features.bots.LiveBotProfile
import si.goat.mobile.features.settings.LiveSettingsSuiteParsers
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.currentBotProviderImpl
import si.goat.mobile.features.settings.ingestBotObjectImpl

/** The host's BOT_APPROVED_FALLBACKS_MAX (crates/goat2-contracts/src/limits.rs). */
internal const val BOT_BACKUP_MODELS_MAX = 4

/** What a computer last said about its bots' backup models, entry by entry as it sent them. */
private class LiveBotSettings {
    val seenProfiles = ConcurrentHashMap<String, LiveBotProfile>()
    val backups = ConcurrentHashMap<String, JSONArray>()
}

private val liveBotSettings = WeakHashMap<LiveSettingsSuiteService, LiveBotSettings>()

private fun LiveSettingsSuiteService.live(): LiveBotSettings =
    synchronized(liveBotSettings) { liveBotSettings.getOrPut(this) { LiveBotSettings() } }

/**
 * Takes the backup models and the separate memory of every bot from the live roster. A change made here counts until the
 * computer sends the bot again. A computer that relays its Hub's bots leaves both out, so it says nothing about them.
 */
internal fun LiveSettingsSuiteService.syncLiveBotSettings(envId: String) {
    if (!runtime.isDirectlyConnected(envId)) return
    val seen = live().seenProfiles
    runtime.frames.botRoster.machines.value[envId]?.profiles?.values?.forEach { profile ->
        val key = botCacheKey(envId, profile.entry.id)
        if (seen.put(key, profile) === profile) return@forEach
        keepBackupModels(key, profile.approvedFallbacks)
        cachedBotExcludeSharedMemoryByKey[key] = profile.excludeSharedMemory
    }
}

internal fun LiveSettingsSuiteService.keepBackupModels(cacheKey: String, entries: JSONArray) {
    live().backups[cacheKey] = entries
    cachedFallbacksByBot[cacheKey] = LiveSettingsSuiteParsers.parseBotFallbackEntries(entries)
}

internal fun LiveSettingsSuiteService.addBackupModelCall(
    envId: String?,
    model: String,
    provider: String,
    explicitFromProvider: String? = null,
): LiveSettingsSuiteService.PlannedHostRpc = changeBackupModels(envId) { botId, current ->
    val ownProvider = explicitFromProvider?.takeIf { it.isNotBlank() } ?: currentBotProviderImpl(envId, botId)
    fun isPicked(entry: JSONObject) = entry.provider.equals(provider, ignoreCase = true) && entry.model == model
    val picked = current.firstOrNull(::isPicked)?.optJSONObject("selection") ?: JSONObject().put("instanceId", provider).put("model", model)
    val entry = JSONObject().put("selection", picked)
    if (ownProvider.isNotBlank() && !ownProvider.equals(provider, ignoreCase = true)) {
        // Consent covers one exact selection, its options included (model_policy.rs consent_covers).
        entry.put(
            "consent",
            JSONObject().put("fromProvider", ownProvider).put("selection", JSONObject(picked.toString()))
                .put("consentedAt", LiveGoatCoreClientProjections.formatRfc3339Utc(runtime.clockMs())).put("scope", "bot_fallback"),
        )
    }
    if (current.any(::isPicked)) current.map { if (isPicked(it)) entry else it } else current + entry
}

internal fun LiveSettingsSuiteService.removeBackupModelCall(
    envId: String?,
    idOrModel: String,
): LiveSettingsSuiteService.PlannedHostRpc = changeBackupModels(envId) { _, current ->
    val exact = current.filterNot { "${it.provider}:${it.model}" == idOrModel }
    if (exact.size < current.size) exact else current.filterNot { it.model == idOrModel }
}

/** False until a connected computer sent the main bot. A change before that would do nothing and still look saved. */
internal fun LiveSettingsSuiteService.knowsBackupModels(envId: String): Boolean {
    if (!runtime.isDirectlyConnected(envId)) return true
    syncLiveBotSettings(envId)
    return live().backups[botCacheKey(envId, resolvedMainBotId(envId))] != null
}

/** [knowsBackupModels], asked again whenever the computer sends its bots. */
@Composable
internal fun rememberKnowsBackupModels(service: LiveSettingsSuiteService, envId: String): Boolean {
    val machines by service.runtime.frames.botRoster.machines.collectAsStateWithLifecycle()
    return remember(service, envId, machines) { service.knowsBackupModels(envId) }
}

/** The computer replaces the whole list, so every entry this phone did not touch goes back as it came. */
private fun LiveSettingsSuiteService.changeBackupModels(
    envId: String?,
    change: (botId: String, current: List<JSONObject>) -> List<JSONObject>,
): LiveSettingsSuiteService.PlannedHostRpc {
    envId?.let(::syncLiveBotSettings)
    val botId = resolvedMainBotId(envId)
    val key = botCacheKey(envId, botId)
    val params = JSONObject().put("botId", botId)
    val known = live().backups[key]
    // Nothing is written over a list this phone has not seen: the computer answers and the page shows what it really has.
    if (known == null && envId != null && runtime.isDirectlyConnected(envId)) return LiveSettingsSuiteService.PlannedHostRpc("update_bot", params)
    val next = JSONArray(change(botId, known.orEmptyObjects()))
    return LiveSettingsSuiteService.PlannedHostRpc("update_bot", params.put("approvedFallbacks", next)) { raw ->
        val bot = runCatching { JSONObject(raw) }.getOrNull()?.optJSONObject("bot")
        if (bot?.has("approvedFallbacks") == true) ingestBotObjectImpl(envId, bot) else keepBackupModels(key, next)
    }
}

private fun JSONArray?.orEmptyObjects(): List<JSONObject> =
    if (this == null) emptyList() else (0 until length()).mapNotNull(::optJSONObject)

private val JSONObject.provider: String get() = optJSONObject("selection")?.optString("instanceId").orEmpty()
private val JSONObject.model: String get() = optJSONObject("selection")?.optString("model").orEmpty()
