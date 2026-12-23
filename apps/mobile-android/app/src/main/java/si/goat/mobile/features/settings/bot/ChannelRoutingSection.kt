package si.goat.mobile.features.settings.bot

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.Locale
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.AttachedLiveSettings
import si.goat.mobile.features.settings.SettingsChannelPlatform

/** A Slack channel or group. People have other IDs and no channel. */
internal val SLACK_CHANNEL_ID = Regex("^[CG][A-Z0-9]{8,31}$")

private const val MAX_SUGGESTIONS = 8

private fun ChannelScopeOption.matches(query: String): Boolean {
    val wanted = query.trim().removePrefix("#")
    return name.contains(wanted, ignoreCase = true) || id.equals(wanted, ignoreCase = true)
}

private fun BotChannelConnection.scopeIdOf(typed: String): String =
    typed.trim().let { if (platform == SettingsChannelPlatform.SLACK) it.uppercase(Locale.US) else it }

private fun BotChannelConnection.takesScopeId(id: String): Boolean = platform != SettingsChannelPlatform.SLACK || SLACK_CHANNEL_ID.matches(id)

/** Which channels a connection listens to, and which bot answers where (apps/web/src/settings/ChannelCommonParts.tsx). */
@Composable
internal fun ChannelRoutingSection(connection: BotChannelConnection, controller: BotChannelsController, enabled: Boolean) {
    ListenScopeSection(connection, controller, enabled)
    BindingsSection(connection, controller, enabled)
}

/** The bots of the computer whose Channels page this is, main bot first. Empty until the roster arrived. */
@Composable
private fun rememberChannelBots(environmentId: String): List<Pair<String, String>> {
    val machines = AttachedLiveSettings.service?.runtime?.frames?.botRoster?.machines ?: return emptyList()
    val all by machines.collectAsStateWithLifecycle()
    return remember(all, environmentId) {
        all[environmentId]?.profiles?.values.orEmpty().map { it.entry }.sortedByDescending { it.isMain }.map { it.id to it.name }
    }
}

