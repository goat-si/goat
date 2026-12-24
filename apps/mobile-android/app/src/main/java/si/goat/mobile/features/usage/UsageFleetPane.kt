package si.goat.mobile.features.usage

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.Computer
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.PlayCircleOutline
import androidx.compose.material.icons.rounded.RadioButtonUnchecked
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.sin
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.CopyTranslator
import si.goat.mobile.designsystem.l10n.appCopy

private const val MAX_ORBIT_NODES = 8

@Composable
fun UsageFleetPane(
    state: UsageScreenUiState,
    onSelectPeerTokens: (nodeId: String, name: String) -> Unit,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)? = null,
    onOpenConnections: (() -> Unit)? = null,
    onOpenScanQr: ((environmentId: String) -> Unit)? = null,
    onNewThread: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val fleet = state.snapshot?.fleetOverview ?: UsageFleetOverview()
    val peers = state.snapshot?.peers.orEmpty()
    val fontScale = LocalDensity.current.fontScale
    var selectedMachineId by rememberSaveable { mutableStateOf<String?>(null) }

    val selectedMachine = fleet.machines.firstOrNull { it.id == selectedMachineId }
    val listedMachines = if (selectedMachine == null) fleet.machines else listOf(selectedMachine)
    val busyMachines = listedMachines.filter { it.isBusy }
    val quietMachines = listedMachines.filter { !it.isBusy }
    val cloudByProvider = if (selectedMachine == null) fleet.cloudRuns.groupBy { it.providerLabel } else emptyMap()

    LazyColumn(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        if (peers.isNotEmpty()) {
            item(key = "fleet-peer-shortcuts") { PeerTokenShortcutsCard(peers, onSelectPeerTokens) }
        }
        item(key = "fleet-summary") { FleetSummaryCard(fleet, stackVertically = fontScale >= 1.5f) }
        if (fleet.machines.isNotEmpty() && fontScale < 1.5f) {
            item(key = "fleet-orbital-graph") {
                UsageFleetGraph(fleet.machines, selectedMachine?.id) { id ->
                    selectedMachineId = if (selectedMachineId == id) null else id
                }
            }
        }
        if (selectedMachine != null) {
            item(key = "fleet-filter-bar") {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = tr("Showing ${selectedMachine.label}"),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    TextButton(
                        onClick = { selectedMachineId = null },
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(stringResource(R.string.a8_media_show_all), style = MaterialTheme.typography.labelLarge, color = colors.link)
                    }
                }
            }
        }
        items(items = fleet.hubNotices, key = { "hub-notice-${it.environmentId}" }) { notice ->
            HubNoticeCard(notice, onOpenScanQr)
        }
        if (fleet.machineCount == 0 || (selectedMachine == null && busyMachines.isEmpty() && fleet.answeringCount == 0)) {
            item(key = "fleet-empty-disconnected") {
                FleetEmptyCard(
                    title = tr("No machine connected"),
                    detail = tr("Fleet lists the threads running on the machines this phone is connected to. Check your network, or reconnect in Connections."),
                    actionLabel = tr("Open Connections"),
                    onAction = onOpenConnections,
                )
            }
        } else if (selectedMachine == null && busyMachines.isEmpty() && fleet.cloudRuns.isEmpty()) {
            item(key = "fleet-empty-idle") {
                val count = fleet.answeringCount
                val noun = if (count == 1) "machine" else "machines"
                FleetEmptyCard(
                    title = tr("Nothing running"),
                    detail = tr("No thread is running on your $count $noun."),
                    actionLabel = stringResource(R.string.action_new_thread),
                    onAction = onNewThread,
                )
            }
        }
        items(items = busyMachines, key = { "busy-${it.id}" }) { machine ->
            BusyMachineSection(machine, fleetLimitLine(state.snapshot?.remainingLimitsOn(machine).orEmpty()), onOpenThread)
        }
        cloudByProvider.entries.forEach { (providerLabel, runs) ->
            item(key = "cloud-$providerLabel") { CloudRunsSection(providerLabel, runs, onOpenThread) }
        }
        if (quietMachines.isNotEmpty()) {
            item(key = "fleet-quiet-machines") {
                val title = when {
                    selectedMachine != null -> if (selectedMachine.answering) "Nothing running" else stringResource(R.string.threads_status_not_connected)
                    busyMachines.isEmpty() -> stringResource(R.string.fleet_machines)
                    else -> tr("Other machines")
                }
                QuietMachinesSection(title, quietMachines, { state.snapshot?.remainingLimitsOn(it).orEmpty() }, onOpenConnections)
            }
        }
    }
}

