package si.goat.mobile.features.bots.tab

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.ui.Alignment
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.WifiOff
import androidx.compose.material.icons.outlined.Bolt
import androidx.compose.material3.Icon
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import si.goat.mobile.R
import androidx.compose.ui.res.stringResource
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import si.goat.mobile.designsystem.components.GoatRosterInsetCard
import si.goat.mobile.designsystem.components.GoatRosterSkeleton
import si.goat.mobile.designsystem.theme.GoatTheme

/** RN features/workspace/BotsRosterPending.tsx:109-158 and BotsTabScreen.tsx:861-873. */
@Composable
internal fun BotsPending(pinned: Int, rows: Int, more: Boolean, immediateRecovery: Boolean,
    recoveryLabel: String, onRecover: (() -> Unit)?, showRecoveryAction: Boolean = true) {
    var showRecovery by remember(immediateRecovery) { mutableStateOf(immediateRecovery) }
    LaunchedEffect(immediateRecovery) { if (!immediateRecovery) { delay(8_000); showRecovery = true } }
    Column {
        GoatRosterSkeleton(pinned, rows, more)
        Text(stringResource(R.string.bot_roster_sync), Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp)
            .semantics { liveRegion = LiveRegionMode.Polite }, color = GoatTheme.colors.foregroundMuted, fontSize = 13.sp, textAlign = TextAlign.Center)
        if (showRecovery && showRecoveryAction && onRecover != null) Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) { TextButton(onClick = onRecover) { Text(recoveryLabel) } }
    }
}

/** A connected computer that has no bots, as on iOS (BotsTabView.swift). */
@Composable
internal fun BotsEmpty(onRefresh: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(start = 20.dp, top = 36.dp, end = 20.dp), Arrangement.spacedBy(12.dp), Alignment.CenterHorizontally) {
        Text(stringResource(R.string.bot_roster_empty), color = GoatTheme.colors.foregroundMuted, fontSize = 14.sp, textAlign = TextAlign.Center)
        TextButton(onClick = onRefresh) { Text(stringResource(R.string.action_refresh)) }
    }
}

/** RN features/workspace/BotsRosterPending.tsx:81-106. */
@Composable
internal fun BotsRefreshNotice(failure: String?, onRetry: (() -> Unit)?) {
    var visible by remember(failure) { mutableStateOf(failure != null) }
    LaunchedEffect(failure) { if (failure == null) { delay(200); visible = true } }
    if (visible) Row(Modifier.fillMaxWidth().padding(horizontal = 20.dp).semantics { liveRegion = LiveRegionMode.Polite }) {
        BotsRefreshNoticeText(failure, Modifier.weight(1f))
        if (onRetry != null) TextButton(onClick = onRetry) { Text(stringResource(R.string.bot_roster_retry)) }
    }
}

/** RN features/workspace/BotsRosterPending.tsx:79. */
@Composable
internal fun BotsRefreshNoticeText(failure: String?, modifier: Modifier = Modifier) {
    Text(failure ?: stringResource(R.string.bot_roster_sync), modifier.padding(vertical = 8.dp),
        color = GoatTheme.colors.foregroundMuted)
}

/** RN features/workspace/BotsTabScreen.tsx:874-917. */
@Composable
internal fun BotsConnectionStrip(title: String, detail: String, offline: Boolean, recoveryLabel: String, onRecover: (() -> Unit)?) {
    GoatRosterInsetCard(Modifier.padding(start = 16.dp, top = 16.dp, end = 16.dp, bottom = 4.dp).semantics { liveRegion = LiveRegionMode.Polite }) {
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Icon(if (offline) Icons.Outlined.WifiOff else Icons.Outlined.Bolt, null, Modifier.size(18.dp), tint = GoatTheme.colors.foregroundMuted)
                Column(Modifier.weight(1f)) {
                    Text(title, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, color = GoatTheme.colors.foreground)
                    Text(detail, fontSize = 13.sp, lineHeight = 20.sp, color = GoatTheme.colors.foregroundMuted)
                }
            }
            if (onRecover != null) TextButton(onClick = onRecover) { Text(recoveryLabel) }
        }
    }
}
