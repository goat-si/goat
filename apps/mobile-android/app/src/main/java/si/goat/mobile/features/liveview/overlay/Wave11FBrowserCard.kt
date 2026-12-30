package si.goat.mobile.features.liveview.overlay

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.Public
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.ViewModelStoreOwner
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserUiState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.features.threads.board.decodeRemoteMachineThreadId
import si.goat.mobile.navigation.LocalGoatNavigator

/** Holds the card's own view model, so its picture feed ends with the card and never outlives a closed tab. */
private class BrowserCardOwner : ViewModelStoreOwner {
    override val viewModelStore = ViewModelStore()
}

private const val MAX_HIDDEN_CARDS = 256

/**
 * The browser cards a person hid with the card's ×, for as long as the app runs. Hiding is local: the tab stays open on its
 * computer, the thread's browser chip still opens Live View, and closing the real tab is only offered there, behind a
 * confirmation and live control access.
 */
internal object BrowserFloatHiddenCards {
    private val hidden = MutableStateFlow<Set<String>>(emptySet())
    val keys: StateFlow<Set<String>> = hidden.asStateFlow()

    private fun key(threadKey: String, tabId: String) = "$threadKey\u0000$tabId"

    fun hide(threadKey: String, tabId: String) = hidden.update { (it + key(threadKey, tabId)).toList().takeLast(MAX_HIDDEN_CARDS).toSet() }

    fun unhideAll(threadKey: String) = hidden.update { existing ->
        val prefix = "$threadKey\u0000"
        existing.filterNotTo(LinkedHashSet()) { it.startsWith(prefix) }
    }

    fun isHidden(keys: Set<String>, threadKey: String, tabId: String): Boolean = key(threadKey, tabId) in keys

    fun hasHiddenTabs(keys: Set<String>, threadKey: String, tabIds: List<String>): Boolean =
        tabIds.any { isHidden(keys, threadKey, it) }

    internal fun resetForTest() = hidden.update { emptySet() }
}

/**
 * Watches [tabId] for its card while the thread is on top and the app is open (RN ThreadBrowserFloat.tsx:60-66,94). Null when
 * nothing streams: no live source, or a thread on another machine, as on RN.
 */
@Composable
internal fun watchBrowserTab(surfaces: Wave11FThreadSurfaces, tabId: String): RemoteBrowserUiState? {
    val source = surfaces.services.remoteBrowserSource ?: return null
    if (decodeRemoteMachineThreadId(surfaces.threadId) != null) return null
    val watchedThread = surfaces.scopedThreadKey
    val owner = remember(source, watchedThread, tabId) { BrowserCardOwner() }
    DisposableEffect(owner) { onDispose { owner.viewModelStore.clear() } }
    val watcher: RemoteBrowserViewModel = viewModel(viewModelStoreOwner = owner, key = "browser-card") {
        RemoteBrowserViewModel(
            client = source.client,
            initialControl = RemoteBrowserControlState(watchedThread, RemoteBrowserSurface.BROWSER, tabId),
            viewOnly = true,
        )
    }
    val focused = wave11fNavigationFocused(LocalGoatNavigator.current.stack, si.goat.mobile.navigation.LocalGoatEntryKey.current)
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(watcher, focused, lifecycle) {
        if (!focused) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            val feed = source.connect(watchedThread, watcher)
            try {
                awaitCancellation()
            } finally {
                feed.close()
            }
        }
    }
    return watcher.uiState.collectAsStateWithLifecycle().value
}

/**
 * The thread's browser card (RN Goat2FloatCard, ThreadBrowserFloat.tsx:102-140): the tab's live picture over a label with the
 * machine; a tap opens the full view. The host never sends page titles or addresses (preview_frames.rs:10), so none show. Its ×
 * only hides the card on this phone ([onHide]); it never closes the page on the computer, where an agent may still use it.
 */
@Composable
internal fun Wave11FBrowserFloatCard(
    card: Wave11FBrowserFloatCardModel,
    live: RemoteBrowserUiState?,
    onOpen: () -> Unit,
    modifier: Modifier = Modifier,
    /** Hides this card for the session. The tab on the computer is left alone. */
    onHide: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val openLabel = stringResource(R.string.w11f_mount_open_live_view)
    val subtitle = formatBrowserFloatSubtitle(stringResource(R.string.w11f_mount_in_goat_browser), card.machine)
    val status = listOfNotNull(subtitle, live?.unavailableMessage?.resolve()).joinToString(". ")
    val icon = if (isBrowserFloatMasked(live?.unavailableReason)) Icons.Rounded.Lock else Icons.Rounded.Public
    // The card sits in the thread's own flow, so an open keyboard leaves it only its label row.
    val showsPicture = WindowInsets.ime.getBottom(LocalDensity.current) == 0
    Surface(
        onClick = onOpen,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier
            .width(BROWSER_FLOAT_WIDTH_DP.dp)
            .semantics {
                contentDescription = openLabel
                stateDescription = status
            },
    ) {
        Column {
            if (showsPicture) {
                BrowserFloatPicture(live, icon)
                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
            }
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .padding(start = 12.dp, end = if (onHide == null) 12.dp else 0.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                // The picture well already shows the lock; the label shows it only when the well is gone.
                Icon(
                    imageVector = if (showsPicture) Icons.Rounded.Public else icon,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(16.dp),
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = stringResource(R.string.w11f_remote_browser),
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = subtitle,
                        style = MaterialTheme.typography.labelSmall,
                        color = colors.foregroundMuted,
                        // RN wraps the machine name (flex-wrap) instead of cutting it.
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (onHide != null) {
                    IconButton(
                        onClick = onHide,
                        modifier = Modifier.size(GoatTokens.MinTouchTarget).testTag("browser-float-hide"),
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.KeyboardArrowDown,
                            contentDescription = stringResource(R.string.hb_browser_hide_preview),
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            }
        }
    }
}

/** The top of the page at full card width, with the agent's cursor; a muted icon while there is no picture to show. */
@Composable
private fun BrowserFloatPicture(live: RemoteBrowserUiState?, emptyIcon: ImageVector) {
    val colors = GoatTheme.colors
    val frame = live?.frame?.takeIf { live.unavailableReason == null }
    val targetWidthPx = with(LocalDensity.current) { BROWSER_FLOAT_WIDTH_DP.dp.roundToPx() }
    var picture by remember { mutableStateOf<ImageBitmap?>(null) }
    LaunchedEffect(frame) {
        picture = if (frame == null) null else withContext(Dispatchers.Default) { decodeBrowserFloatPicture(frame, targetWidthPx) } ?: picture
    }
    Box(
        modifier = Modifier.fillMaxWidth().height(BROWSER_FLOAT_PICTURE_HEIGHT_DP.dp).background(colors.groupedCard),
        contentAlignment = Alignment.Center,
    ) {
        val shown = picture
        if (frame == null || shown == null) {
            Icon(emptyIcon, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(20.dp))
            return@Box
        }
        Image(
            bitmap = shown,
            contentDescription = null,
            contentScale = ContentScale.FillWidth,
            alignment = Alignment.TopCenter,
            modifier = Modifier.fillMaxSize().testTag("browser-float-picture"),
        )
        val point = browserFloatCursorOffset(frame.cursor.takeIf { live.showsCursor }, frame.width, frame.height)
        if (point != null) {
            Box(
                Modifier
                    .align(Alignment.TopStart)
                    .offset(point.first.dp, point.second.dp)
                    .size(8.dp)
                    .background(colors.primary, CircleShape)
                    .border(1.dp, colors.onPrimary, CircleShape),
            )
        }
    }
}
