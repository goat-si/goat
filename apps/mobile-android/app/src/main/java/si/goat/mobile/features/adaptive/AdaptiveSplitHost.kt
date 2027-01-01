package si.goat.mobile.features.adaptive

import si.goat.mobile.navigation.GoatThreadTarget
import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.ContentTransform
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.SaveableStateHolder
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.ViewModelStoreOwner
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.viewmodel.compose.LocalViewModelStoreOwner
import si.goat.mobile.R
import si.goat.mobile.navigation.GoatDetentSheet
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRoutePresentation
import si.goat.mobile.navigation.GoatStackEntry
import si.goat.mobile.navigation.LocalGoatEntryKey
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.features.pairing.flow.openAddEnvironment
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.navigation.LocalThreadBesideList
import si.goat.mobile.navigation.LocalUnsavedForms
import si.goat.mobile.navigation.PagesOnScreen
import si.goat.mobile.navigation.WorkspaceTab

private const val HOME_KEY = "goat-split-home"

/**
 * The split columns (RN ColumnsAdaptiveWorkspaceLayout renderColumns, AdaptiveWorkspaceLayout.tsx:833-960): the rail
 * at the leading edge, the list after it, the detail column with the navigator's card routes (Thread, PullRequest,
 * GoatBot, Settings and the card routes pushed above them, createWorkspaceStackNavigator.android.tsx:39-57), and
 * the sheets and modals over the whole window. A horizontal fold pads all of it into one half.
 */
@Composable
internal fun AdaptiveSplitHost(
    navigator: GoatNavigator,
    controller: AdaptiveWorkspaceController,
    panes: AdaptiveWorkspacePanes,
    projection: SplitStackProjection,
    inboxBadgeCount: Int,
    hubConnected: Boolean,
    onStartNewTask: (() -> Unit)?,
    sidebar: @Composable (WorkspaceTab) -> Unit,
    homeContent: @Composable (WorkspaceTab) -> Unit,
) {
    val colors = GoatTheme.colors
    val holder = rememberSaveableStateHolder()
    var railExpanded by remember { mutableStateOf(false) }
    if (railExpanded && panes.railWidth == 0f) railExpanded = false
    val lifecycleOwner = LocalLifecycleOwner.current
    val activityBack = checkNotNull(LocalOnBackPressedDispatcherOwner.current) { "AdaptiveWorkspaceLayout needs an activity" }
    val router = remember(navigator, lifecycleOwner) {
        SplitBackRouter(navigator, lifecycleOwner.lifecycle, { railExpanded }, { railExpanded = false })
    }
    DisposableEffect(activityBack, router) {
        activityBack.onBackPressedDispatcher.addCallback(lifecycleOwner, router)
        onDispose { router.remove() }
    }
    SideEffect { router.refreshEnabled() }
    val liveKeys = navigator.stack.mapTo(HashSet()) { it.key }
    val composedKeys = remember { HashSet<Long>() }
    LaunchedEffect(liveKeys) {
        (composedKeys - liveKeys).forEach { holder.removeState(it) }
        composedKeys.retainAll(liveKeys)
        composedKeys.addAll(liveKeys)
        router.retain(liveKeys)
    }
    val band = panes.foldBand
    // RN disables New thread until a hub is paired (AndroidWorkspaceNavigation.android.tsx:151).
    val newThread: (() -> Unit)? = onStartNewTask
    val opaqueOverlayIndex = projection.overlays.indexOfLast { it.route.presentation !is GoatRoutePresentation.FormSheet }
    val overlaySheets = projection.overlays.drop(opaqueOverlayIndex + 1)
    val belowOpaqueOverlay = projection.overlays.take(opaqueOverlayIndex.coerceAtLeast(0))
        .lastOrNull { it.route.presentation !is GoatRoutePresentation.FormSheet }
    val overlayBackGesture = overlaySheets.isEmpty() && router.popProgress > 0f
    val hasOpaqueOverlay = opaqueOverlayIndex >= 0 && !(overlayBackGesture && belowOpaqueOverlay == null)
    val sidebarLifecycleOwner = rememberClampedSplitLifecycleOwner(lifecycleOwner, occluded = hasOpaqueOverlay)

    CompositionLocalProvider(LocalGoatNavigator provides navigator, LocalUnsavedForms provides navigator) {
        Box(Modifier.fillMaxSize().background(colors.navSurface)) {
            Box(
                Modifier
                    .fillMaxSize()
                    .foldBand(band)
                    .then(if (projection.overlays.isNotEmpty()) Modifier.clearAndSetSemantics {} else Modifier),
            ) {
                if (panes.sidebarVisible) {
                    Row(Modifier.offset(x = panes.railWidth.dp).width((panes.listPaneWidth + panes.listPaneGap).dp).fillMaxHeight()) {
                        Box(Modifier.width(panes.listPaneWidth.dp).fillMaxHeight().background(colors.screen)) {
                            CompositionLocalProvider(
                                LocalLifecycleOwner provides sidebarLifecycleOwner,
                                LocalOnBackPressedDispatcherOwner provides router.homeOwner,
                                LocalThreadBesideList provides projection.detail.lastOrNull()?.let { ((it.route as? GoatRoute.Thread)?.target as? GoatThreadTarget.Existing)?.ref },
                            ) {
                                holder.SaveableStateProvider(HOME_KEY + "-list-" + navigator.selectedTab.route) {
                                    sidebar(navigator.selectedTab)
                                }
                            }
                        }
                        if (panes.listPaneGap == 0f) VerticalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                    }
                }
                Box(
                    Modifier
                        .offset(x = panes.contentStart.dp)
                        .width(panes.contentWidth.dp)
                        .fillMaxHeight()
                        .background(colors.screen)
                        .adaptiveSplitPaneDropTarget(
                            handoff = controller.dragDropHandoff,
                            // Only an open thread takes a drop. A pane that ignores it must not invite one.
                            enabled = projection.overlays.isEmpty() && !railExpanded &&
                                (projection.detail.lastOrNull()?.route as? GoatRoute.Thread)?.target is GoatThreadTarget.Existing,
                        ),
                ) {
                    DetailColumn(navigator, router, holder, projection, panes, hubConnected, newThread, hasOpaqueOverlay, homeContent)
                }
                if (panes.railWidth > 0f) {
                    WorkspaceNavigationRail(
                        compactRail = panes.compactRail,
                        selected = selectedRailDestination(navigator),
                        inboxBadgeCount = inboxBadgeCount,
                        showSettings = navigator.canOpen(GoatRouteName.Settings),
                        newThreadEnabled = hubConnected,
                        onNewThread = newThread,
                        onSelect = { destination ->
                            navigator.resetToRailDestination(destination)
                            controller.revealSidebar()
                        },
                        expanded = railExpanded,
                        onExpandedChange = { railExpanded = it },
                        modifier = if (railExpanded) Modifier.fillMaxSize() else Modifier.width(panes.railWidth.dp).fillMaxHeight(),
                    )
                }
            }
            OverlayLayer(navigator, router, holder, projection.overlays)
        }
    }
}