@Composable
private fun PeerTokenShortcutsCard(
    peers: List<UsagePeerMachine>,
    onSelectPeerTokens: (nodeId: String, name: String) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    UsageInsetCard {
        peers.forEachIndexed { index, peer ->
            if (index > 0) HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Button) { onSelectPeerTokens(peer.nodeId, peer.name) }
                    .padding(horizontal = 16.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = peer.name,
                    style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = if (peer.online) tr("Tokens & cost") else stringResource(R.string.common_offline),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
                Icon(Icons.Rounded.ChevronRight, contentDescription = null, tint = colors.foregroundTertiary, modifier = Modifier.size(18.dp))
            }
        }
    }
}

@Composable
private fun FleetSummaryCard(fleet: UsageFleetOverview, stackVertically: Boolean) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val stats = listOf(
        tr("Running") to fleet.runningTotal,
        tr("Need you") to fleet.attentionTotal,
        stringResource(R.string.fleet_machines) to fleet.machineCount,
    )
    val footnotes = buildList {
        if (fleet.disconnectedCount > 0) add(tr("${fleet.disconnectedCount} not connected"))
        if (fleet.sshLaunchCount > 0) {
            add(tr("${fleet.sshLaunchCount} ${if (fleet.sshLaunchCount == 1) "launch" else "launches"} on SSH hosts as last reported"))
        }
        if (fleet.checkingRemoteHosts) add(tr("Checking SSH hosts and cloud machines…"))
    }
    val valueStyle = MaterialTheme.typography.headlineSmall.copy(fontFeatureSettings = GoatTokens.TabularFontFeature)

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        UsageInsetCard {
            if (stackVertically) {
                stats.forEachIndexed { index, (label, value) ->
                    if (index > 0) HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(label, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                        Text(UsageFormatting.formatCount(value), style = valueStyle, color = colors.foreground)
                    }
                }
            } else {
                Row(modifier = Modifier.fillMaxWidth().padding(16.dp), horizontalArrangement = Arrangement.SpaceBetween) {
                    for ((label, value) in stats) {
                        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(label, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                            Text(UsageFormatting.formatCount(value), style = valueStyle, color = colors.foreground)
                        }
                    }
                }
            }
        }
        if (footnotes.isNotEmpty()) {
            Text(footnotes.joinToString(" · "), style = MaterialTheme.typography.bodySmall.tabular(), color = colors.foregroundMuted, modifier = Modifier.padding(horizontal = 4.dp))
        }
    }
}

@Composable
private fun UsageFleetGraph(
    machines: List<UsageFleetMachine>,
    selectedMachineId: String?,
    onToggleMachine: (String) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val visible = machines.take(MAX_ORBIT_NODES)

    UsageInsetCard {
        BoxWithConstraints(modifier = Modifier.fillMaxWidth().padding(12.dp).height(220.dp)) {
            val cxDp = maxWidth / 2f
            val cyDp = maxHeight / 2f
            val rxDp = (maxWidth * 0.34f).coerceAtMost(124.dp)
            val ryDp = (maxHeight * 0.34f).coerceAtMost(72.dp)
            val nodes = visible.mapIndexed { index, machine ->
                val angle = -PI / 2.0 + (2.0 * PI * index / visible.size.coerceAtLeast(1))
                Triple(machine, cxDp + (rxDp * cos(angle).toFloat()), cyDp + (ryDp * sin(angle).toFloat()))
            }

            Canvas(modifier = Modifier.fillMaxSize()) {
                val cx = size.width / 2f
                val cy = size.height / 2f
                val innerRx = rxDp.toPx()
                val innerRy = ryDp.toPx()
                val outerRx = (innerRx * 1.24f).coerceAtMost(size.width / 2f - 8f)
                val outerRy = (innerRy * 1.24f).coerceAtMost(size.height / 2f - 8f)
                drawOval(colors.border, Offset(cx - innerRx, cy - innerRy), Size(innerRx * 2f, innerRy * 2f), style = Stroke(1.dp.toPx(), pathEffect = PathEffect.dashPathEffect(floatArrayOf(4f, 12f))))
                drawOval(colors.border.copy(alpha = 0.6f), Offset(cx - outerRx, cy - outerRy), Size(outerRx * 2f, outerRy * 2f), style = Stroke(1.dp.toPx(), pathEffect = PathEffect.dashPathEffect(floatArrayOf(2f, 16f))))
                for ((machine, xDp, yDp) in nodes) {
                    val tone = machineToneColor(machine, colors)
                    val active = machine.attentionCount > 0 || machine.runningCount > 0
                    val dash = if (!machine.answering) PathEffect.dashPathEffect(floatArrayOf(3f, 8f)) else null
                    drawLine(if (active) tone.copy(alpha = 0.65f) else colors.border, Offset(cx, cy), Offset(xDp.toPx(), yDp.toPx()), strokeWidth = if (active) 1.6.dp.toPx() else 1.2.dp.toPx(), pathEffect = dash)
                }
            }

            Text("GOAT", style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.Bold), color = colors.foreground, modifier = Modifier.align(Alignment.Center))

            for ((machine, xDp, yDp) in nodes) {
                val isSelected = machine.id == selectedMachineId
                val tone = machineToneColor(machine, colors)
                Box(
                    contentAlignment = Alignment.Center,
                    modifier = Modifier
                        .offset(x = xDp - 24.dp, y = yDp - 24.dp)
                        .size(GoatTokens.MinTouchTarget)
                        .semantics {
                            selected = isSelected
                            contentDescription = "${machine.label}, ${fleetMachineWorkSummary(machine, tr)}"
                        }
                        .clickable(role = Role.Button) { onToggleMachine(machine.id) },
                ) {
                    Box(
                        contentAlignment = Alignment.Center,
                        modifier = Modifier.size(34.dp).clip(CircleShape).background(colors.card).border(if (isSelected) 2.5.dp else 1.5.dp, tone, CircleShape),
                    ) {
                        Icon(Icons.Rounded.Computer, contentDescription = null, tint = if (machine.answering) colors.foreground else colors.foregroundMuted, modifier = Modifier.size(16.dp))
                    }
                }
                val placeLabelAbove = yDp < cyDp - 16.dp
                Text(
                    text = machine.label,
                    style = MaterialTheme.typography.bodySmall.copy(fontWeight = if (isSelected) FontWeight.Bold else FontWeight.Normal),
                    color = if (isSelected) colors.foreground else colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    textAlign = TextAlign.Center,
                    modifier = Modifier
                        .offset(
                            x = xDp - 54.dp,
                            y = if (placeLabelAbove) yDp - 36.dp else yDp + 20.dp,
                        )
                        .width(108.dp)
                        .background(colors.card.copy(alpha = 0.85f), RoundedCornerShape(4.dp)),
                )
            }
        }
    }
}

