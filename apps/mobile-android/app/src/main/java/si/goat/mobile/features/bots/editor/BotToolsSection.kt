package si.goat.mobile.features.bots.editor

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatRosterTextInput
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.pool.BotHostStatusStore
import si.goat.mobile.features.settings.bot.AutomationPillButton

/**
 * The MCP servers and skills a bot may use (apps/web/src/settings/bot/ToolsCard.tsx). A limit stops the bot's running work, and
 * providers that cannot keep to it refuse the bot, so both are said before the person saves. A null [saved] means that this
 * phone does not know the lists.
 */
@Composable
internal fun BotToolsSection(environmentId: String?, botName: String, saved: BotTools?, tools: BotTools?, busy: Boolean, onChange: (BotTools) -> Unit) {
    val status by remember(environmentId) { BotHostStatusStore.observe(environmentId) }.collectAsStateWithLifecycle(BotHostStatusStore.current(environmentId))
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            stringResource(R.string.b25_tools_title),
            Modifier.semantics { heading() },
            style = MaterialTheme.typography.titleSmall,
            color = GoatTheme.colors.foreground,
        )
        val served = status
        if (saved == null || tools == null || served == null) return@Column Note(stringResource(R.string.b25_tools_connect, botName))
        if (!served.botTools) return@Column Note(stringResource(R.string.b25_tools_unsupported, botName))
        Note(stringResource(R.string.b25_tools_description))
        if (tools.isSameAs(saved) && saved.narrows(BotTools())) Note(stringResource(R.string.b25_tools_limited_note, botName), GoatTheme.colors.foreground)
        ToolList(tools.mcpServers, R.string.b25_tools_allow_all_mcp_servers, R.string.b25_tools_allowed_mcp_servers, busy, offersExcept = false) {
            onChange(tools.copy(mcpServers = it))
        }
        ToolList(
            tools.skills, R.string.b25_tools_allow_all_skills,
            if (tools.skills.except) R.string.b25_tools_except_skills else R.string.b25_tools_allowed_skills,
            busy, offersExcept = served.botSkillsDenylist || tools.skills.except,
        ) { onChange(tools.copy(skills = it)) }
        val problem = when {
            tools.isTooMany -> stringResource(R.string.b25_tools_too_many, BotTools.MAX_NAMES)
            tools.isTooLong -> stringResource(R.string.b25_tools_too_long, BotTools.MAX_NAME_LENGTH)
            tools.narrows(saved) -> stringResource(R.string.b25_tools_stop_warning, botName)
            else -> null
        }
        problem?.let { Note(it, GoatTheme.colors.danger, Modifier.semantics { liveRegion = LiveRegionMode.Polite }) }
    }
}

@Composable
private fun Note(text: String, color: Color = GoatTheme.colors.foregroundMuted, modifier: Modifier = Modifier) =
    Text(text, modifier, style = MaterialTheme.typography.bodySmall, color = color)

@Composable
private fun ToolList(list: BotToolList, @StringRes allLabel: Int, @StringRes namesLabel: Int, busy: Boolean, offersExcept: Boolean, onChange: (BotToolList) -> Unit) {
    // The text as typed. The names in it lose empty lines, which the person still needs to start a new one.
    var text by rememberSaveable { mutableStateOf(list.names.joinToString("\n")) }
    Row(
        Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget)
            .toggleable(value = list.all, enabled = !busy, role = Role.Switch) { onChange(list.copy(all = it)) },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(stringResource(allLabel), Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foreground)
        Switch(checked = list.all, onCheckedChange = null, enabled = !busy)
    }
    if (list.all) return
    if (offersExcept) {
        Row(Modifier.selectableGroup(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            listOf(false to R.string.b25_tools_skills_only, true to R.string.b25_tools_skills_all_but).forEach { (except, label) ->
                AutomationPillButton(
                    label = stringResource(label),
                    onClick = { onChange(list.copy(except = except)) },
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    enabled = !busy,
                    primary = list.except == except,
                    role = Role.RadioButton,
                    selectedState = list.except == except,
                )
            }
        }
    }
    Note(stringResource(namesLabel))
    GoatRosterTextInput(
        value = text,
        onValueChange = {
            text = it
            onChange(list.copy(names = BotToolList.namesIn(it)))
        },
        label = stringResource(namesLabel),
        enabled = !busy,
        modifier = Modifier.heightIn(min = 96.dp),
        placeholder = stringResource(R.string.b25_tools_placeholder),
        singleLine = false,
    )
}