@Composable
private fun DetailColumn(
    navigator: GoatNavigator,
    router: SplitBackRouter,
    holder: SaveableStateHolder,
    projection: SplitStackProjection,
    panes: AdaptiveWorkspacePanes,
    hubConnected: Boolean,
    newThread: (() -> Unit)?,
    hasOpaqueOverlay: Boolean,
    homeContent: @Composable (WorkspaceTab) -> Unit,
) {
    val top = projection.detail.lastOrNull()
    // A sheet or modal on top takes the gesture; the detail page moves only when it is the top entry.
    val backProgress = if (projection.overlays.isEmpty()) router.popProgress else 0f
    val below = projection.detail.dropLast(1).lastOrNull()
    val shown = remember { PagesOnScreen() }
    val parentLifecycle = LocalLifecycleOwner.current
    val splitHomeOccluded = hasOpaqueOverlay || (top != null && !(backProgress > 0f && below == null))
    val homeDetailLifecycleOwner = rememberClampedSplitLifecycleOwner(parentLifecycle, occluded = splitHomeOccluded)
    Box(Modifier.fillMaxSize()) {
        Box(Modifier.fillMaxSize().then(if (top != null) Modifier.clearAndSetSemantics {} else Modifier)) {
            CompositionLocalProvider(
                LocalLifecycleOwner provides homeDetailLifecycleOwner,
                LocalOnBackPressedDispatcherOwner provides router.homeOwner,
            ) {
                holder.SaveableStateProvider(HOME_KEY + "-" + navigator.selectedTab.route) {
                    SplitHomeDetail(navigator, panes, hubConnected, newThread, homeContent)
                }
            }
        }
        // While the back gesture runs, the page it returns to shows under the moving one, unless it is still leaving after the last push.
        if (top != null && backProgress > 0f && below != null && below.key !in shown) EntryContent(below, navigator, router, holder, fill = true)
        AnimatedContent(
            targetState = top,
            modifier = Modifier.fillMaxSize(),
            contentKey = { it?.key },
            transitionSpec = { detailTransition(initialState, targetState) using null },
            label = "goat-split-detail",
        ) { entry ->
            if (entry != null) {
                shown.Track(entry.key)
                Box(
                    Modifier.fillMaxSize().graphicsLayer {
                        if (entry.key == top?.key && backProgress > 0f) {
                            val scale = 1f - 0.1f * backProgress
                            scaleX = scale
                            scaleY = scale
                            translationX = size.width * 0.05f * backProgress
                        }
                    },
                ) {
                    EntryContent(entry, navigator, router, holder, fill = true)
                }
            }
        }
    }
}