@Composable
private fun HubNoticeCard(
    notice: UsageHubAccessNotice,
    onOpenScanQr: ((environmentId: String) -> Unit)?,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    UsageInsetCard {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(notice.environmentLabel, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            Text(tr.message(notice.message), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            if (onOpenScanQr != null) {
                Button(
                    onClick = { onOpenScanQr(notice.environmentId) },
                    colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(tr("Scan new QR"), style = MaterialTheme.typography.labelLarge)
                }
            }
        }
    }
}

@Composable
private fun FleetEmptyCard(
    title: String,
    detail: String,
    actionLabel: String,
    onAction: (() -> Unit)?,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    UsageInsetCard {
        Column(
            modifier = Modifier.fillMaxWidth().padding(20.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(tr(title), style = MaterialTheme.typography.titleMedium, color = colors.foreground, textAlign = TextAlign.Center)
            Text(tr.message(detail), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted, textAlign = TextAlign.Center)
            if (onAction != null) {
                Button(
                    onClick = onAction,
                    colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(tr(actionLabel), style = MaterialTheme.typography.labelLarge)
                }
            }
        }
    }
}

@Composable
private fun BusyMachineSection(
    machine: UsageFleetMachine,
    limitLine: String?,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        UsageSectionHeader(
            title = machine.label,
            trailing = {
                Text(fleetMachineWorkSummary(machine, tr), style = MaterialTheme.typography.bodySmall.tabular(), color = colors.foregroundMuted)
            },
        )
        UsageInsetCard {
            machine.threads.forEachIndexed { index, thread ->
                if (index > 0) HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                FleetThreadRow(thread, onOpenThread)
            }
            if (machine.notLoadedCount > 0) {
                if (machine.threads.isNotEmpty()) HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                Text(
                    stringResource(R.string.b22_fleet_not_loaded, UsageFormatting.formatCount(machine.notLoadedCount)),
                    style = MaterialTheme.typography.bodySmall.tabular(),
                    color = colors.foregroundMuted,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                )
            }
        }
        limitLine?.let {
            Text(it, style = MaterialTheme.typography.bodySmall.tabular(), color = colors.foregroundMuted, modifier = Modifier.padding(horizontal = 4.dp))
        }
        machine.subtitle?.takeIf { it.isNotBlank() }?.let {
            Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, modifier = Modifier.padding(horizontal = 4.dp))
        }
    }
}

