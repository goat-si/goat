package si.goat.mobile.features.inbox.snooze

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import android.text.format.DateFormat
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.snapping.rememberSnapFlingBehavior
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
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
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlin.math.abs
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

private val SheetDialogShape = RoundedCornerShape(28.dp)
private val WheelItemHeight = 40.dp
private val WheelHeight = WheelItemHeight * 5

private val Hours12 = (1..12).map { it.toString() }
private val Hours24 = (0..23).map { String.format(java.util.Locale.US, "%02d", it) }
private val Minutes = (0..59).map { CustomSnoozeModel.formatMinute(it) }
private val Periods = listOf("AM", "PM")

/**
 * Floating modal dialog matching RN `CustomSnoozeSheet` (`CustomSnooze--default-in-one-hour.png`):
 * - Header: circular `X` close, centered `"Custom snooze"` title, solid primary circular `✓` confirm
 * - Pill segmented control: `"Date and time"` | `"Duration"`
 * - Date & time mode: 4-column wheel picker (Day, Hour, Minute, AM/PM; 3 columns in 24h) with
 *   unified pill highlight band, defaulted to `now + 1 hour`
 * - Duration mode: `−` / amount / `+` stepper (1..99) + `Minutes` / `Hours` / `Days` segmented control
 * - Inline error validation for past dates or non-positive durations
 */
@Composable
fun CustomSnoozeSheet(
    onClose: () -> Unit,
    onSnooze: (snoozedUntilIsoUtc: String) -> Unit,
    modifier: Modifier = Modifier,
    nowProvider: () -> Long = { System.currentTimeMillis() },
    is24HourOverride: Boolean? = null,
) {
    Dialog(
        onDismissRequest = onClose,
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp),
            contentAlignment = Alignment.Center,
        ) {
            CustomSnoozeCard(
                onClose = onClose,
                onSnooze = onSnooze,
                nowProvider = nowProvider,
                is24HourOverride = is24HourOverride,
                modifier = modifier
                    .widthIn(max = 360.dp)
                    .fillMaxWidth(),
            )
        }
    }
}

