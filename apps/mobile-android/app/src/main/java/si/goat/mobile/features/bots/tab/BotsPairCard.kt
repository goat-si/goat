package si.goat.mobile.features.bots.tab

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.QrCodeScanner
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import si.goat.mobile.R
import androidx.compose.ui.res.stringResource
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.components.GoatRosterInsetCard
import si.goat.mobile.designsystem.components.GoatRosterIconWell
import si.goat.mobile.designsystem.theme.GoatTheme

/** RN features/workspace/BotsTabScreen.tsx:919-948. */
@Composable
internal fun BotsPairCard(onOpenPairing: (() -> Unit)?, modifier: Modifier = Modifier) {
    val scanDescription = stringResource(R.string.bot_roster_scan_a11y)
    GoatRosterInsetCard(modifier) {
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                GoatRosterIconWell { Icon(Icons.Outlined.QrCodeScanner, null, tint = GoatTheme.colors.foreground) }
                Column {
                    Text(stringResource(R.string.bot_roster_pair_title), fontSize = 16.sp, fontWeight = FontWeight.SemiBold, color = GoatTheme.colors.foreground)
                    Text(stringResource(R.string.bot_roster_pair_subtitle), fontSize = 12.sp, color = GoatTheme.colors.foregroundMuted)
                }
            }
            Text(stringResource(R.string.bot_roster_pair_detail), fontSize = 14.sp, lineHeight = 20.sp, color = GoatTheme.colors.foregroundMuted)
            if (onOpenPairing != null) Button(onClick = onOpenPairing, modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp).semantics { contentDescription = scanDescription }) {
                Icon(Icons.Outlined.QrCodeScanner, null, modifier = Modifier.padding(end = 8.dp))
                Text(stringResource(R.string.bot_roster_scan))
            }
        }
    }
}
