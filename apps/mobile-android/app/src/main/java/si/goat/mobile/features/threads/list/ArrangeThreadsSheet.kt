package si.goat.mobile.features.threads.list

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.outlined.DragHandle
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.zIndex
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlin.math.roundToInt
import si.goat.mobile.R
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.components.LocalGoatHaptics
import si.goat.mobile.designsystem.components.rememberSystemReduceMotionEnabled
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.sheet
import si.goat.mobile.features.threads.ThreadsListActionsClient

private const val PINNED_ITEM_KEY = "arrange-pinned"

/** Where a row dragged by [offsetPx] from index [from] lands. */
internal fun arrangeDropIndex(from: Int, offsetPx: Float, rowHeightPx: Float, count: Int): Int =
    if (count == 0 || rowHeightPx <= 0f) from else (from + (offsetPx / rowHeightPx).roundToInt()).coerceIn(0, count - 1)

private data class ArrangeDrag(val threadId: String, val from: Int, val offsetPx: Float = 0f)

/** RN `ThreadArrangementSheet` and iOS `ArrangeThreadsSheetView`: drag the pinned threads into order, pin and unpin. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ArrangeThreadsSheet(client: ThreadsListActionsClient, rows: ArrangeThreadsRows, onChange: () -> Unit, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    val model = remember(client, scope) { ArrangeThreadsModel(client, scope, onChange) }
    val state by model.state.collectAsStateWithLifecycle()
    LaunchedEffect(model, rows.pinned.map { it.id }) { model.hostOrderChanged() }
    GoatModalSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        title = stringResource(R.string.b22_list_arrange_title),
        onClose = onDismiss,
    ) {
        ArrangeThreadsList(rows, state, onMove = { from, to -> model.move(rows, from, to) }, onSetPinned = model::setPinned)
    }
    val message = when {
        state.needsReadOnlyThread -> stringResource(R.string.b22_list_arrange_read_only)
        else -> state.failure?.ifBlank { stringResource(R.string.b22_list_try_again) }
    }
    if (message != null) {
        ThreadsActionAlertDialog(
            title = stringResource(R.string.b22_list_arrange_failed),
            message = message,
            onDismiss = model::dismissFailure,
        )
    }
}

@Composable
internal fun ArrangeThreadsList(
    rows: ArrangeThreadsRows,
    state: ArrangeThreadsUiState,
    onMove: (from: Int, to: Int) -> Unit,
    onSetPinned: (ThreadSummary, Boolean) -> Unit,
) {
    val colors = GoatTheme.colors
    val pinned = state.ordered(rows.pinned)
    val showsMachine = remember(rows) { (rows.pinned + rows.unpinned).distinctBy { it.environmentId }.size > 1 }
    val listState = rememberLazyListState()
    LazyColumn(state = listState, modifier = Modifier.fillMaxWidth()) {
        item(key = "arrange-hint") {
            Text(
                text = stringResource(R.string.b22_list_arrange_hint),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(horizontal = 16.dp),
            )
        }
        item(key = "arrange-pinned-header") { ArrangeHeader(stringResource(R.string.b22_list_arrange_pinned)) }
        // One item, so a row dragged past the edge of the screen stays composed and keeps its gesture.
        item(key = PINNED_ITEM_KEY) {
            if (pinned.isEmpty()) {
                Text(
                    text = stringResource(R.string.b22_list_arrange_empty),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                )
            } else {
                PinnedRows(pinned, rows.movableIds, state.isBusy, showsMachine, listState, onMove, onSetPinned)
            }
        }
        if (rows.unpinned.isNotEmpty()) {
            item(key = "arrange-unpinned-header") { ArrangeHeader(stringResource(R.string.b22_list_arrange_not_pinned)) }
            items(rows.unpinned, key = { "thread:${it.id}" }) { thread ->
                ArrangeRow(thread, showsMachine, isPinned = false, isBusy = state.isBusy, onSetPinned = onSetPinned, modifier = Modifier.heightIn(min = 56.dp))
            }
        }
    }
}

@Composable
private fun PinnedRows(
    pinned: List<ThreadSummary>,
    movableIds: Set<String>,
    isBusy: Boolean,
    showsMachine: Boolean,
    listState: LazyListState,
    onMove: (from: Int, to: Int) -> Unit,
    onSetPinned: (ThreadSummary, Boolean) -> Unit,
) {
    val density = LocalDensity.current
    val typography = MaterialTheme.typography
    // Two lines of text at the person's font size, so every row has the same height and a drag can count rows.
    val rowHeight: Dp = with(density) { typography.bodyMedium.lineHeight.toDp() + typography.bodySmall.lineHeight.toDp() + 18.dp }
        .coerceAtLeast(56.dp)
    val rowHeightPx = with(density) { rowHeight.toPx() }
    val edgePx = with(density) { 56.dp.toPx() }
    val haptics = LocalGoatHaptics.current
    val reduceMotion = rememberSystemReduceMotionEnabled()
    var drag by remember { mutableStateOf<ArrangeDrag?>(null) }
    val currentPinned by rememberUpdatedState(pinned)
    val currentOnMove by rememberUpdatedState(onMove)
    val drop = drag?.let { arrangeDropIndex(it.from, it.offsetPx, rowHeightPx, pinned.size) }

    LaunchedEffect(drop) { if (drag != null) haptics.selection() }
    // The list changed under the finger: the drag no longer means the same places.
    LaunchedEffect(pinned.map { it.id }) { drag = null }
    LaunchedEffect(drag?.threadId) {
        while (drag != null) {
            withFrameNanos { }
            val active = drag ?: break
            val layout = listState.layoutInfo
            val item = layout.visibleItemsInfo.firstOrNull { it.key == PINNED_ITEM_KEY } ?: continue
            val top = item.offset + active.from * rowHeightPx + active.offsetPx
            val step = when {
                top < layout.viewportStartOffset + edgePx / 2 -> -edgePx / 8
                top + rowHeightPx > layout.viewportEndOffset - edgePx / 2 -> edgePx / 8
                else -> 0f
            }
            if (step != 0f) {
                val scrolled = listState.scrollBy(step)
                drag = drag?.let { it.copy(offsetPx = it.offsetPx + scrolled) }
            }
        }
    }

    Column {
        pinned.forEachIndexed { index, thread ->
            key(thread.id) {
                val dragged = drag?.takeIf { it.threadId == thread.id }
                val shift = when {
                    dragged != null || drag == null || drop == null -> 0f
                    index in (drag!!.from + 1)..drop -> -rowHeightPx
                    index in drop..<drag!!.from -> rowHeightPx
                    else -> 0f
                }
                // After a drop the rows already are in their new places, so nothing slides back.
                val animatedShift by animateFloatAsState(
                    targetValue = shift,
                    animationSpec = if (reduceMotion || drag == null) snap() else tween(ROW_SHIFT_MS),
                    label = "arrange-row-shift",
                )
                val canMove = thread.id in movableIds && !isBusy
                val moveUp = stringResource(R.string.b22_list_move_up)
                val moveDown = stringResource(R.string.b22_list_move_down)
                ArrangeRow(
                    thread = thread,
                    showsMachine = showsMachine,
                    isPinned = true,
                    isBusy = isBusy,
                    onSetPinned = onSetPinned,
                    modifier = Modifier
                        .zIndex(if (dragged != null) 1f else 0f)
                        .graphicsLayer { translationY = dragged?.offsetPx ?: animatedShift }
                        .background(if (dragged != null) GoatTheme.colors.card else GoatTheme.colors.sheet)
                        .height(rowHeight),
                ) {
                    ArrangeDragHandle(
                        title = thread.title,
                        enabled = canMove,
                        moves = if (!canMove) emptyList() else listOfNotNull(
                            CustomAccessibilityAction(moveUp) { onMove(index, index - 1); true }.takeIf { index > 0 },
                            CustomAccessibilityAction(moveDown) { onMove(index, index + 1); true }.takeIf { index < pinned.lastIndex },
                        ),
                        onStart = {
                            haptics.longPress()
                            val from = currentPinned.indexOfFirst { it.id == thread.id }
                            if (from >= 0) drag = ArrangeDrag(thread.id, from)
                        },
                        onDrag = { delta -> drag = drag?.let { it.copy(offsetPx = it.offsetPx + delta) } },
                        onEnd = { isDropped ->
                            val ended = drag
                            drag = null
                            if (isDropped && ended != null) {
                                val to = arrangeDropIndex(ended.from, ended.offsetPx, rowHeightPx, currentPinned.size)
                                if (to != ended.from) currentOnMove(ended.from, to)
                            }
                        },
                    )
                }
            }
        }
    }
}

@Composable
private fun ArrangeDragHandle(
    title: String,
    enabled: Boolean,
    /** What a screen reader offers in place of the drag. It focuses the handle, so they belong here. */
    moves: List<CustomAccessibilityAction>,
    onStart: () -> Unit,
    onDrag: (Float) -> Unit,
    onEnd: (isDropped: Boolean) -> Unit,
) {
    val description = stringResource(R.string.b22_list_reorder_thread, title)
    val start by rememberUpdatedState(onStart)
    val move by rememberUpdatedState(onDrag)
    val end by rememberUpdatedState(onEnd)
    Box(
        modifier = Modifier
            .size(GoatTokens.MinTouchTarget)
            .semantics {
                contentDescription = description
                if (moves.isNotEmpty()) customActions = moves
            }
            .then(
                if (!enabled) Modifier else Modifier.pointerInput(Unit) {
                    detectDragGestures(
                        onDragStart = { start() },
                        onDragEnd = { end(true) },
                        onDragCancel = { end(false) },
                        onDrag = { change, amount ->
                            change.consume()
                            move(amount.y)
                        },
                    )
                },
            ),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = Icons.Outlined.DragHandle,
            contentDescription = null,
            tint = if (enabled) GoatTheme.colors.foregroundMuted else GoatTheme.colors.foregroundTertiary,
            modifier = Modifier.size(20.dp),
        )
    }
}

