package si.goat.mobile.features.pairing.flow

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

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
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.pairing.pairing.PullRequestRouting
import si.goat.mobile.features.pairing.pairing.SavedEnvironment
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

@Immutable
internal data class PullRequestRoutingOption(
    val value: PullRequestRouting,
    val label: String,
    val description: String,
)

internal val PullRequestRoutingOptions: List<PullRequestRoutingOption> = listOf(
    PullRequestRoutingOption(
        value = PullRequestRouting.OFF,
        label = "Off",
        description = "Keep source control requests on this environment.",
    ),
    PullRequestRoutingOption(
        value = PullRequestRouting.READ,
        label = "Read PRs",
        description = "Share PR data with other enabled environments.",
    ),
    PullRequestRoutingOption(
        value = PullRequestRouting.READ_WRITE,
        label = "Read and act",
        description = "Actions may use broader source control permissions than the original environment.",
    ),
)

/**
 * Port of RN `PullRequestRoutingSettings` (`features/connection/PullRequestRoutingSettings.tsx`, Android branch).
 * Renders nothing when [environments] is empty.
 */
@Composable
fun PullRequestRoutingSection(
    environments: List<SavedEnvironment>,
    expandedEnvironmentId: String?,
    onToggleEnvironment: (String) -> Unit,
    isReady: Boolean,
    saving: Boolean,
    onSelectRouting: (String, PullRequestRouting) -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    if (environments.isEmpty()) return

    val colors = GoatTheme.colors
    val groupShape = RoundedCornerShape(GoatTokens.SheetRadius)

    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(top = 20.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = stringResource(R.string.settings_suite_pull_request_routing),
                style = PairingText.smMedium,
                color = colors.foregroundMuted,
                modifier = Modifier
                    .padding(horizontal = 4.dp)
                    .semantics { heading() },
            )
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(groupShape)
                    .background(colors.card),
            ) {
                environments.forEachIndexed { index, environment ->
                    if (index > 0) {
                        PairingRowDivider()
                    }
                    val isExpanded = expandedEnvironmentId == environment.environmentId
                    val selected = environment.pullRequestRouting
                    val selectedLabel = PullRequestRoutingOptions
                        .firstOrNull { it.value == selected }
                        ?.label
                        .orEmpty()
                    val disabled = !isReady || saving || !environment.pullRequestRoutingConfigurable
                    val subtitle = environment.displayUrl.trim().ifEmpty { tr("Saved environment") }

                    val stateDesc = stringResource(if (isExpanded) R.string.settings_suite_expanded else R.string.settings_suite_collapsed)
                    Column(modifier = Modifier.fillMaxWidth()) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = GoatTokens.MinTouchTarget)
                                .semantics {
                                    contentDescription = tr("${environment.label} pull request routing")
                                    stateDescription = stateDesc
                                }
                                .clickable(
                                    role = Role.Button,
                                    onClick = { onToggleEnvironment(environment.environmentId) },
                                )
                                .padding(16.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Column(
                                modifier = Modifier.weight(1f),
                                verticalArrangement = Arrangement.spacedBy(2.dp),
                            ) {
                                Text(
                                    text = environment.label,
                                    style = PairingText.base.copy(fontWeight = FontWeight.Bold),
                                    color = colors.foreground,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                Text(
                                    text = subtitle,
                                    style = PairingText.xs,
                                    color = colors.foregroundMuted,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            Text(
                                text = tr.phrase(selectedLabel),
                                style = PairingText.sm,
                                color = colors.foregroundMuted,
                                maxLines = 1,
                            )
                            Icon(
                                imageVector = if (isExpanded) {
                                    Icons.Rounded.KeyboardArrowUp
                                } else {
                                    Icons.Rounded.KeyboardArrowDown
                                },
                                contentDescription = null,
                                tint = colors.foregroundMuted,
                                modifier = Modifier.size(18.dp),
                            )
                        }

                        if (isExpanded) {
                            PullRequestRoutingOptions.forEach { option ->
                                PairingRowDivider()
                                PullRequestRoutingChoiceRow(
                                    option = option,
                                    selected = selected == option.value,
                                    disabled = disabled,
                                    onClick = { onSelectRouting(environment.environmentId, option.value) },
                                )
                            }
                        }
                    }
                }
            }
        }

        Text(
            text = tr("Choose environments you trust to share PR data and use each other's source control access. Enable both environments. This applies only to this client."),
            style = PairingText.sm,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 8.dp),
        )
    }
}

@Composable
private fun PullRequestRoutingChoiceRow(
    option: PullRequestRoutingOption,
    selected: Boolean,
    disabled: Boolean,
    onClick: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 72.dp)
            .background(colors.card)
            .selectable(
                selected = selected,
                enabled = !disabled,
                role = Role.RadioButton,
                onClick = onClick,
            )
            .alpha(if (disabled) 0.45f else 1f)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = tr.phrase(option.label),
                style = PairingText.base,
                color = colors.foreground,
            )
            Text(
                text = tr.phrase(option.description),
                style = PairingText.sm,
                color = colors.foregroundMuted,
            )
        }
        Box(
            modifier = Modifier.size(24.dp),
            contentAlignment = Alignment.Center,
        ) {
            if (selected) {
                Icon(
                    imageVector = Icons.Rounded.Check,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
    }
}
