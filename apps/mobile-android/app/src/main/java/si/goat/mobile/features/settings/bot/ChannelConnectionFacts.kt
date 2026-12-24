package si.goat.mobile.features.settings.bot

import androidx.annotation.StringRes
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.SettingsChannelPlatform

/** A Slack token's permissions against what GOAT uses (slack_tools.rs SlackScopeReport). */
internal data class SlackScopeReport(
    /** False while no Slack answer named the permissions, which does not mean that none are missing. */
    val checked: Boolean,
    val missingRequired: List<String> = emptyList(),
    val missingFeature: List<String> = emptyList(),
)

/** Whether files go straight between the platform and the computer (bot_channels.rs ChannelAttachmentCapability). */
internal data class ChannelFileSupport(val inbound: Boolean, val outbound: Boolean, val note: String? = null)

@StringRes
internal fun channelAccessModeRes(mode: String?): Int = when (mode) {
    "full-access" -> R.string.b22_channels_mode_full
    "auto" -> R.string.b22_channels_mode_auto
    "auto-accept-edits" -> R.string.b22_channels_mode_edits
    "approval-required" -> R.string.b22_channels_mode_approval
    else -> R.string.b22_channels_mode_custom
}

/** Who may use the bot, with which permissions, in which channels, and whether files work (mobileBotChannels.ts:185-216). */
@Composable
internal fun ChannelConnectionFacts(connection: BotChannelConnection) {
    Fact(
        if (connection.workspaceAccess) {
            stringResource(R.string.b22_channels_access_workspace, stringResource(channelAccessModeRes(connection.workspaceMode)))
        } else {
            stringResource(R.string.b22_channels_access_linked)
        },
    )
    connection.chosenScopeIds?.let { Fact(stringResource(R.string.b22_channels_listed_only, it.size)) }
    channelFilesText(connection)?.let { Fact(it) }
    if (connection.platform == SettingsChannelPlatform.SLACK) SlackScopeNotice(connection.scopeReport)
}

@Composable
private fun channelFilesText(connection: BotChannelConnection): String? {
    val files = connection.files ?: return null
    return files.note ?: stringResource(
        when {
            files.inbound && files.outbound -> R.string.b22_channels_files_on
            files.inbound || files.outbound -> R.string.b22_channels_files_partial
            !connection.byob -> R.string.b22_channels_files_oauth
            else -> R.string.b22_channels_files_off
        },
    )
}

/** Missing Slack permissions and what to do about them (MobileSlackParts.tsx MobileSlackScopeNotice). */
@Composable
internal fun SlackScopeNotice(report: SlackScopeReport?) {
    var open by remember(report) { mutableStateOf(false) }
    if (report == null || !report.checked) {
        Fact(stringResource(R.string.b22_channels_scopes_unknown))
        return
    }
    if (report.missingRequired.isEmpty() && report.missingFeature.isEmpty()) {
        Fact(stringResource(R.string.b22_channels_scopes_complete))
        return
    }
    if (report.missingRequired.isNotEmpty()) {
        Fact(stringResource(R.string.b22_channels_scopes_required, report.missingRequired.joinToString(", ")), GoatTheme.colors.danger)
    }
    if (report.missingFeature.isNotEmpty()) {
        Fact(stringResource(R.string.b22_channels_scopes_feature))
        report.missingFeature.forEach { scope ->
            val use = slackScopeUse(scope)?.let { stringResource(it) }
            Fact(if (use == null) scope else "$scope · $use")
        }
    }
    Box(
        Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget).clickable(role = Role.Button) { open = !open },
        contentAlignment = Alignment.CenterStart,
    ) {
        Text(stringResource(R.string.b22_channels_scopes_fix), style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foreground)
    }
    if (open) Fact(stringResource(R.string.b22_channels_scopes_fix_detail))
}

@StringRes
private fun slackScopeUse(scope: String): Int? = when (scope) {
    "users:read" -> R.string.b22_channels_scope_people
    "im:write" -> R.string.b22_channels_scope_dm
    "channels:join" -> R.string.b22_channels_scope_read
    "chat:write.public" -> R.string.b22_channels_scope_post
    "mpim:read", "mpim:history" -> R.string.b22_channels_scope_group_dm
    "team:read" -> R.string.b22_channels_scope_workspace
    else -> null
}

@Composable
private fun Fact(text: String, color: Color = GoatTheme.colors.foregroundMuted) =
    Text(text, style = MaterialTheme.typography.bodyMedium, color = color)
