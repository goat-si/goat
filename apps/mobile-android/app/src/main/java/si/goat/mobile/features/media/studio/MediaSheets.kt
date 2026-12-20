package si.goat.mobile.features.media.studio

import androidx.activity.compose.BackHandler
import androidx.annotation.StringRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.media.MediaCapabilitiesResponse
import si.goat.mobile.core.media.MediaRouteKind
import si.goat.mobile.core.media.MediaStudioMode
import si.goat.mobile.designsystem.components.DomainHeader
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Options sheet, ratio glyph, and modal sheet chrome ported from
 * `MobileMediaOptionsSheet.tsx`, `mediaRatioGlyph.tsx`, and `Sheet.android.tsx`.
 */
enum class MediaOptionKind(@StringRes val titleRes: Int) {
    MODE(R.string.a8_media_option_mode),
    MODEL(R.string.a8_media_option_model),
    RATIO(R.string.a8_media_option_ratio),
    RESOLUTION(R.string.a8_media_option_resolution),
    COUNT(R.string.a8_media_option_count),
    DURATION(R.string.a8_media_option_duration),
}

@Composable
fun MediaRatioGlyph(ratio: String, sizeDp: Float = 16f, modifier: Modifier = Modifier) {
    val (w, h) = remember(ratio, sizeDp) { mediaRatioGlyphSize(ratio, sizeDp) }
    val colors = GoatTheme.colors
    Box(
        modifier = modifier
            .size(width = w.dp, height = h.dp)
            .clip(RoundedCornerShape(3.dp))
            .border(1.dp, colors.foregroundMuted, RoundedCornerShape(3.dp))
            .clearAndSetSemantics { },
    )
}

