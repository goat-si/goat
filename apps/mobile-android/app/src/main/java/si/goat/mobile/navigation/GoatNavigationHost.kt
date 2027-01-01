package si.goat.mobile.navigation

import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.compositionLocalOf
import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedContentTransitionScope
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
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.SaveableStateHolder
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.ViewModelStoreOwner
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.viewmodel.compose.LocalViewModelStoreOwner
import si.goat.mobile.designsystem.theme.GoatTheme

private const val HOME_KEY = "goat-home"

/**
 * Draws RN's Android root stack: Home (the workspace, always composed underneath, as RN keeps it mounted),
 * the topmost card or full-screen modal over it, and the sheets above that. Each entry keeps its
 * rememberSaveable state and its own view models while it is on the stack. Back goes through
 * [GoatBackRouter]: the top entry's own handlers, then a pop of that entry, then Home's handlers; a cancelled
 * predictive back gesture leaves the stack as it was.
 */
@Composable
fun GoatNavigationHost(
    navigator: GoatNavigator,
    modifier: Modifier = Modifier,
    home: @Composable () -> Unit,
) {
    val stack = navigator.stack
    val holder = rememberSaveableStateHolder()
    val lifecycleOwner = LocalLifecycleOwner.current
    val activityBack = checkNotNull(LocalOnBackPressedDispatcherOwner.current) { "GoatNavigationHost needs an activity" }
    val router = remember(navigator, lifecycleOwner) { GoatBackRouter(navigator, lifecycleOwner.lifecycle) }
    DisposableEffect(activityBack, router) {
        activityBack.onBackPressedDispatcher.addCallback(lifecycleOwner, router)
        onDispose { router.remove() }
    }
    SideEffect { router.refreshEnabled() }
    val liveKeys = stack.mapTo(HashSet()) { it.key }
    val composedKeys = remember { HashSet<Long>() }
    LaunchedEffect(liveKeys) {
        (composedKeys - liveKeys).forEach { holder.removeState(it) }
        composedKeys.retainAll(liveKeys)
        composedKeys.addAll(liveKeys)
        router.retain(liveKeys)
    }

    val opaqueIndex = stack.indexOfLast { it.route.presentation !is GoatRoutePresentation.FormSheet }
    val top = stack.getOrNull(opaqueIndex)
    val below = stack.take(opaqueIndex.coerceAtLeast(0)).lastOrNull { it.route.presentation !is GoatRoutePresentation.FormSheet }
    val sheets = stack.drop(opaqueIndex + 1)
    val backProgress = router.popProgress
    val shown = remember { PagesOnScreen() }
    LaunchedEffect(top?.key) { router.poppedByGesture = false }

    // While the back gesture runs, the screen it returns to shows under the moving card.
    // A gesture on a sheet moves only the sheet; the page under it stays put.
    val pageGesture = sheets.isEmpty() && backProgress > 0f
    // Clamp occluded home() to CREATED so retained workspace tabs stop collecting while an opaque
    // card or full-screen modal covers them; unclamp while a predictive back gesture reveals Home.
    val homeOccluded = top != null && !(pageGesture && below == null)
    val homeLifecycleOwner = remember(lifecycleOwner) {
        HomeLifecycleOwner().also { it.update(lifecycleOwner.lifecycle.currentState, homeOccluded) }
    }
    val latestHomeOccluded by rememberUpdatedState(homeOccluded)
    DisposableEffect(lifecycleOwner, homeLifecycleOwner) {
        val observer = LifecycleEventObserver { _, _ ->
            homeLifecycleOwner.update(lifecycleOwner.lifecycle.currentState, latestHomeOccluded)
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
            homeLifecycleOwner.destroy()
        }
    }
    SideEffect { homeLifecycleOwner.update(lifecycleOwner.lifecycle.currentState, homeOccluded) }

    CompositionLocalProvider(LocalGoatNavigator provides navigator, LocalUnsavedForms provides navigator) {
        Box(modifier.fillMaxSize()) {
            // Nothing under an open route or sheet is reachable by TalkBack (pass-3 N1-06).
            Box(Modifier.fillMaxSize().then(if (stack.isNotEmpty()) Modifier.clearAndSetSemantics {} else Modifier)) {
                CompositionLocalProvider(
                    LocalLifecycleOwner provides homeLifecycleOwner,
                    LocalOnBackPressedDispatcherOwner provides router.homeOwner,
                ) {
                    holder.SaveableStateProvider(HOME_KEY) { home() }
                }
            }
            // While it is still sliding out from the last push, it is on screen already.
            if (top != null && pageGesture && below != null && below.key !in shown) {
                EntryContent(below, navigator, holder, router, fill = true)
            }
            AnimatedContent(
                targetState = top,
                modifier = Modifier.fillMaxSize(),
                contentKey = { it?.key },
                transitionSpec = { stackTransition(skip = router.poppedByGesture) },
                label = "goat-stack",
            ) { entry ->
                if (entry != null) {
                    shown.Track(entry.key)
                    Box(
                        Modifier.fillMaxSize().then(if (sheets.isNotEmpty()) Modifier.clearAndSetSemantics {} else Modifier).graphicsLayer {
                            if (entry.key == top?.key && pageGesture) {
                                // Material predictive back for an in-app page: the page shrinks and moves aside.
                                val scale = 1f - 0.1f * backProgress
                                scaleX = scale
                                scaleY = scale
                                translationX = size.width * 0.05f * backProgress
                            }
                        },
                    ) {
                        EntryContent(entry, navigator, holder, router, fill = true)
                    }
                }
            }
            sheets.forEach { entry ->
                key(entry.key) {
                    val isTop = entry.key == stack.last().key
                    GoatDetentSheet(
                        presentation = entry.route.presentation as GoatRoutePresentation.FormSheet,
                        title = entry.route.title,
                        isTop = isTop,
                        backProgress = if (isTop) backProgress else 0f,
                        dismissRequests = router.sheetDismissRequests,
                        blocksDismiss = { navigator.removalBlocked(entry.key) },
                        onDismissed = { navigator.dismissEntry(entry.key) },
                    ) {
                        EntryContent(entry, navigator, holder, router, fill = false)
                    }
                }
            }
        }
    }
}

