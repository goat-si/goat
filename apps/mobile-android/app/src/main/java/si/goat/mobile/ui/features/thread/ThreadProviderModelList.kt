package si.goat.mobile.ui.features.thread

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.outlined.StarOutline
import androidx.compose.material.icons.rounded.Star
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.ComposerModelOption
import si.goat.mobile.ui.components.GoatGlyphRenderingMode
import si.goat.mobile.ui.components.GoatProviderGlyph
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun PickerModelStage(
    models: List<ComposerModelOption>,
    picker: ModelPickerState,
    onSelectTab: (ModelPickerProviderTab) -> Unit,
    onQueryChange: (String) -> Unit,
    onBack: () -> Unit,
    onChoose: (ComposerModelOption) -> Unit,
    onToggleFavorite: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val tabs = ModelPickerState.dockTabs(models)
    val activeTab = picker.activeTab(models)
    val visibleModels = picker.visibleModels(models)
    val listState = rememberLazyListState()
    LaunchedEffect(activeTab, picker.draft.modelId, picker.draft.providerInstanceId) {
        val selectedIndex = visibleModels.indexOfFirst { it.matchesSelection(picker.draft) }
        if (selectedIndex >= 0) {
            listState.scrollToItem(selectedIndex)
        }
    }
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp)
            .padding(bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconButton(
                onClick = onBack,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                    contentDescription = "Back to effort",
                    tint = colors.foreground,
                    modifier = Modifier.size(20.dp),
                )
            }
            Text(
                text = "Models",
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
        }
        ProviderDockRow(
            tabs = tabs,
            activeTab = activeTab,
            onSelectTab = onSelectTab,
        )
        GoatSearchField(
            query = picker.query,
            placeholder = picker.searchPlaceholder(models),
            onQueryChange = onQueryChange,
        )
        // Fixed list height so switching tabs or filtering never resizes the sheet (PHIL-04).
        LazyColumn(
            state = listState,
            modifier = Modifier
                .fillMaxWidth()
                .height(360.dp)
                .selectableGroup(),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            if (visibleModels.isEmpty()) {
                item(key = "empty") {
                    Text(
                        text = picker.emptyStateText(models),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 16.dp),
                    )
                }
            }
            items(visibleModels, key = { "model:${it.providerInstanceId ?: it.provider}:${it.id}" }) { option ->
                ModelListRow(
                    option = option,
                    marking = ModelPickerState.rowMarking(option, picker.draft),
                    isFavorite = picker.isFavorite(option.id),
                    onClick = { onChoose(option) },
                    onToggleFavorite = { onToggleFavorite(option.id) },
                )
            }
        }
    }
}

@Composable
private fun ProviderDockRow(
    tabs: List<ModelPickerProviderTab>,
    activeTab: ModelPickerProviderTab,
    onSelectTab: (ModelPickerProviderTab) -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        tabs.forEach { tab ->
            val active = tab == activeTab
            val label = when (tab) {
                ModelPickerProviderTab.Favorites -> "Favorites"
                is ModelPickerProviderTab.Provider -> tab.name
            }
            val contentColor = if (active) colors.foreground else colors.foregroundMuted
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
                modifier = Modifier
                    .widthIn(min = GoatTokens.MinTouchTarget)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .background(
                        color = if (active) colors.groupedCard else Color.Transparent,
                        shape = RoundedCornerShape(12.dp),
                    )
                    .selectable(
                        selected = active,
                        role = Role.Tab,
                        onClick = { onSelectTab(tab) },
                    )
                    .semantics { contentDescription = label }
                    .padding(horizontal = 12.dp),
            ) {
                when (tab) {
                    ModelPickerProviderTab.Favorites -> {
                        Icon(
                            imageVector = if (active) Icons.Rounded.Star else Icons.Outlined.StarOutline,
                            contentDescription = null,
                            tint = contentColor,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                    is ModelPickerProviderTab.Provider -> {
                        GoatProviderGlyph(
                            provider = tab.name,
                            size = 14.dp,
                            renderingMode = GoatGlyphRenderingMode.MONOCHROME,
                            tint = contentColor,
                        )
                        Text(
                            text = tab.name,
                            style = MaterialTheme.typography.labelLarge,
                            color = contentColor,
                            maxLines = 1,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun ModelListRow(
    option: ComposerModelOption,
    marking: ModelRowMarking,
    isFavorite: Boolean,
    onClick: () -> Unit,
    onToggleFavorite: () -> Unit,
) {
    val colors = GoatTheme.colors
    val rowColors = modelRowColors(marking, colors)
    val starTint = when {
        marking.selectedFill -> rowColors.content
        isFavorite -> colors.foreground
        else -> colors.foregroundMuted
    }
    // Selected fill only: no border and no trailing checkmark on a filled row (PHIL-01). The fill is
    // the full-bodied ink, so the choice keeps >= 3:1 against the card.
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .background(
                color = rowColors.container,
                shape = RoundedCornerShape(12.dp),
            )
            .padding(start = 12.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            modifier = Modifier
                .weight(1f)
                .heightIn(min = GoatTokens.MinTouchTarget)
                .selectable(
                    selected = marking.selectedFill,
                    role = Role.RadioButton,
                    onClick = onClick,
                )
                .semantics {
                    contentDescription = "${option.label}, ${option.provider}"
                },
        ) {
            GoatProviderGlyph(
                provider = option.provider,
                modelId = option.id,
                size = 18.dp,
                renderingMode = GoatGlyphRenderingMode.MONOCHROME,
                tint = rowColors.content,
            )
            Column(modifier = Modifier.weight(1f).padding(vertical = 8.dp)) {
                Text(
                    text = option.label,
                    style = MaterialTheme.typography.bodyLarge,
                    color = rowColors.content,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (option.efforts.isNotEmpty()) {
                    Text(
                        text = ModelPickerState.effortSteps(option).joinToString(" · "),
                        style = MaterialTheme.typography.bodySmall,
                        color = rowColors.secondaryContent,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        IconButton(
            onClick = onToggleFavorite,
            modifier = Modifier.size(GoatTokens.MinTouchTarget),
        ) {
            Icon(
                imageVector = if (isFavorite) Icons.Rounded.Star else Icons.Outlined.StarOutline,
                contentDescription = (if (isFavorite) "Remove from" else "Add to") +
                    " favorites: ${option.provider}, ${option.label}",
                tint = starTint,
                modifier = Modifier.size(18.dp),
            )
        }
    }
}