/**
 * Home in the detail column (WorkspaceRootScreen.android.tsx:96-121, HomeRouteScreen.tsx:290-312): the Threads
 * and Bots tabs keep their list in the sidebar and show the empty detail beside it (never duplicating the list
 * in the detail column); Inbox and Library are full-width workspace pages rendered via [homeContent].
 */
@Composable
private fun SplitHomeDetail(
    navigator: GoatNavigator,
    panes: AdaptiveWorkspacePanes,
    hubConnected: Boolean,
    newThread: (() -> Unit)?,
    homeContent: @Composable (WorkspaceTab) -> Unit,
) {
    val tab = navigator.selectedTab
    if (tab != WorkspaceTab.THREADS && tab != WorkspaceTab.BOTS) {
        homeContent(tab)
        return
    }
    val colors = GoatTheme.colors
    // RN openSettings(navigation, "SettingsEnvironmentNew") (HomeRouteScreen.tsx:301-306): Add environment, over the
    // Settings list once that list is registered.
    val addConnection: (() -> Unit)? =
        if (navigator.canOpen(GoatRouteName.SettingsEnvironmentNew)) ({ navigator.openAddEnvironment() }) else null
    Column(Modifier.fillMaxSize().background(colors.screen)) {
        if (!panes.sidebarVisible) {
            Box(
                Modifier
                    .fillMaxWidth()
                    .windowInsetsPadding(WindowInsets.statusBars)
                    .height(GoatTokens.HeaderRowHeight)
                    .padding(horizontal = GoatTokens.HeaderEdgePadding),
                contentAlignment = Alignment.CenterStart,
            ) {
                Text(
                    text = stringResource(if (tab == WorkspaceTab.BOTS) R.string.bots_title else R.string.threads_title),
                    style = MaterialTheme.typography.titleLarge,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
            }
        }
        WorkspaceEmptyDetail(
            kind = if (tab == WorkspaceTab.BOTS) EmptyDetailKind.BOTS else EmptyDetailKind.THREADS,
            hubConnected = hubConnected,
            onAddConnection = addConnection,
            onStartNewTask = newThread.takeIf { !panes.sidebarVisible && tab == WorkspaceTab.THREADS },
        )
    }
}

/** Sheets and full-screen modals above the split (react-native-screens stacks them over the whole window). */
@Composable
private fun OverlayLayer(
    navigator: GoatNavigator,
    router: SplitBackRouter,
    holder: SaveableStateHolder,
    overlays: List<GoatStackEntry>,
) {
    val opaqueIndex = overlays.indexOfLast { it.route.presentation !is GoatRoutePresentation.FormSheet }
    val opaque = overlays.getOrNull(opaqueIndex)
    AnimatedContent(
        targetState = opaque,
        modifier = Modifier.fillMaxSize(),
        contentKey = { it?.key },
        transitionSpec = {
            (if ((targetState?.key ?: 0L) > (initialState?.key ?: 0L)) {
                (slideInVertically { it / 10 } + fadeIn()) togetherWith ExitTransition.KeepUntilTransitionsFinished
            } else {
                EnterTransition.None togetherWith (slideOutVertically { it / 10 } + fadeOut())
            }).using(null)
        },
        label = "goat-split-overlay",
    ) { entry ->
        if (entry != null) {
            val progress = if (entry.key == navigator.stack.lastOrNull()?.key) router.popProgress else 0f
            Box(
                Modifier.fillMaxSize().graphicsLayer {
                    if (progress > 0f) {
                        val scale = 1f - 0.1f * progress
                        scaleX = scale
                        scaleY = scale
                        translationX = size.width * 0.05f * progress
                    }
                },
            ) {
                EntryContent(entry, navigator, router, holder, fill = true)
            }
        }
    }
    val stackTop = navigator.stack.lastOrNull()?.key
    overlays.drop(opaqueIndex + 1).forEach { entry ->
        key(entry.key) {
            GoatDetentSheet(
                presentation = entry.route.presentation as GoatRoutePresentation.FormSheet,
                title = entry.route.title,
                isTop = entry.key == stackTop,
                backProgress = if (entry.key == stackTop) router.popProgress else 0f,
                dismissRequests = router.sheetDismissRequests,
                blocksDismiss = { navigator.removalBlocked(entry.key) },
                onDismissed = { navigator.dismissEntry(entry.key) },
            ) {
                EntryContent(entry, navigator, router, holder, fill = false)
            }
        }
    }
}

@Composable
private fun EntryContent(
    entry: GoatStackEntry,
    navigator: GoatNavigator,
    router: SplitBackRouter,
    holder: SaveableStateHolder,
    fill: Boolean,
) {
    val owner = remember(entry.key) {
        object : ViewModelStoreOwner {
            override val viewModelStore: ViewModelStore = navigator.state.viewModelStore(entry.key)
        }
    }
    CompositionLocalProvider(
        LocalGoatEntryKey provides entry.key,
        LocalViewModelStoreOwner provides owner,
        LocalOnBackPressedDispatcherOwner provides router.ownerFor(entry.key),
    ) {
        holder.SaveableStateProvider(entry.key) {
            if (fill) {
                val inset = if (entry.route.presentation is GoatRoutePresentation.Card) {
                    Modifier.windowInsetsPadding(WindowInsets.statusBars)
                } else {
                    Modifier
                }
                Box(Modifier.fillMaxSize().background(GoatTheme.colors.screen).then(inset)) {
                    navigator.registry.Content(entry.route)
                }
            } else {
                navigator.registry.Content(entry.route)
            }
        }
    }
}

/**
 * In the split, Thread, PullRequest and GoatBot swap the detail without a push animation and Settings has none
 * (android-workspace-navigation.ts:65-69, stackTransitionOptions.ts); other card routes slide inside the column.
 */
private fun detailTransition(initial: GoatStackEntry?, target: GoatStackEntry?): ContentTransform {
    val pushing = (target?.key ?: 0L) > (initial?.key ?: 0L)
    val moving = (if (pushing) target else initial)?.route
    val still = moving == null || moving.name in GoatNavigator.WORKSPACE_PAGES ||
        (moving.presentation as? GoatRoutePresentation.Card)?.animated == false
    val transform = when {
        still -> EnterTransition.None togetherWith ExitTransition.None
        pushing -> slideInHorizontally { it } togetherWith slideOutHorizontally { -it / 4 }
        else -> slideInHorizontally { -it / 4 } togetherWith slideOutHorizontally { it }
    }
    transform.targetContentZIndex = if (pushing) 1f else -1f
    return transform
}

@Composable
private fun rememberClampedSplitLifecycleOwner(
    parent: LifecycleOwner,
    occluded: Boolean,
): LifecycleOwner {
    val owner = remember(parent) {
        SplitPaneLifecycleOwner().also { it.update(parent.lifecycle.currentState, occluded) }
    }
    val latestOccluded by rememberUpdatedState(occluded)
    DisposableEffect(parent, owner) {
        val observer = LifecycleEventObserver { _, _ ->
            owner.update(parent.lifecycle.currentState, latestOccluded)
        }
        parent.lifecycle.addObserver(observer)
        onDispose {
            parent.lifecycle.removeObserver(observer)
            owner.destroy()
        }
    }
    SideEffect { owner.update(parent.lifecycle.currentState, occluded) }
    return owner
}

/** Clamps an occluded split pane (SplitHomeDetail under a detail card, or panes under a modal) to CREATED. */
private class SplitPaneLifecycleOwner : LifecycleOwner {
    private val registry = LifecycleRegistry(this)
    override val lifecycle: Lifecycle get() = registry

    fun update(parent: Lifecycle.State, occluded: Boolean) {
        if (registry.currentState == Lifecycle.State.DESTROYED) return
        val target = if (!occluded || parent < Lifecycle.State.CREATED) parent else minOf(parent, Lifecycle.State.CREATED)
        if (registry.currentState == target) return
        if (target == Lifecycle.State.DESTROYED) destroy() else registry.currentState = target
    }

    fun destroy() {
        if (registry.currentState != Lifecycle.State.INITIALIZED) registry.currentState = Lifecycle.State.DESTROYED
    }
}
