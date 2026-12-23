package si.goat.mobile.features.settings.bot

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.LiveBotProfile
import si.goat.mobile.features.bots.pool.BotHostStatusStore
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.saveCachePolicyImpl

private const val WINDOW = "keepwarmWindowMinutes"
private const val COMPACTS = "expiryCompactionEnabled"

/** The choices of the Web card (apps/web/src/settings/bot/FastRepliesCacheCard.tsx CACHE_WINDOWS). */
private val WINDOWS = listOf(
    0 to R.string.b25_cache_off,
    180 to R.string.b25_cache_3h,
    360 to R.string.b25_cache_6h,
    720 to R.string.b25_cache_12h,
    1440 to R.string.b25_cache_24h,
)

/**
 * The main bot when its computer keeps prompt caches warm, else null. A computer that relays its Hub's bots leaves the setting
 * out, so it is offered only on a direct connection.
 */
@Composable
internal fun rememberCacheWarmthBot(service: LiveSettingsSuiteService?, environmentId: String?): LiveBotProfile? {
    if (service == null || environmentId == null) return null
    val status by remember(environmentId) { BotHostStatusStore.observe(environmentId) }.collectAsStateWithLifecycle(BotHostStatusStore.current(environmentId))
    val machines by service.runtime.frames.botRoster.machines.collectAsStateWithLifecycle()
    if (status?.botCacheKeepwarm != true || !service.runtime.isDirectlyConnected(environmentId)) return null
    return machines[environmentId]?.profiles?.values?.firstOrNull { it.entry.isMain }
}

/** How long the bot's 1-hour prompt cache is kept warm, and whether a large quiet chat is compacted before it expires. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun BotCacheWarmthSection(service: LiveSettingsSuiteService, environmentId: String, bot: LiveBotProfile, enabled: Boolean) {
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    // A saved change counts until the computer sends the bot again.
    var policy by remember(bot) { mutableStateOf(bot.cachePolicy ?: JSONObject()) }
    val window = policy.optInt(WINDOW, 0)
    val compacts = policy.optBoolean(COMPACTS, false)

    fun save(change: JSONObject.() -> Unit) {
        val next = JSONObject(policy.toString()).put(COMPACTS, compacts).apply(change)
        busy = true
        error = null
        scope.launch {
            try {
                when (val saved = service.saveCachePolicyImpl(environmentId, next)) {
                    is M4CResult.Success -> policy = next
                    is M4CResult.Failure -> error = saved.error.message
                }
            } finally {
                busy = false
            }
        }
    }

    AutomationInsetSection(title = stringResource(R.string.b25_cache_title)) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(stringResource(R.string.b25_cache_window), style = MaterialTheme.typography.bodyLarge, color = GoatTheme.colors.foreground)
            Text(stringResource(R.string.b25_cache_window_description), style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted)
            FlowRow(Modifier.selectableGroup(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                WINDOWS.forEach { (minutes, label) ->
                    AutomationPillButton(
                        stringResource(label),
                        onClick = { if (window != minutes) save { if (minutes == 0) remove(WINDOW) else put(WINDOW, minutes) } },
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                        primary = window == minutes, enabled = enabled && !busy, role = Role.RadioButton, selectedState = window == minutes,
                    )
                }
            }
            // Another client may have picked a time that is not among the choices.
            if (WINDOWS.none { it.first == window }) {
                Text(stringResource(R.string.b25_cache_minutes, window), style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted)
            }
            error?.let {
                Text(
                    it, Modifier.semantics { liveRegion = LiveRegionMode.Assertive },
                    style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.danger,
                )
            }
        }
        HorizontalDivider(color = GoatTheme.colors.divider)
        AutomationToggleRow(
            stringResource(R.string.b25_cache_compact), stringResource(R.string.b25_cache_compact_description), compacts, enabled && !busy,
        ) { on -> save { put(COMPACTS, on) } }
    }
}