@Composable
fun CustomSnoozeCard(
    onClose: () -> Unit,
    onSnooze: (snoozedUntilIsoUtc: String) -> Unit,
    modifier: Modifier = Modifier,
    nowProvider: () -> Long = { System.currentTimeMillis() },
    is24HourOverride: Boolean? = null,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val is24Hour = is24HourOverride ?: remember(context) { DateFormat.is24HourFormat(context) }

    val openedAtMs = remember { nowProvider() }
    val days = remember(openedAtMs) { CustomSnoozeModel.buildDayOptions(openedAtMs) }
    var mode by remember { mutableStateOf(CustomSnoozeMode.DATE_AND_TIME) }
    var dateSelection by remember(openedAtMs, days) {
        mutableStateOf(CustomSnoozeModel.defaultDateSelection(openedAtMs, days))
    }
    var amount by remember { mutableIntStateOf(CustomSnoozeModel.DEFAULT_DURATION_AMOUNT) }
    var unit by remember { mutableStateOf(CustomSnoozeUnit.HOURS) }
    var error by remember { mutableStateOf<String?>(null) }

    val submit = {
        val nowMs = nowProvider()
        val resolution = when (mode) {
            CustomSnoozeMode.DATE_AND_TIME -> CustomSnoozeModel.resolveDateAndTime(
                days = days,
                selection = dateSelection,
                nowMs = nowMs,
            )
            CustomSnoozeMode.DURATION -> CustomSnoozeModel.resolveDuration(
                amount = amount,
                unit = unit,
                nowMs = nowMs,
            )
        }
        when (resolution) {
            is CustomSnoozeResolution.Valid -> {
                onSnooze(resolution.snoozedUntilIsoUtc)
                onClose()
            }
            is CustomSnoozeResolution.Invalid -> {
                error = resolution.message
            }
        }
    }

    Surface(
        modifier = modifier
            .testTag("custom-snooze-sheet")
            .border(GoatTokens.BorderWidth, colors.border, SheetDialogShape),
        shape = SheetDialogShape,
        color = colors.card,
        contentColor = colors.foreground,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            // Header: circular X | centered "Custom snooze" | solid primary circular checkmark
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Box(
                    modifier = Modifier
                        .size(GoatTokens.MinTouchTarget)
                        .testTag("snooze-close")
                        .clip(CircleShape)
                        .semantics { contentDescription = tr("Cancel custom snooze") }
                        .clickable(role = Role.Button, onClick = onClose),
                    contentAlignment = Alignment.Center,
                ) {
                    Box(
                        modifier = Modifier
                            .size(40.dp)
                            .clip(CircleShape)
                            .background(colors.card)
                            .border(GoatTokens.BorderWidth, colors.border, CircleShape),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.Close,
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(20.dp),
                        )
                    }
                }

                Text(
                    text = tr("Custom snooze"),
                    style = MaterialTheme.typography.titleLarge.copy(
                        fontSize = 18.sp,
                        fontWeight = FontWeight.SemiBold,
                    ),
                    color = colors.foreground,
                    textAlign = TextAlign.Center,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier
                        .weight(1f)
                        .padding(horizontal = 8.dp)
                        .semantics { heading() },
                )

                val snoozeLabel = stringResource(R.string.inbox_snooze)
                Box(
                    modifier = Modifier
                        .size(GoatTokens.MinTouchTarget)
                        .testTag("snooze-confirm")
                        .clip(CircleShape)
                        .semantics { contentDescription = snoozeLabel }
                        .clickable(role = Role.Button, onClick = submit),
                    contentAlignment = Alignment.Center,
                ) {
                    Box(
                        modifier = Modifier
                            .size(40.dp)
                            .clip(CircleShape)
                            .background(colors.primary),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.Check,
                            contentDescription = null,
                            tint = colors.onPrimary,
                            modifier = Modifier.size(20.dp),
                        )
                    }
                }
            }

            // Pill segmented control: Date and time | Duration
            SnoozePillSegmentedControl(
                options = CustomSnoozeMode.entries.map { it.label },
                selectedIndex = CustomSnoozeMode.entries.indexOf(mode),
                onSelect = { index ->
                    mode = CustomSnoozeMode.entries[index]
                    error = null
                },
            )

            // Body
            if (mode == CustomSnoozeMode.DATE_AND_TIME) {
                SnoozeDateTimeWheels(
                    days = days,
                    selection = dateSelection,
                    is24Hour = is24Hour,
                    onUpdateSelection = { transform ->
                        dateSelection = transform(dateSelection)
                        error = null
                    },
                )
            } else {
                SnoozeDurationPicker(
                    amount = amount,
                    unit = unit,
                    onChangeAmount = { next ->
                        amount = next.coerceIn(
                            CustomSnoozeModel.MIN_DURATION_AMOUNT,
                            CustomSnoozeModel.MAX_DURATION_AMOUNT,
                        )
                        error = null
                    },
                    onChangeUnit = { next ->
                        unit = next
                        error = null
                    },
                )
            }

            error?.let { message ->
                Text(
                    text = message,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.danger,
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 4.dp)
                        .testTag("snooze-error")
                        .semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
        }
    }
}

