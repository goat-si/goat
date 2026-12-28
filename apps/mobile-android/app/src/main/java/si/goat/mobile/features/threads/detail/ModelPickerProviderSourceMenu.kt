package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.components.GoatProviderGlyph
import si.goat.mobile.designsystem.components.GoatProviderKind
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ComposerProviderModelSource
import si.goat.mobile.features.threads.ComposerProviderSourceResolver

/**
 * Upstream `providerSources` switcher pill at the top of the Stage 2 hero card for multi-source
 * runtimes (e.g., Aside). Mirrors iOS `ComposerProviderSourceMenu` and Web `ProviderSourceSwitcher.tsx`
 * 1:1 with Recessed Precision tokens, 48dp touch targets, 12dp concentric pill geometry, and in-place
 * disabled unavailable rows (`PHIL-01..05`).
 */
@Composable
internal fun ModelPickerProviderSourceMenu(
    providerName: String,
    active: ComposerProviderModelSource,
    sources: List<ComposerProviderModelSource>,
    onSelectSource: (ComposerProviderModelSource) -> Unit,
    modifier: Modifier = Modifier,
) {
    if (sources.isEmpty()) return
    val tr = appCopy()
    val colors = GoatTheme.colors
    var expanded by remember { mutableStateOf(false) }
    val activeDetail = sourceDetailText(active, tr("Unavailable"))
    val switchA11y = buildList {
        add(tr("$providerName source: ${active.label}"))
        if (active.remainingPercent != null) {
            add(tr("${active.remainingPercent}% left"))
        } else if (!activeDetail.isNullOrBlank()) {
            add(activeDetail)
        }
    }.joinToString(", ")

    Box(
        modifier = modifier
            .fillMaxWidth()
            .padding(start = 8.dp, end = 8.dp, top = 8.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clip(RoundedCornerShape(12.dp))
                .background(colors.groupedCard)
                .clickable(role = Role.DropdownList) { expanded = true }
                .semantics { contentDescription = switchA11y }
                .padding(start = 12.dp, end = 10.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(7.dp)
                    .clip(CircleShape)
                    .background(sourceDotColor(active, colors)),
            )
            ComposerProviderSourceResolver.brandDriver(active)?.let { driver ->
                GoatProviderGlyph(
                    kind = GoatProviderKind.resolveInstance(driver, active.id, active.label),
                    size = 14.dp,
                    tint = colors.foreground,
                )
            }
            Text(
                text = active.label,
                style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (!activeDetail.isNullOrBlank()) {
                Text(
                    text = activeDetail,
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                )
            }
            Spacer(modifier = Modifier.weight(1f))
            Icon(
                imageVector = Icons.Rounded.ExpandMore,
                contentDescription = null,
                tint = colors.foregroundTertiary,
                modifier = Modifier.size(18.dp),
            )
        }

        PickerDropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            PickerMenuSectionHeader(tr("$providerName model sources"))
            sources.forEach { source ->
                val isSelected = source.id == active.id
                val detail = sourceDetailText(source, tr("Unavailable"))
                val brand = ComposerProviderSourceResolver.brandDriver(source)
                DropdownMenuItem(
                    enabled = source.available,
                    text = {
                        Column {
                            Text(
                                text = source.label,
                                style = MaterialTheme.typography.bodyMedium.copy(
                                    fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium,
                                ),
                                color = if (source.available) colors.foreground else colors.foregroundMuted,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            if (!detail.isNullOrBlank()) {
                                Text(
                                    text = detail,
                                    fontSize = 12.sp,
                                    lineHeight = 16.sp,
                                    color = colors.foregroundMuted,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    },
                    leadingIcon = {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(7.dp)
                                    .clip(CircleShape)
                                    .background(sourceDotColor(source, colors)),
                            )
                            if (brand != null) {
                                GoatProviderGlyph(
                                    kind = GoatProviderKind.resolveInstance(brand, source.id, source.label),
                                    size = 14.dp,
                                    tint = if (source.available) colors.foreground else colors.foregroundMuted,
                                )
                            }
                        }
                    },
                    trailingIcon = if (isSelected) {
                        {
                            Icon(
                                imageVector = Icons.Rounded.Check,
                                contentDescription = null,
                                tint = colors.foreground,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    } else {
                        null
                    },
                    onClick = {
                        expanded = false
                        if (!isSelected && source.available) onSelectSource(source)
                    },
                    modifier = Modifier
                        .widthIn(min = 232.dp)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics {
                            role = Role.RadioButton
                            this.selected = isSelected
                        },
                )
            }
        }
    }
}

private fun sourceDetailText(source: ComposerProviderModelSource, unavailableLabel: String): String? = when {
    source.remainingPercent != null -> "${source.remainingPercent}%"
    !source.status.isNullOrBlank() -> source.status
    !source.available -> unavailableLabel
    else -> null
}

private fun sourceDotColor(source: ComposerProviderModelSource, colors: GoatColorTokens): Color = when {
    source.available -> colors.statusOnline
    !source.status.isNullOrBlank() -> colors.warning
    else -> colors.foregroundTertiary
}
