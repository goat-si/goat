package si.goat.mobile.features.usage

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Recessed concentric full-capsule segmented control matching RN SettingsUsage--default.png
 * (`999.dp` capsule track with `1.dp` border, raised neutral inner pill).
 */
@Composable
fun <T> UsageSegmentedControl(
    options: List<T>,
    selected: T,
    labelOf: (T) -> String,
    onSelect: (T) -> Unit,
    modifier: Modifier = Modifier,
    accessibilityLabelOf: (T) -> String = labelOf,
    compact: Boolean = false,
) {
    val tr = appCopy()
    if (options.isEmpty()) return
    val colors = GoatTheme.colors
    val capsuleShape = RoundedCornerShape(999.dp)
    val minHeight = if (compact) 36.dp else 44.dp
    val baseStyle = if (compact) MaterialTheme.typography.labelMedium else MaterialTheme.typography.labelLarge
    val trackColor = if (colors.isDark) colors.screen else colors.groupedCard
    val activeFill = if (colors.isDark) colors.groupedCard else colors.card

    Surface(
        shape = capsuleShape,
        color = trackColor,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.heightIn(min = minHeight),
    ) {
        Row(
            modifier = Modifier
                .padding(3.dp)
                .selectableGroup(),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            for (option in options) {
                val isSelected = option == selected
                Surface(
                    shape = capsuleShape,
                    color = if (isSelected) activeFill else Color.Transparent,
                    border = if (isSelected) BorderStroke(0.5.dp, colors.border) else null,
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = minHeight - 6.dp)
                        .semantics { contentDescription = tr.phrase(accessibilityLabelOf(option)) }
                        .selectable(selected = isSelected, role = Role.Tab, onClick = { onSelect(option) }),
                ) {
                    Box(
                        modifier = Modifier.padding(
                            horizontal = if (compact) 6.dp else 12.dp,
                            vertical = if (compact) 5.dp else 8.dp,
                        ),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = tr.phrase(labelOf(option)),
                            style = baseStyle.copy(
                                fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium,
                                fontFeatureSettings = GoatTokens.TabularFontFeature,
                            ),
                            color = if (isSelected) colors.foreground else colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
        }
    }
}

/** Flat recessed card resting on `colors.screen` with a single hairline border. */
@Composable
fun UsageInsetCard(
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(content = content)
    }
}

/** Semantic heading row above a Usage card section. */
@Composable
fun UsageSectionHeader(
    title: String,
    modifier: Modifier = Modifier,
    trailing: (@Composable () -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier.fillMaxWidth().padding(horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(
            text = title,
            style = MaterialTheme.typography.titleMedium,
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f).semantics { heading() },
        )
        trailing?.invoke()
    }
}

/** Centered empty/loading/error message with an optional flat tonal action button. */
@Composable
fun UsageCenteredMessage(
    message: String,
    modifier: Modifier = Modifier,
    actionLabel: String? = null,
    onAction: (() -> Unit)? = null,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(
        modifier = modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 48.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(
            text = tr.message(message),
            style = MaterialTheme.typography.bodyLarge,
            color = colors.foregroundMuted,
            textAlign = TextAlign.Center,
        )
        if (actionLabel != null && onAction != null) {
            UsageTonalButton(label = actionLabel, onClick = onAction)
        }
    }
}

/** Canonical provider ink mapping shared across charts, legends, and breakdown rows. */
fun usageProviderInk(
    provider: UsageProviderKind,
    colors: GoatColorTokens,
): Color = when (provider) {
    UsageProviderKind.CODEX -> colors.foreground
    UsageProviderKind.CLAUDE -> colors.attention
    UsageProviderKind.GROK -> colors.foregroundMuted
    UsageProviderKind.CURSOR -> colors.foregroundTertiary
    UsageProviderKind.OPENCODE -> colors.focus
    UsageProviderKind.ANTIGRAVITY -> colors.prMerged
    UsageProviderKind.PI -> colors.statusOnline
    UsageProviderKind.OMO -> colors.warning
    UsageProviderKind.MUSE -> colors.prOpen
}

internal fun TextStyle.tabular(): TextStyle = copy(fontFeatureSettings = GoatTokens.TabularFontFeature)

@Composable
internal fun UsageColorDot(color: Color, size: Dp = 8.dp) {
    Box(modifier = Modifier.size(size).clip(CircleShape).background(color))
}

@Composable
internal fun UsageTonalButton(
    label: String,
    onClick: () -> Unit,
    primary: Boolean = false,
    enabled: Boolean = true,
) {
    val colors = GoatTheme.colors
    val container = if (primary) colors.primary else colors.secondarySurface
    val content = if (primary) colors.onPrimary else colors.onSecondarySurface
    Button(
        onClick = onClick,
        enabled = enabled,
        shape = RoundedCornerShape(12.dp),
        colors = ButtonDefaults.buttonColors(containerColor = container, contentColor = content),
        elevation = ButtonDefaults.buttonElevation(defaultElevation = 0.dp, pressedElevation = 0.dp),
        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
    ) {
        Text(text = label, style = MaterialTheme.typography.labelLarge)
    }
}

@Composable
internal fun UsageTitledCard(
    title: String,
    content: @Composable ColumnScope.() -> Unit,
) {
    val tr = appCopy()
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        UsageSectionHeader(title = tr.phrase(title))
        UsageInsetCard(content = content)
    }
}

