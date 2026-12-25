package si.goat.mobile.navigation

import androidx.compose.animation.core.exponentialDecay
import androidx.compose.animation.core.spring
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.AnchoredDraggableState
import androidx.compose.foundation.gestures.DraggableAnchors
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.anchoredDraggable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.animateTo
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.BottomSheetDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Surface
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatSheetGrabber
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.sheet
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt
import kotlinx.coroutines.flow.dropWhile
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import si.goat.mobile.designsystem.theme.GoatTheme

/** A sheet position: hidden, or one of the route's detents by index. */
internal sealed interface SheetAnchor {
    data object Hidden : SheetAnchor
    data class Detent(val index: Int) : SheetAnchor
}

/** Minimum expanded window height fraction while the IME is open (ensures capped sheets like Pair stay usable). */
internal const val IME_MIN_EXPANDED_FRACTION: Float = 0.92f

/**
 * Pure IME-aware layout geometry for [GoatDetentSheet].
 *
 * When the IME opens, fraction-based sheets (including routes capped below 0.92 such as Pair
 * `[0.55, 0.70]`) expand their tallest detent to at least [IME_MIN_EXPANDED_FRACTION] and reserve
 * `clampedOffsetPx + max(imeBottomPx, navBottomPx)` from the bottom of the surface so content and
 * primary action bars always rest strictly above the keyboard rather than behind it.
 */
internal data class DetentSheetImeGeometry(
    val imeVisible: Boolean,
    val effectiveTallestFraction: Float,
    val surfaceHeightPx: Float,
    val bottomInsetPx: Int,
    val contentBottomReservePx: Int,
    val visibleContentHeightPx: Int,
    val contentBottomWindowPx: Float,
    val anchorOffsetsPx: Map<SheetAnchor, Float>,
    val targetImeAnchor: SheetAnchor.Detent?,
)

internal fun computeDetentSheetImeGeometry(
    windowHeightPx: Float,
    fractions: List<Float>,
    imeBottomPx: Int,
    navBottomPx: Int,
    currentOffsetPx: Float = 0f,
): DetentSheetImeGeometry {
    val safeWindowHeight = windowHeightPx.coerceAtLeast(0f)
    val imeVisible = imeBottomPx > 0
    val fitsContent = fractions.isEmpty()
    val rawTallest = fractions.lastOrNull() ?: IME_MIN_EXPANDED_FRACTION
    val effectiveTallest = if (imeVisible) {
        maxOf(rawTallest, IME_MIN_EXPANDED_FRACTION)
    } else {
        rawTallest
    }.coerceIn(0f, 1f)
    val surfaceHeightPx = safeWindowHeight * effectiveTallest
    val bottomInsetPx = maxOf(imeBottomPx, navBottomPx).coerceAtLeast(0)
    val anchors = LinkedHashMap<SheetAnchor, Float>()
    anchors[SheetAnchor.Hidden] = surfaceHeightPx
    if (fitsContent) {
        anchors[SheetAnchor.Detent(0)] = 0f
    } else {
        fractions.forEachIndexed { index, fraction ->
            val offset = if (imeVisible && index == fractions.lastIndex) {
                0f
            } else {
                ((effectiveTallest - fraction) * safeWindowHeight).coerceAtLeast(0f)
            }
            anchors[SheetAnchor.Detent(index)] = offset
        }
    }
    val lowestOpenDetentOffsetPx = if (fitsContent) {
        0f
    } else {
        anchors[SheetAnchor.Detent(0)] ?: 0f
    }
    val clampedOffsetPx = if (fitsContent) 0f else currentOffsetPx.coerceIn(0f, lowestOpenDetentOffsetPx)
    val maxReserve = surfaceHeightPx.roundToInt().coerceAtLeast(0)
    val contentBottomReservePx = (clampedOffsetPx.roundToInt() + bottomInsetPx).coerceIn(0, maxReserve)
    val visibleContentHeightPx = (maxReserve - contentBottomReservePx).coerceAtLeast(0)
    val surfaceTopWindowPx = safeWindowHeight - surfaceHeightPx + clampedOffsetPx
    val contentBottomWindowPx = surfaceTopWindowPx + visibleContentHeightPx.toFloat()
    val targetImeAnchor = if (imeVisible && !fitsContent) {
        SheetAnchor.Detent(fractions.lastIndex)
    } else {
        null
    }
    return DetentSheetImeGeometry(
        imeVisible = imeVisible,
        effectiveTallestFraction = effectiveTallest,
        surfaceHeightPx = surfaceHeightPx,
        bottomInsetPx = bottomInsetPx,
        contentBottomReservePx = contentBottomReservePx,
        visibleContentHeightPx = visibleContentHeightPx,
        contentBottomWindowPx = contentBottomWindowPx,
        anchorOffsetsPx = anchors,
        targetImeAnchor = targetImeAnchor,
    )
}