@Composable
private fun ListenScopeSection(connection: BotChannelConnection, controller: BotChannelsController, enabled: Boolean) {
    val saved = connection.chosenScopeIds
    var open by remember(connection.connectionId) { mutableStateOf(false) }
    var listed by remember(connection.connectionId, saved) { mutableStateOf(saved != null) }
    var ids by remember(connection.connectionId, connection.keptScopeIds) { mutableStateOf(connection.keptScopeIds) }
    val telegram = connection.platform == SettingsChannelPlatform.TELEGRAM
    ChannelDisclosure(stringResource(if (telegram) R.string.b25_channels_chat_scope else R.string.b25_channels_scope), open) { open = !open }
    if (!open) return
    LaunchedEffect(connection.connectionId) { controller.loadScopes(connection) }
    val options = controller.scopes[connection.connectionId].orEmpty()
    Row(Modifier.selectableGroup(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        listOf(
            false to if (telegram) R.string.b25_channels_scope_all_chats else R.string.b25_channels_scope_all,
            true to if (telegram) R.string.b25_channels_scope_listed_chats else R.string.b25_channels_scope_listed,
        ).forEach { (value, label) ->
            AutomationPillButton(
                stringResource(label), primary = listed == value, enabled = enabled, role = Role.RadioButton, selectedState = listed == value,
                onClick = { listed = value },
            )
        }
    }
    if (listed) {
        if (ids.isEmpty()) ChannelMuted(stringResource(R.string.b25_channels_scope_empty))
        ids.forEach { id ->
            val name = options.firstOrNull { it.id == id }?.name ?: id
            ChannelLabelledAction(name, stringResource(R.string.b21_channels_remove), stringResource(R.string.b21_channels_remove_a11y, name), enabled) { ids = ids - id }
        }
        var typed by remember(connection.connectionId) { mutableStateOf("") }
        ScopeField(typed, options.filter { it.id !in ids }, controller.scopes[connection.connectionId] != null, enabled, { typed = it }) {
            ids = ids + it.id
            typed = ""
        }
        AutomationPillButton(
            stringResource(R.string.b21_channels_add), enabled = enabled && typed.isNotBlank(),
            onClick = {
                val id = connection.scopeIdOf(typed)
                if (connection.takesScopeId(id)) {
                    ids = (ids + id).distinct()
                    typed = ""
                } else controller.warn(connection.connectionId, R.string.b21_channels_tools_history_invalid)
            },
        )
    }
    val next = ids.takeIf { listed }
    AutomationPillButton(
        stringResource(R.string.b25_channels_routing_save), primary = true, enabled = enabled && next != saved,
        onClick = { controller.saveListenScope(connection, next) },
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun BindingsSection(connection: BotChannelConnection, controller: BotChannelsController, enabled: Boolean) {
    var open by remember(connection.connectionId) { mutableStateOf(false) }
    var typed by remember(connection.connectionId) { mutableStateOf("") }
    var picked by remember(connection.connectionId) { mutableStateOf<ChannelScopeOption?>(null) }
    var botId by remember(connection.connectionId) { mutableStateOf("") }
    ChannelDisclosure(stringResource(R.string.b21_channels_bindings, connection.bindings.size), open) { open = !open }
    if (!open) return
    LaunchedEffect(connection.connectionId) { controller.loadScopes(connection) }
    val options = controller.scopes[connection.connectionId]
    val bots = rememberChannelBots(controller.environmentId)
    ChannelMuted(stringResource(R.string.b21_channels_bindings_detail))
    connection.bindings.forEach { binding ->
        val channel = binding.label ?: options?.firstOrNull { it.id == binding.scopeId }?.name ?: binding.scopeId
        val text = "$channel → ${bots.firstOrNull { it.first == binding.botId }?.second ?: binding.botId}"
        ChannelLabelledAction(text, stringResource(R.string.b21_channels_remove), stringResource(R.string.b21_channels_remove_a11y, text), enabled) {
            controller.saveBindings(connection, connection.bindings - binding)
        }
    }
    val free = if (picked != null) emptyList() else options.orEmpty().filter { option -> connection.bindings.none { it.scopeId == option.id } }
    ScopeField(typed, free, options != null, enabled, {
        typed = it
        picked = null
    }) {
        picked = it
        typed = it.name
    }
    if (bots.isEmpty()) {
        ChannelField(botId, R.string.b21_channels_bot_id, enabled) { botId = it }
    } else {
        ChannelMuted(stringResource(R.string.b25_channels_bot))
        FlowRow(Modifier.selectableGroup(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            bots.forEach { (id, name) ->
                AutomationPillButton(name, primary = botId == id, enabled = enabled, role = Role.RadioButton, selectedState = botId == id, onClick = { botId = id })
            }
        }
    }
    AutomationPillButton(
        stringResource(R.string.b21_channels_binding_add), enabled = enabled,
        onClick = {
            val target = picked?.id ?: connection.scopeIdOf(typed)
            when {
                target.isEmpty() || botId.isBlank() -> controller.warn(connection.connectionId, R.string.b21_channels_binding_missing)
                picked == null && !connection.takesScopeId(target) ->
                    controller.warn(connection.connectionId, R.string.b21_channels_tools_history_invalid)
                connection.bindings.any { it.scopeId == target } -> controller.warn(connection.connectionId, R.string.b21_channels_binding_duplicate)
                else -> controller.saveBindings(connection, connection.bindings + ChannelBotBinding(target, botId.trim(), picked?.name)) {
                    typed = ""
                    picked = null
                    botId = ""
                }
            }
        },
    )
}

/** Finds a channel by name. What is typed also counts as an ID, because a computer cannot always list its channels. */
@Composable
private fun ScopeField(
    typed: String,
    options: List<ChannelScopeOption>,
    loaded: Boolean,
    enabled: Boolean,
    onType: (String) -> Unit,
    onPick: (ChannelScopeOption) -> Unit,
) {
    ChannelField(typed, R.string.b25_channels_find, enabled, onChange = onType)
    if (!loaded) ChannelMuted(stringResource(R.string.b25_channels_finding))
    val found = options.filter { it.matches(typed) }
    found.take(MAX_SUGGESTIONS).forEach { option ->
        Row(
            Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget).clickable(enabled = enabled, role = Role.Button) { onPick(option) },
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(option.name, style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foreground)
        }
    }
    if (found.size > MAX_SUGGESTIONS) ChannelMuted(stringResource(R.string.b25_channels_more, found.size - MAX_SUGGESTIONS))
}