@Composable
private fun EntryContent(
    entry: GoatStackEntry,
    navigator: GoatNavigator,
    holder: SaveableStateHolder,
    router: GoatBackRouter,
    fill: Boolean,
) {
    val owner = remember(entry.key) {
        object : ViewModelStoreOwner {
            override val viewModelStore: ViewModelStore = navigator.state.viewModelStore(entry.key)
        }
    }
    CompositionLocalProvider(
        LocalViewModelStoreOwner provides owner,
        LocalOnBackPressedDispatcherOwner provides router.ownerFor(entry.key),
        LocalGoatEntryKey provides entry.key,
    ) {
        holder.SaveableStateProvider(entry.key) {
            if (fill) {
                // A pushed card starts below the status bar, as RN's native-stack header does; every card page
                // paints the screen color there. The padding consumes the inset, so a page that pads the status
                // bar itself is not pushed down twice. Full-screen modals (a dark lightbox) and sheets keep theirs.
                val cardInset = if (entry.route.presentation is GoatRoutePresentation.Card) {
                    Modifier.windowInsetsPadding(WindowInsets.statusBars)
                } else {
                    Modifier
                }
                Box(Modifier.fillMaxSize().background(GoatTheme.colors.screen).then(cardInset)) {
                    navigator.registry.Content(entry.route)
                }
            } else {
                navigator.registry.Content(entry.route)
            }
        }
    }
}

/**
 * RN's Android stack transitions (stackTransitionOptions.ts): cards slide, Settings has no animation,
 * full-screen modals fade up from the bottom. A pop finished by the back gesture does not animate again.
 */
private fun AnimatedContentTransitionScope<GoatStackEntry?>.stackTransition(skip: Boolean): ContentTransform {
    val pushing = (targetState?.key ?: 0L) > (initialState?.key ?: 0L)
    val moving = (if (pushing) targetState else initialState)?.route?.presentation
    val none = EnterTransition.None togetherWith ExitTransition.None
    val transform = when {
        skip -> none
        moving is GoatRoutePresentation.Card && !moving.animated -> none
        moving is GoatRoutePresentation.FullScreenModal -> if (pushing) {
            (slideInVertically { it / 10 } + fadeIn()) togetherWith ExitTransition.KeepUntilTransitionsFinished
        } else {
            EnterTransition.None togetherWith (slideOutVertically { it / 10 } + fadeOut())
        }
        pushing -> slideInHorizontally { it } togetherWith slideOutHorizontally { -it / 4 }
        else -> slideInHorizontally { -it / 4 } togetherWith slideOutHorizontally { it }
    }
    transform.targetContentZIndex = if (pushing) 1f else -1f
    return transform.using(null)
}

/** Clamps occluded home() lifecycle to at most CREATED so background workspace collectors pause. */
private class HomeLifecycleOwner : LifecycleOwner {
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

/** The thread shown beside the list on a tablet or an open foldable, so its row is marked. Null where the list fills the window. */
val LocalThreadBesideList = compositionLocalOf<GoatThreadRef?> { null }

/**
 * The pages an AnimatedContent has composed, those that are still sliding out included. The back gesture shows the page below under
 * the finger, and a page may only be composed once: its saved state has one key, and Compose throws when that key is used twice.
 */
internal class PagesOnScreen {
    private val keys = mutableStateMapOf<Long, Unit>()

    operator fun contains(key: Long): Boolean = key in keys

    @Composable
    fun Track(key: Long) = DisposableEffect(key) {
        keys[key] = Unit
        onDispose { keys.remove(key) }
    }
}