/**
 * The visible fractions of the window a sheet can rest at, deduplicated and ascending. RN declares
 * `[0.92, 0.92]` for NoteStartWork (Stack.tsx:704), one resting height.
 */
internal fun detentFractions(detents: List<GoatSheetDetent>): List<Float> =
    detents.filterIsInstance<GoatSheetDetent.Fraction>().map { it.value.coerceIn(0f, 1f) }.distinct().sorted()

/**
 * RN `formSheet` on Android, drawn as a Material 3 bottom sheet: drag handle, 28dp top corners, scrim, and
 * the predictive back gesture moving it down ([backProgress] from GoatBackRouter). Material 3 1.3's ModalBottomSheet has one fixed half-height partial state, so the sheet
 * rests at RN's detents through [AnchoredDraggableState]. Content scrolls before it drags the sheet, as in M3.
 */
@OptIn(ExperimentalFoundationApi::class, ExperimentalMaterial3Api::class)
@Composable
internal fun GoatDetentSheet(
    presentation: GoatRoutePresentation.FormSheet,
    title: String?,
    isTop: Boolean,
    backProgress: Float,
    dismissRequests: Int,
    /** RN `beforeRemove`: true keeps the sheet up, back at its first detent ([GoatBeforeRemove]). */
    blocksDismiss: () -> Boolean = { false },
    onDismissed: () -> Unit,
    content: @Composable () -> Unit,
) {
    val density = LocalDensity.current
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val fractions = remember(presentation) { detentFractions(presentation.detents) }
    val fitsContent = fractions.isEmpty()
    val state = remember {
        AnchoredDraggableState<SheetAnchor>(
            initialValue = SheetAnchor.Hidden,
            positionalThreshold = { distance -> distance * 0.5f },
            velocityThreshold = { with(density) { 125.dp.toPx() } },
            snapAnimationSpec = spring(),
            decayAnimationSpec = exponentialDecay(),
        )
    }
    var dismissed by remember { mutableStateOf(false) }
    // A finger on the sheet (drag handle, surface or scrolling content): a sheet held at hidden is not resting.
    var fingerDown by remember { mutableStateOf(false) }
    // A drag to hidden, a scrim tap and Back all end here; the navigator pops the sheet once.
    val dismissOnce: () -> Unit = {
        if (!dismissed) {
            dismissed = true
            onDismissed()
        }
    }
    val hide: () -> Unit = {
        scope.launch {
            if (blocksDismiss()) {
                state.animateTo(SheetAnchor.Detent(0))
            } else {
                state.animateTo(SheetAnchor.Hidden)
                dismissOnce()
            }
        }
    }

    val imeBottomPx = WindowInsets.ime.getBottom(density)
    val navBottomPx = WindowInsets.navigationBars.getBottom(density)
    val imeVisible = imeBottomPx > 0
    val latestImeVisible by rememberUpdatedState(imeVisible)
    val bottomInsetPx = maxOf(imeBottomPx, navBottomPx).coerceAtLeast(0)

    BoxWithConstraints(Modifier.fillMaxSize()) {
        val windowHeight = constraints.maxHeight.toFloat()
        val geometry = computeDetentSheetImeGeometry(
            windowHeightPx = windowHeight,
            fractions = fractions,
            imeBottomPx = imeBottomPx,
            navBottomPx = navBottomPx,
        )
        val effectiveTallest = geometry.effectiveTallestFraction
        val closeSheet = stringResource(R.string.a8_media_close_sheet)
        val sheetTitle = title ?: stringResource(R.string.b33_bottom_sheet)
        // Scrim: Material's scrim, announced and clickable like M3's "Close sheet".
        Box(
            Modifier
                .fillMaxSize()
                .background(BottomSheetDefaults.ScrimColor.copy(alpha = BottomSheetDefaults.ScrimColor.alpha * visibleShare(state)))
                .semantics {
                    contentDescription = closeSheet
                    onClick { hide(); true }
                }
                .pointerInput(Unit) { detectTapGestures(onTap = { hide() }) },
        )
        Surface(
            modifier = Modifier
                .align(Alignment.BottomCenter)
                .fillMaxWidth()
                .then(
                    if (fitsContent) {
                        Modifier.heightIn(max = with(density) { (windowHeight * IME_MIN_EXPANDED_FRACTION).toDp() })
                    } else {
                        Modifier.height(with(density) { (windowHeight * effectiveTallest).toDp() })
                    },
                )
                .onSizeChanged { size ->
                    val height = size.height.toFloat()
                    state.updateAnchors(
                        DraggableAnchors {
                            SheetAnchor.Hidden at height
                            if (fitsContent) {
                                SheetAnchor.Detent(0) at 0f
                            } else {
                                fractions.forEachIndexed { index, fraction ->
                                    val offset = if (imeVisible && index == fractions.lastIndex) {
                                        0f
                                    } else {
                                        ((effectiveTallest - fraction) * windowHeight).coerceAtLeast(0f)
                                    }
                                    SheetAnchor.Detent(index) at offset
                                }
                            }
                        },
                    )
                }
                .offset {
                    val offset = state.offset.takeUnless { it.isNaN() } ?: windowHeight
                    IntOffset(0, (offset + backProgress * with(density) { 48.dp.toPx() }).roundToInt())
                }
                .nestedScroll(remember(state) { sheetNestedScroll(state) })
                .pointerInput(Unit) {
                    awaitEachGesture {
                        awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                        fingerDown = true
                        try {
                            do {
                                val event = awaitPointerEvent(PointerEventPass.Initial)
                            } while (event.changes.any { it.pressed })
                        } finally {
                            fingerDown = false
                        }
                    }
                }
                .anchoredDraggable(state, Orientation.Vertical)
                .semantics { paneTitle = sheetTitle },
            // Lane A4's sheet look (iOS ComposerPickerState.swift:418): GoatRadius.Sheet corners, the sheet fill.
            shape = RoundedCornerShape(topStart = GoatRadius.Sheet, topEnd = GoatRadius.Sheet),
            color = colors.sheet,
        ) {
            Column(
                Modifier.layout { measurable, constraints ->
                    // Cap offset clamping at the lowest open detent (Detent(0)) so Hidden, open/close
                    // animations, and drag-to-dismiss slide the sheet smoothly without crushing
                    // visibleMaxHeight to 0px or re-measuring nested lists on every dismiss pixel.
                    val lowestOpenDetentOffset = if (fitsContent) {
                        0f
                    } else {
                        state.anchors.positionOf(SheetAnchor.Detent(0))
                            .takeUnless { it.isNaN() }
                            ?.coerceIn(0f, constraints.maxHeight.toFloat())
                            ?: ((effectiveTallest - (fractions.firstOrNull() ?: effectiveTallest)) * windowHeight)
                                .coerceIn(0f, constraints.maxHeight.toFloat())
                    }
                    val rawOffset = state.offset.takeUnless { it.isNaN() } ?: lowestOpenDetentOffset
                    val clampedOffset = if (fitsContent) {
                        0f
                    } else {
                        rawOffset.coerceIn(0f, lowestOpenDetentOffset)
                    }
                    val bottomReserve = (clampedOffset.roundToInt() + bottomInsetPx)
                        .coerceIn(0, constraints.maxHeight)
                    val visibleMaxHeight = (constraints.maxHeight - bottomReserve).coerceAtLeast(0)
                    val childConstraints = if (fitsContent) {
                        constraints.copy(
                            minHeight = constraints.minHeight.coerceAtMost(visibleMaxHeight),
                            maxHeight = visibleMaxHeight,
                        )
                    } else {
                        constraints.copy(
                            minHeight = visibleMaxHeight.coerceAtMost(constraints.maxHeight),
                            maxHeight = visibleMaxHeight,
                        )
                    }
                    val placeable = measurable.measure(childConstraints)
                    val layoutHeight = if (fitsContent) {
                        (placeable.height + bottomReserve).coerceAtMost(constraints.maxHeight)
                    } else {
                        constraints.maxHeight
                    }
                    layout(placeable.width, layoutHeight) {
                        placeable.placeRelative(0, 0)
                    }
                },
            ) {
                if (presentation.grabberVisible) {
                    GoatSheetGrabber()
                }
                content()
            }
        }
    }

    LaunchedEffect(imeVisible, fractions) {
        if (imeVisible && !fitsContent && !dismissed) {
            val expandedAnchor = SheetAnchor.Detent(fractions.lastIndex)
            // Wait until anchors exist and the sheet is opening or already open (or dismissed),
            // so IME opening during entry or pre-opened IME never gets skipped while currentValue is Hidden.
            snapshotFlow {
                dismissed || (
                    state.anchors.hasAnchorFor(expandedAnchor) &&
                        (state.currentValue != SheetAnchor.Hidden || state.targetValue != SheetAnchor.Hidden)
                    )
            }.first { it }
            if (!dismissed && (state.currentValue != SheetAnchor.Hidden || state.targetValue != SheetAnchor.Hidden)) {
                state.animateTo(expandedAnchor)
            }
        }
    }

    LaunchedEffect(state) {
        // Open at the first detent (or expanded detent if IME is already visible) once the anchors exist,
        // then report a drag to hidden as a dismissal.
        snapshotFlow { state.anchors.size }.first { it > 1 }
        watchSheetDismissal(
            restingHidden = snapshotFlow {
                val hidden = state.anchors.positionOf(SheetAnchor.Hidden)
                val offset = state.offset
                !hidden.isNaN() && !offset.isNaN() && offset >= hidden - 0.5f && !state.isAnimationRunning && !fingerDown
            },
            open = {
                val target = if (latestImeVisible && !fitsContent) {
                    SheetAnchor.Detent(fractions.lastIndex)
                } else {
                    SheetAnchor.Detent(0)
                }
                state.animateTo(target)
            },
            blocksDismiss = blocksDismiss,
            isDismissed = { dismissed },
            dismiss = dismissOnce,
        )
    }

    // Back on the top sheet (GoatBackRouter bumps dismissRequests) closes it with its own animation. A sheet
    // that was covered takes the current count as its baseline, so an earlier Back for the sheet above it is
    // not replayed when it comes back on top.
    var handledRequests by remember { mutableIntStateOf(dismissRequests) }
    SideEffect { if (!isTop) handledRequests = dismissRequests }
    LaunchedEffect(isTop, dismissRequests) {
        if (isTop && dismissRequests != handledRequests) {
            handledRequests = dismissRequests
            hide()
        }
    }
}