@Composable
private fun ArrangeHeader(text: String) {
    Text(
        text = text,
        style = MaterialTheme.typography.labelLarge,
        color = GoatTheme.colors.foregroundMuted,
        modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 4.dp).semantics { heading() },
    )
}

@Composable
private fun ArrangeRow(
    thread: ThreadSummary,
    showsMachine: Boolean,
    isPinned: Boolean,
    isBusy: Boolean,
    onSetPinned: (ThreadSummary, Boolean) -> Unit,
    modifier: Modifier = Modifier,
    handle: (@Composable () -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val title = thread.title.ifBlank { stringResource(R.string.b22_list_untitled_thread) }
    val detail = listOf(thread.projectName, if (showsMachine) thread.environmentName else "").filter { it.isNotBlank() }.joinToString(" \u00b7 ")
    val pinLabel = stringResource(if (isPinned) R.string.b22_list_unpin_thread else R.string.b22_list_pin_thread, title)
    Row(
        modifier = modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyMedium, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (detail.isNotEmpty()) {
                Text(detail, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        IconButton(onClick = { onSetPinned(thread, !isPinned) }, enabled = !isBusy, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
            Icon(
                imageVector = if (isPinned) Icons.Filled.PushPin else Icons.Outlined.PushPin,
                contentDescription = pinLabel,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(18.dp),
            )
        }
        handle?.invoke()
    }
}

private const val ROW_SHIFT_MS = 160