@Composable
private fun SnoozePillSegmentedControl(
    options: List<String>,
    selectedIndex: Int,
    onSelect: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier
            .fillMaxWidth()
            .clip(CircleShape)
            .background(colors.groupedCard)
            .padding(3.dp)
            .selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        options.forEachIndexed { index, label ->
            val active = index == selectedIndex
            Box(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clip(CircleShape)
                    .selectable(
                        selected = active,
                        role = Role.Tab,
                        onClick = { onSelect(index) },
                    )
                    .padding(vertical = 2.dp),
                contentAlignment = Alignment.Center,
            ) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 38.dp)
                        .clip(CircleShape)
                        .then(if (active) Modifier.background(colors.card) else Modifier)
                        .padding(horizontal = 8.dp, vertical = 8.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = label,
                        style = MaterialTheme.typography.bodySmall.copy(
                            fontSize = 14.sp,
                            fontWeight = if (active) FontWeight.SemiBold else FontWeight.Medium,
                        ),
                        color = if (active) colors.foreground else colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@Composable
private fun SnoozeDateTimeWheels(
    days: List<SnoozeDayOption>,
    selection: SnoozeDateSelection,
    is24Hour: Boolean,
    onUpdateSelection: ((SnoozeDateSelection) -> SnoozeDateSelection) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .height(WheelHeight),
        contentAlignment = Alignment.Center,
    ) {
        // Unified horizontal selection pill highlight band matching `CustomSnooze--default-in-one-hour.png`
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(WheelItemHeight)
                .clip(CircleShape)
                .background(colors.groupedCard),
        )
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            SnoozeWheelColumn(
                items = days.map { it.label },
                selectedIndex = selection.dayIndex,
                onSelect = { idx -> onUpdateSelection { it.copy(dayIndex = idx) } },
                contentDescriptionPrefix = tr("Date"),
                textAlign = TextAlign.End,
                modifier = Modifier.weight(1.9f),
            )
            if (is24Hour) {
                SnoozeWheelColumn(
                    items = Hours24,
                    selectedIndex = selection.hour24,
                    onSelect = { idx -> onUpdateSelection { it.copy(hour24 = idx) } },
                    contentDescriptionPrefix = tr("Hour"),
                    textAlign = TextAlign.Center,
                    modifier = Modifier.weight(0.9f),
                )
            } else {
                SnoozeWheelColumn(
                    items = Hours12,
                    selectedIndex = selection.hour12Index,
                    onSelect = { idx -> onUpdateSelection { it.withHour12(idx + 1, it.isPm) } },
                    contentDescriptionPrefix = tr("Hour"),
                    textAlign = TextAlign.Center,
                    modifier = Modifier.weight(0.8f),
                )
            }
            SnoozeWheelColumn(
                items = Minutes,
                selectedIndex = selection.minute,
                onSelect = { idx -> onUpdateSelection { it.copy(minute = idx) } },
                contentDescriptionPrefix = tr("Minute"),
                textAlign = TextAlign.Center,
                modifier = Modifier.weight(0.85f),
            )
            if (!is24Hour) {
                SnoozeWheelColumn(
                    items = Periods,
                    selectedIndex = if (selection.isPm) 1 else 0,
                    onSelect = { idx ->
                        onUpdateSelection { current ->
                            current.withHour12(current.hour12Index + 1, pm = idx == 1)
                        }
                    },
                    contentDescriptionPrefix = tr("Period"),
                    textAlign = TextAlign.Start,
                    modifier = Modifier.weight(0.85f),
                )
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SnoozeWheelColumn(
    items: List<String>,
    selectedIndex: Int,
    onSelect: (Int) -> Unit,
    contentDescriptionPrefix: String,
    textAlign: TextAlign,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val safeSelected = selectedIndex.coerceIn(0, (items.size - 1).coerceAtLeast(0))
    val currentSelected by rememberUpdatedState(safeSelected)
    val currentOnSelect by rememberUpdatedState(onSelect)
    val listState = rememberLazyListState(initialFirstVisibleItemIndex = safeSelected)
    val flingBehavior = rememberSnapFlingBehavior(lazyListState = listState)
    val scope = rememberCoroutineScope()

    val centeredIndex by remember(listState, items.size) {
        derivedStateOf {
            val layout = listState.layoutInfo
            val center = (layout.viewportStartOffset + layout.viewportEndOffset) / 2
            layout.visibleItemsInfo
                .minByOrNull { abs((it.offset + it.size / 2) - center) }
                ?.index
                ?: currentSelected
        }
    }

    LaunchedEffect(listState, items.size) {
        snapshotFlow { centeredIndex to listState.isScrollInProgress }
            .distinctUntilChanged()
            .collect { (index, scrolling) ->
                if (!scrolling && index in items.indices && index != currentSelected) {
                    currentOnSelect(index)
                }
            }
    }

    LaunchedEffect(safeSelected) {
        if (!listState.isScrollInProgress && centeredIndex != safeSelected) {
            listState.scrollToItem(safeSelected)
        }
    }

    LazyColumn(
        state = listState,
        flingBehavior = flingBehavior,
        contentPadding = PaddingValues(vertical = WheelItemHeight * 2),
        modifier = modifier.height(WheelHeight),
    ) {
        items(items.size) { index ->
            val distance = abs(index - centeredIndex)
            val alpha = when (distance) {
                0 -> 1f
                1 -> 0.58f
                2 -> 0.30f
                else -> 0.14f
            }
            val fontSize = when (distance) {
                0 -> 20.sp
                1 -> 17.sp
                else -> 14.sp
            }
            val weight = if (distance == 0) FontWeight.Medium else FontWeight.Normal
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(WheelItemHeight)
                    .clickable(role = Role.Button) {
                        currentOnSelect(index)
                        scope.launch { listState.animateScrollToItem(index) }
                    }
                    .semantics { contentDescription = "$contentDescriptionPrefix ${items[index]}" }
                    .padding(horizontal = 6.dp),
                contentAlignment = when (textAlign) {
                    TextAlign.End -> Alignment.CenterEnd
                    TextAlign.Start -> Alignment.CenterStart
                    else -> Alignment.Center
                },
            ) {
                Text(
                    text = items[index],
                    style = TextStyle(
                        fontSize = fontSize,
                        fontWeight = weight,
                        fontFeatureSettings = GoatTokens.TabularFontFeature,
                    ),
                    color = if (distance == 0) colors.foreground else colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.alpha(alpha),
                )
            }
        }
    }
}

@Composable
private fun SnoozeDurationPicker(
    amount: Int,
    unit: CustomSnoozeUnit,
    onChangeAmount: (Int) -> Unit,
    onChangeUnit: (CustomSnoozeUnit) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(20.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceEvenly,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            val decEnabled = amount > CustomSnoozeModel.MIN_DURATION_AMOUNT
            Box(
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .testTag("snooze-decrease-duration")
                    .clip(CircleShape)
                    .background(colors.secondarySurface)
                    .alpha(if (decEnabled) 1f else 0.45f)
                    .semantics { contentDescription = tr("Decrease duration") }
                    .clickable(enabled = decEnabled, role = Role.Button) { onChangeAmount(amount - 1) },
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = "\u2212",
                    style = MaterialTheme.typography.titleLarge.copy(fontSize = 22.sp, fontWeight = FontWeight.Medium),
                    color = colors.onSecondarySurface,
                )
            }

            Text(
                text = amount.toString(),
                style = TextStyle(
                    fontSize = 28.sp,
                    lineHeight = 34.sp,
                    fontWeight = FontWeight.SemiBold,
                    fontFeatureSettings = GoatTokens.TabularFontFeature,
                ),
                color = colors.foreground,
                modifier = Modifier.testTag("snooze-duration"),
            )

            val incEnabled = amount < CustomSnoozeModel.MAX_DURATION_AMOUNT
            Box(
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .testTag("snooze-increase-duration")
                    .clip(CircleShape)
                    .background(colors.secondarySurface)
                    .alpha(if (incEnabled) 1f else 0.45f)
                    .semantics { contentDescription = tr("Increase duration") }
                    .clickable(enabled = incEnabled, role = Role.Button) { onChangeAmount(amount + 1) },
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = "+",
                    style = MaterialTheme.typography.titleLarge.copy(fontSize = 22.sp, fontWeight = FontWeight.Medium),
                    color = colors.onSecondarySurface,
                )
            }
        }

        SnoozePillSegmentedControl(
            options = CustomSnoozeUnit.entries.map { it.label },
            selectedIndex = CustomSnoozeUnit.entries.indexOf(unit),
            onSelect = { index -> onChangeUnit(CustomSnoozeUnit.entries[index]) },
        )
    }
}