/** How much of the sheet is up, 0 hidden to 1 at its first detent, for the scrim. */
@OptIn(ExperimentalFoundationApi::class)
private fun visibleShare(state: AnchoredDraggableState<SheetAnchor>): Float {
    val hidden = state.anchors.positionOf(SheetAnchor.Hidden)
    val open = state.anchors.positionOf(SheetAnchor.Detent(0))
    val offset = state.offset
    if (hidden.isNaN() || open.isNaN() || offset.isNaN() || hidden == open) return 0f
    return ((hidden - offset) / (hidden - open)).coerceIn(0f, 1f)
}

/**
 * Content scrolls first; what it leaves drags the sheet only when the sheet is already moving or
 * the list is resting at top (`consumed.y == 0f` with downward pull `available.y > 0f`), so
 * scrolling UP inside a list like `NewTaskModelPickerScreen` never spills into sheet dismissal.
 */
@OptIn(ExperimentalFoundationApi::class)
internal fun sheetNestedScroll(state: AnchoredDraggableState<SheetAnchor>) = object : NestedScrollConnection {
    private fun isSheetPulledDown(): Boolean {
        val top = state.anchors.minAnchor()
        val offset = state.offset
        return !top.isNaN() && !offset.isNaN() && offset > top + 0.5f
    }

    override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset {
        val delta = available.y
        return if (delta < 0f && source == NestedScrollSource.UserInput && isSheetPulledDown()) {
            Offset(0f, state.dispatchRawDelta(delta))
        } else {
            Offset.Zero
        }
    }

    override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource): Offset {
        if (source != NestedScrollSource.UserInput) return Offset.Zero
        val delta = available.y
        if (delta == 0f) return Offset.Zero
        val canDragSheet = isSheetPulledDown() || (delta > 0f && consumed.y == 0f)
        return if (canDragSheet) Offset(0f, state.dispatchRawDelta(delta)) else Offset.Zero
    }

    override suspend fun onPreFling(available: Velocity): Velocity {
        return if (available.y < 0f && isSheetPulledDown()) {
            state.settle(available.y)
            available
        } else {
            Velocity.Zero
        }
    }

    override suspend fun onPostFling(consumed: Velocity, available: Velocity): Velocity {
        val shouldSettle = isSheetPulledDown() || (consumed.y == 0f && available.y > 0f)
        if (!shouldSettle) return Velocity.Zero
        state.settle(available.y)
        return available
    }
}

/**
 * Opens the sheet, then turns every rest at hidden into a dismissal; the screen is asked first
 * ([blocksDismiss]) and a kept sheet springs back with [springBack]. [restingHidden] is true while the sheet
 * rests at its hidden offset with no animation running and no finger on it, so a drag released straight back
 * at hidden counts even though the settled anchor did not change.
 *
 * The animations run in their own child coroutines: a drag that takes the sheet from the opening or from the
 * spring-back cancels only that animation, and this watch keeps reacting. The hidden rest the sheet starts in
 * is skipped until the sheet first leaves it.
 */
internal suspend fun watchSheetDismissal(
    restingHidden: kotlinx.coroutines.flow.Flow<Boolean>,
    open: suspend () -> Unit,
    springBack: suspend () -> Unit = open,
    blocksDismiss: () -> Boolean,
    isDismissed: () -> Boolean,
    dismiss: () -> Unit,
) = kotlinx.coroutines.coroutineScope {
    launch { open() }
    restingHidden.dropWhile { it }.first { resting ->
        when {
            isDismissed() -> true
            !resting -> false
            blocksDismiss() -> {
                launch { springBack() }
                false
            }
            else -> {
                dismiss()
                true
            }
        }
    }
}