@Composable
private fun FleetThreadRow(
    thread: UsageFleetThread,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val meta = buildList {
        add(tr.phrase(thread.state.label))
        if (thread.agentLabel.isNotBlank()) add(thread.agentLabel)
        if (thread.subagentCount > 0) {
            add(tr("${thread.subagentCount} ${if (thread.subagentCount == 1) "subagent" else "subagents"}"))
        }
    }.joinToString(" · ")
    val envId = thread.environmentId
    val (icon, tint) = when (thread.state) {
        UsageFleetThreadState.RUNNING -> Icons.Rounded.PlayCircleOutline to colors.focus
        UsageFleetThreadState.ATTENTION -> Icons.Rounded.ErrorOutline to colors.warning
        UsageFleetThreadState.REPORTED -> Icons.Rounded.RadioButtonUnchecked to colors.foregroundMuted
    }
    FleetListRow(
        leading = { Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(18.dp)) },
        title = thread.title,
        meta = meta,
        onClick = if (envId != null && onOpenThread != null) ({ onOpenThread(envId, thread.threadId) }) else null,
    )
}

@Composable
private fun CloudRunsSection(
    providerLabel: String,
    runs: List<UsageFleetCloudRun>,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val running = runs.count { it.isRunning }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        UsageSectionHeader(
            title = providerLabel,
            trailing = {
                Text(
                    text = if (running > 0) tr("$running running") else tr("Idle"),
                    style = MaterialTheme.typography.bodySmall.tabular(),
                    color = colors.foregroundMuted,
                )
            },
        )
        UsageInsetCard {
            runs.forEachIndexed { index, run ->
                if (index > 0) HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                val envId = run.environmentId
                val threadId = run.threadId
                val meta = listOf(tr.phrase(run.statusLabel), run.holderLabel, tr("Started by ${run.launcherLabel}"))
                    .filter { it.isNotBlank() }
                    .joinToString(" · ")
                FleetListRow(
                    leading = {
                        Icon(
                            imageVector = if (run.isRunning) Icons.Rounded.PlayCircleOutline else Icons.Rounded.RadioButtonUnchecked,
                            contentDescription = null,
                            tint = if (run.isRunning) colors.focus else colors.foregroundMuted,
                            modifier = Modifier.size(18.dp),
                        )
                    },
                    title = run.title,
                    meta = meta,
                    onClick = if (envId != null && threadId != null && onOpenThread != null) {
                        { onOpenThread(envId, threadId) }
                    } else {
                        null
                    },
                )
            }
        }
    }
}

@Composable
private fun QuietMachinesSection(
    title: String,
    machines: List<UsageFleetMachine>,
    limitsOn: (UsageFleetMachine) -> List<Pair<UsageProviderKind, Int>>,
    onOpenConnections: (() -> Unit)?,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        UsageSectionHeader(title = title)
        UsageInsetCard {
            machines.forEachIndexed { index, machine ->
                if (index > 0) HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                val limitLine = fleetLimitLine(limitsOn(machine))
                val meta = buildList {
                    add(if (machine.answering) tr("Idle") else machine.connectionLabel.ifBlank { tr("Not connected") })
                    machine.subtitle?.takeIf { it.isNotBlank() }?.let(::add)
                    limitLine?.let(::add)
                    machine.idleBillingOwner?.takeIf { it.isNotBlank() }?.let {
                        add(tr("Billing while idle · stop it from $it"))
                    }
                }.joinToString(" · ")
                FleetListRow(
                    leading = { UsageColorDot(if (machine.answering) colors.statusOnline else colors.foregroundTertiary) },
                    title = machine.label,
                    meta = meta,
                    onClick = if (!machine.answering && onOpenConnections != null) onOpenConnections else null,
                )
            }
        }
    }
}

@Composable
private fun FleetListRow(
    leading: @Composable () -> Unit,
    title: String,
    meta: String,
    onClick: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .then(if (onClick != null) Modifier.clickable(role = Role.Button, onClick = onClick) else Modifier)
            .padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        leading()
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyMedium, color = colors.foreground, maxLines = 2, overflow = TextOverflow.Ellipsis)
            Text(meta, style = MaterialTheme.typography.bodySmall.tabular(), color = colors.foregroundMuted, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        if (onClick != null) {
            Icon(Icons.Rounded.ChevronRight, contentDescription = null, tint = colors.foregroundTertiary, modifier = Modifier.size(18.dp))
        }
    }
}

private fun machineToneColor(machine: UsageFleetMachine, colors: GoatColorTokens): Color = when {
    machine.attentionCount > 0 -> colors.warning
    machine.runningCount > 0 -> colors.focus
    machine.answering -> colors.foregroundMuted
    else -> colors.foregroundTertiary
}

private fun fleetMachineWorkSummary(machine: UsageFleetMachine, tr: CopyTranslator): String {
    val parts = buildList {
        if (machine.runningCount > 0) add(tr("${machine.runningCount} running"))
        if (machine.attentionCount > 0) add(tr("${machine.attentionCount} need you"))
    }
    return if (parts.isNotEmpty()) parts.joinToString(" · ") else tr(if (machine.answering) "Idle" else "Not connected")
}