@Composable
internal fun MediaModalSheet(
    title: String,
    onClose: () -> Unit,
    content: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    val closeSheetA11y = stringResource(R.string.a8_media_close_sheet)
    BackHandler(onBack = onClose)
    BoxWithConstraints(modifier = Modifier.fillMaxSize()) {
        val maxSheetHeight = maxHeight * 0.88f
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(Color.Black.copy(alpha = 0.45f))
                .clickable(role = Role.Button, onClick = onClose)
                .semantics { contentDescription = closeSheetA11y },
        )
        Surface(
            modifier = Modifier
                .align(Alignment.BottomCenter)
                .fillMaxWidth()
                .heightIn(max = maxSheetHeight),
            shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
            color = colors.card,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .navigationBarsPadding()
                    .imePadding(),
            ) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(top = 10.dp, bottom = 2.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Box(
                        modifier = Modifier
                            .size(width = 36.dp, height = 4.dp)
                            .clip(CircleShape)
                            .background(colors.border),
                    )
                }
                DomainHeader(title = title, onClose = onClose, showBottomBorder = false)
                content()
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun MediaOptionsSheet(
    draft: MediaStudioDraft,
    capabilities: MediaCapabilitiesResponse?,
    option: MediaOptionKind,
    onUpdateDraft: ((MediaStudioDraft) -> MediaStudioDraft) -> Unit,
    onClose: () -> Unit,
) {
    val colors = GoatTheme.colors
    val model = remember(capabilities, draft) { resolveMediaStudioModel(capabilities, draft) }

    MediaModalSheet(title = stringResource(option.titleRes), onClose = onClose) {
        if (option == MediaOptionKind.MODEL) {
            val configured = remember(capabilities, draft.mode) {
                filterConfiguredMediaModels(capabilities, mediaStudioOperation(draft.mode))
            }
            val groups = remember(configured) { groupMediaModelsByRoute(configured) }
            val activeKey = model?.let(::mediaModelKey)
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                if (groups.isEmpty()) {
                    Text(
                        text = stringResource(R.string.a8_media_no_enabled_models),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                } else {
                    groups.forEach { group ->
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Text(
                                text = stringResource(routeGroupTitleRes(group.routeKind)),
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                                modifier = Modifier
                                    .padding(horizontal = 4.dp)
                                    .semantics { heading() },
                            )
                            group.models.forEach { candidate ->
                                val key = mediaModelKey(candidate)
                                val isSelected = key == activeKey
                                OptionChoiceCard(
                                    label = candidate.displayName,
                                    selected = isSelected,
                                    trailingTag = stringResource(routeShortLabelRes(mediaModelRouteKind(candidate))),
                                    showCheckmark = true,
                                    onClick = {
                                        onUpdateDraft { prev ->
                                            prev.copy(
                                                provider = candidate.provider,
                                                modelId = candidate.modelId,
                                                resolution = null,
                                                durationSeconds = null,
                                            )
                                        }
                                        onClose()
                                    },
                                )
                            }
                        }
                    }
                }
            }
            return@MediaModalSheet
        }

        val ratios = remember(model) { mediaStudioRatios(model, MEDIA_STUDIO_RATIOS) }
        val resolutions = model?.resolutions.orEmpty()
        val durations = model?.durationsSeconds.orEmpty()
        val activeValue = when (option) {
            MediaOptionKind.MODE -> draft.mode.name
            MediaOptionKind.RATIO -> draft.aspectRatio?.takeIf { it in ratios } ?: ratios.firstOrNull().orEmpty()
            MediaOptionKind.RESOLUTION -> draft.resolution?.takeIf { it in resolutions } ?: resolutions.firstOrNull().orEmpty()
            MediaOptionKind.DURATION -> (draft.durationSeconds?.takeIf { it in durations } ?: durations.firstOrNull())?.toString().orEmpty()
            MediaOptionKind.COUNT -> draft.count.toString()
            MediaOptionKind.MODEL -> ""
        }

        data class ChoiceItem(val value: String, val label: String, val subtitle: String? = null)

        val choices: List<ChoiceItem> = when (option) {
            MediaOptionKind.MODE -> MediaStudioMode.entries.map { ChoiceItem(it.name, stringResource(it.labelRes())) }
            MediaOptionKind.RATIO -> ratios.map { r ->
                ChoiceItem(r, r, formatMobileRatioDescriptorRes(r)?.let { stringResource(it) })
            }
            MediaOptionKind.RESOLUTION -> resolutions.map { ChoiceItem(it, it) }
            MediaOptionKind.DURATION -> durations.map {
                ChoiceItem(it.toString(), stringResource(R.string.a8_media_seconds, it))
            }
            MediaOptionKind.COUNT -> (1..MEDIA_STUDIO_MAX_COUNT).map {
                ChoiceItem(it.toString(), stringResource(R.string.a8_media_count_times, it))
            }
            MediaOptionKind.MODEL -> emptyList()
        }

        fun selectValue(value: String) {
            onUpdateDraft { prev ->
                when (option) {
                    MediaOptionKind.MODE -> withMediaStudioMode(prev, MediaStudioMode.valueOf(value))
                    MediaOptionKind.RATIO -> prev.copy(aspectRatio = value)
                    MediaOptionKind.RESOLUTION -> prev.copy(resolution = value)
                    MediaOptionKind.DURATION -> prev.copy(durationSeconds = value.toIntOrNull())
                    MediaOptionKind.COUNT -> prev.copy(count = value.toIntOrNull() ?: 1)
                    MediaOptionKind.MODEL -> prev
                }
            }
            onClose()
        }

        if (option == MediaOptionKind.RATIO) {
            FlowRow(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                choices.forEach { choice ->
                    val isSelected = choice.value == activeValue
                    Surface(
                        shape = RoundedCornerShape(12.dp),
                        color = colors.groupedCard,
                        border = BorderStroke(1.dp, if (isSelected) colors.foreground else colors.border),
                        modifier = Modifier
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .clip(RoundedCornerShape(12.dp))
                            .clickable(role = Role.Button) { selectValue(choice.value) }
                            .semantics(mergeDescendants = true) {
                                contentDescription = choice.value
                                selected = isSelected
                                choice.subtitle?.let { stateDescription = it }
                            },
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            MediaRatioGlyph(choice.value)
                            Column {
                                Text(choice.label, style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                                if (choice.subtitle != null) {
                                    Text(choice.subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                                }
                            }
                        }
                    }
                }
            }
        } else {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                choices.forEach { choice ->
                    OptionChoiceCard(
                        label = choice.label,
                        selected = choice.value == activeValue,
                        trailingTag = null,
                        showCheckmark = true,
                        onClick = { selectValue(choice.value) },
                    )
                }
            }
        }
    }
}

@Composable
private fun OptionChoiceCard(
    label: String,
    selected: Boolean,
    trailingTag: String?,
    showCheckmark: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = colors.groupedCard,
        border = BorderStroke(1.dp, if (selected) colors.foreground else colors.border),
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clip(RoundedCornerShape(12.dp))
            .clickable(role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) {
                contentDescription = label
                this.selected = selected
            },
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(label, style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (trailingTag != null) {
                    Text(trailingTag, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
                if (selected && showCheckmark) {
                    Icon(
                        imageVector = Icons.Rounded.Check,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
        }
    }
}

@StringRes
private fun routeGroupTitleRes(kind: MediaRouteKind): Int =
    if (kind == MediaRouteKind.BYOS_CLI) R.string.a8_media_route_subscription_cli else R.string.a8_media_route_api_key

@StringRes
private fun routeShortLabelRes(kind: MediaRouteKind): Int =
    if (kind == MediaRouteKind.BYOS_CLI) R.string.a8_media_route_short_cli else R.string.a8_media_route_short_api
