package si.goat.mobile.features.settings.bot.connectapps

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType

/** The row that opens Connect apps from the Connectors page. The Bots tab has it in its header. */
@Composable
internal fun ConnectAppsEntry(showReauthDot: Boolean, modifier: Modifier = Modifier, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val title = stringResource(R.string.connect_apps_title)
    val detail = stringResource(R.string.connect_apps_entry_detail)
    val spoken = (if (showReauthDot) stringResource(R.string.connect_apps_entry_attention) else title) + ", " + detail
    Row(
        modifier.fillMaxWidth().clip(RoundedCornerShape(GoatRadius.Card)).background(colors.card).clickable(role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) { contentDescription = spoken }.heightIn(min = 64.dp).padding(horizontal = 14.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(painterResource(R.drawable.ic_goat_plug), null, Modifier.size(22.dp), tint = colors.foreground)
        Column(Modifier.weight(1f)) {
            Text(title, style = GoatType.RowTitle, color = colors.foreground)
            Text(detail, style = GoatType.Caption, color = colors.foregroundMuted)
        }
        if (showReauthDot) Box(Modifier.size(GoatLayout.AttentionDotSize).background(colors.attention, CircleShape))
        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, null, Modifier.size(20.dp), tint = colors.foregroundMuted)
    }
}
