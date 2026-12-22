package si.goat.mobile.features.devtools.terminal

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.icon

/** iOS TerminalView.swift: the terminal is coming back, and how much typing waits for it. */
@Composable
internal fun TerminalReconnectPill(heldInputs: Int, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    Surface(
        shape = CircleShape,
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.semantics { liveRegion = LiveRegionMode.Polite },
    ) {
        Text(
            text = if (heldInputs > 0) {
                stringResource(R.string.b22_terminal_reconnecting_queued, heldInputs)
            } else {
                stringResource(R.string.threads_status_reconnecting)
            },
            style = GoatTokens.TabularNumericStyle,
            color = colors.foreground,
            maxLines = 1,
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
        )
    }
}

/** Stands where the keys are when this phone may only watch. */
@Composable
internal fun TerminalReadOnlyBar(modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    Column(modifier = modifier.fillMaxWidth()) {
        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.border)
        Row(
            modifier = Modifier.fillMaxWidth().background(colors.screen).padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(Icons.Outlined.Lock, contentDescription = null, tint = colors.icon, modifier = Modifier.size(18.dp))
            Text(stringResource(R.string.b22_terminal_read_only), style = GoatType.Caption, color = colors.foregroundMuted)
        }
    }
}