internal data class UsageScopedNoticeState(
    val message: String,
    val canRetry: Boolean,
    val canShowAllMachines: Boolean,
)

internal fun resolveUsageScopedNotice(
    state: UsageScreenUiState,
    viaHostLabel: String?,
): UsageScopedNoticeState? {
    val scope = state.scope
    if (scope == UsageScope.Connected) return null
    val host = viaHostLabel ?: "The connected host"
    val ledger = state.scopedLedger
    val machineName = (scope as? UsageScope.Machine)?.let { it.name.ifBlank { it.nodeId } }
    if (state.isLoading && ledger == null) {
        val msg = if (machineName != null) "Reading $machineName…" else "Reading every machine…"
        return UsageScopedNoticeState(msg, canRetry = false, canShowAllMachines = machineName != null)
    }
    if (ledger?.status == ScopedLedgerResultStatus.UNSUPPORTED) {
        return UsageScopedNoticeState(
            "$host runs an older build that can't read other machines' usage. Update GOAT there to see it.",
            canRetry = false,
            canShowAllMachines = false,
        )
    }
    if (!state.scopedErrorMessage.isNullOrBlank() || ledger?.status == ScopedLedgerResultStatus.FAILED) {
        val msg = if (machineName != null) {
            "Couldn't read $machineName's usage. Try again."
        } else {
            "Couldn't read the other machines' usage. Try again."
        }
        return UsageScopedNoticeState(msg, canRetry = true, canShowAllMachines = machineName != null)
    }
    if (scope is UsageScope.Machine && ledger?.summary == null) {
        val report = ledger?.machines?.firstOrNull { it.nodeId == scope.nodeId }
        if (report != null && report.status != UsageMachineLedgerStatus.REPORTING) {
            val unsupported = report.status == UsageMachineLedgerStatus.UNSUPPORTED
            val msg = if (unsupported) {
                "$machineName runs an older build that doesn't share its usage. Update GOAT there to see it."
            } else {
                "$machineName didn't answer. It may be offline or asleep."
            }
            return UsageScopedNoticeState(msg, canRetry = !unsupported, canShowAllMachines = true)
        }
    }
    return null
}

@Composable
internal fun UsageScopePickerRow(
    scope: UsageScope,
    machines: List<Pair<String, String>>,
    viaHostLabel: String?,
    onSelectConnected: () -> Unit,
    onSelectFleet: () -> Unit,
    onSelectMachine: (nodeId: String, name: String) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    var expanded by remember { mutableStateOf(false) }
    val allMachinesLabel = stringResource(R.string.fleet_all_machines)
    val currentLabel = when (scope) {
        UsageScope.Connected -> tr("Connected machines")
        UsageScope.Fleet -> allMachinesLabel
        is UsageScope.Machine -> scope.name.ifBlank { scope.nodeId }
    }

    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(stringResource(R.string.fleet_machines), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            Box {
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = colors.card,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .clip(RoundedCornerShape(12.dp))
                        .semantics { contentDescription = tr("Show usage of: $currentLabel") }
                        .clickable(role = Role.Button) { expanded = true },
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(currentLabel, style = MaterialTheme.typography.labelLarge, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Icon(Icons.Rounded.KeyboardArrowDown, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(18.dp))
                    }
                }
                DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }, containerColor = colors.card) {
                    ScopePickerItem(tr("Connected machines"), tr("Each machine this phone connects to"), scope == UsageScope.Connected) {
                        expanded = false
                        onSelectConnected()
                    }
                    ScopePickerItem(allMachinesLabel, tr("Every machine a connected host reaches"), scope == UsageScope.Fleet) {
                        expanded = false
                        onSelectFleet()
                    }
                    for ((nodeId, name) in machines) {
                        ScopePickerItem(name, null, scope is UsageScope.Machine && scope.nodeId == nodeId) {
                            expanded = false
                            onSelectMachine(nodeId, name)
                        }
                    }
                }
            }
        }
        if (scope != UsageScope.Connected && !viaHostLabel.isNullOrBlank()) {
            Text(tr("Read through $viaHostLabel"), style = MaterialTheme.typography.bodySmall, color = colors.foregroundTertiary, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

@Composable
private fun ScopePickerItem(title: String, subtitle: String?, selected: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    DropdownMenuItem(
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(title, style = MaterialTheme.typography.labelLarge, fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal, color = colors.foreground)
                if (subtitle != null) Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
        },
        trailingIcon = if (selected) {
            { Icon(Icons.Rounded.Check, contentDescription = stringResource(R.string.w11f_remote_selected), tint = colors.foreground, modifier = Modifier.size(18.dp)) }
        } else {
            null
        },
        onClick = onClick,
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun UsageScopedNoticeCard(
    notice: UsageScopedNoticeState,
    onRetry: (() -> Unit)?,
    onShowAllMachines: (() -> Unit)?,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    UsageInsetCard(modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite }) {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(tr.message(notice.message), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            if (onRetry != null || onShowAllMachines != null) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (onRetry != null) UsageTonalButton(stringResource(R.string.action_try_again), onRetry)
                    if (onShowAllMachines != null) UsageTonalButton(stringResource(R.string.fleet_all_machines), onShowAllMachines)
                }
            }
        }
    }
}
