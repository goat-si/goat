package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.detail.CrossThreadBot
import si.goat.mobile.features.threads.detail.CrossThreadBotFace
import si.goat.mobile.features.threads.detail.CrossThreadBots

/**
 * Above the message box while the message goes to another bot (`apps/web/src/composer/ComposerBotTargetBar.tsx`). It stays
 * when that bot is gone from the roster: the computer then refuses the message, and this chat's bot never gets it instead.
 */
@Composable
internal fun GoatBotTargetBar(
    target: GoatBotComposerTarget,
    bot: CrossThreadBot?,
    onClear: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val shown = bot ?: CrossThreadBots.recorded(target.botId, target.name)
    val name = shown?.name ?: target.name
    val sendingTo = stringResource(R.string.b27_bot_target_sending_to, name)
    val clear = stringResource(R.string.b27_bot_target_clear, name)
    Surface(
        modifier = modifier.fillMaxWidth().testTag("bot-target-bar"),
        shape = RoundedCornerShape(12.dp),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
    ) {
        Row(
            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget).padding(start = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (shown != null) CrossThreadBotFace(shown, 20.dp)
            Text(
                text = sendingTo,
                style = MaterialTheme.typography.labelLarge,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite },
            )
            Box(
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .clip(CircleShape)
                    .testTag("bot-target-clear")
                    .clickable(role = Role.Button, onClick = onClear)
                    .semantics { contentDescription = clear },
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.Close,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
    }
}
