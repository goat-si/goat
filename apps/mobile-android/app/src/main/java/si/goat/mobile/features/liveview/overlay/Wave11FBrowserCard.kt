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
import androidx.compose.material.icons.rounded.Close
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
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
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
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.launch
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
 * machine; a tap opens the full view. The host never sends page titles or addresses (preview_frames.rs:10), so none show.
 */
@Composable
internal fun Wave11FBrowserFloatCard(
    card: Wave11FBrowserFloatCardModel,
    live: RemoteBrowserUiState?,
    onOpen: () -> Unit,
    modifier: Modifier = Modifier,
    /** Closes the page on its computer, and throws what the computer says when it refuses. */
    onClose: (suspend () -> Unit)? = null,
) {
    val scope = rememberCoroutineScope()
    var closing by remember(card.tabId) { mutableStateOf(false) }
    var closeFailed by remember(card.tabId) { mutableStateOf(false) }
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
            .alpha(if (closing) 0.5f else 1f)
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
                    .padding(start = 12.dp, end = if (onClose == null) 12.dp else 0.dp),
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
                        text = if (closeFailed) stringResource(R.string.b21_a14_close_tab_failed) else subtitle,
                        style = MaterialTheme.typography.labelSmall,
                        color = if (closeFailed) colors.danger else colors.foregroundMuted,
                        // RN wraps the machine name (flex-wrap) instead of cutting it.
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (onClose != null) {
                    IconButton(
                        enabled = !closing,
                        onClick = {
                            closing = true
                            closeFailed = false
                            scope.launch {
                                try {
                                    onClose()
                                } catch (cancelled: CancellationException) {
                                    throw cancelled
                                } catch (_: Exception) {
                                    closeFailed = true
                                } finally {
                                    closing = false
                                }
                            }
                        },
                        modifier = Modifier.size(GoatTokens.MinTouchTarget).testTag("browser-float-close"),
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.Close,
                            contentDescription = stringResource(R.string.b21_a14_close_tab),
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
