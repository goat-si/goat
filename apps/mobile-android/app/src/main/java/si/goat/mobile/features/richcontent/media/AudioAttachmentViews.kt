package si.goat.mobile.features.richcontent.media

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.AudioFile
import androidx.compose.material.icons.rounded.Pause
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private val INLINE_AUDIO_CARD_MAX_WIDTH = 280.dp
private const val AUDIO_PROGRESS_POLL_MS = 250L

/**
 * Full-screen audio attachment player matching RN `features/files/AudioFilePreview.tsx`.
 * Uses [AudioPlaybackController] backed by `android.media.MediaPlayer` on a temp file, pauses on
 * background, and releases the player and temp file on dispose.
 */
@Composable
internal fun AudioFilePreviewBody(
    bytes: ByteArray,
    fileName: String,
    retryKey: Int,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val dispatchers = LocalAttachmentDispatchers.current

    val controller = remember(context, retryKey) {
        AudioPlaybackController(cacheDir = context.cacheDir)
    }
    val state by controller.state.collectAsStateWithLifecycle()

    LaunchedEffect(controller, bytes, fileName) {
        withContext(dispatchers.io) {
            controller.loadBytes(bytes = bytes, fileName = fileName, autoPlay = false)
        }
    }

    LaunchedEffect(controller, state.isPlaying) {
        while (state.isPlaying) {
            controller.refreshProgress()
            delay(AUDIO_PROGRESS_POLL_MS)
        }
    }

    DisposableEffect(controller) {
        onDispose {
            controller.release()
        }
    }

    DisposableEffect(lifecycleOwner, controller) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_PAUSE || event == Lifecycle.Event.ON_STOP) {
                controller.onBackgrounded()
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
        }
    }

    val playButtonLabel = stringResource(
        when {
            state.playRequested || state.isPlaying -> R.string.fleet_pause
            state.phase == AudioPlaybackPhase.LOADING || state.phase == AudioPlaybackPhase.IDLE -> R.string.common_loading_ellipsis
            else -> R.string.media_audio_play
        },
    )
    val back15sA11y = stringResource(R.string.media_audio_back_15s_a11y)
    val forward15sA11y = stringResource(R.string.media_audio_forward_15s_a11y)

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(20.dp, Alignment.CenterVertically),
    ) {
        Text(
            text = "${formatAudioTimestampMs(state.currentPositionMs)} / ${formatAudioTimestampMs(state.durationMs)}",
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foregroundMuted,
        )

        Row(
            horizontalArrangement = Arrangement.spacedBy(16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            TextButton(
                onClick = { controller.seekBy(-AUDIO_SEEK_STEP_MS) },
                enabled = state.isLoaded,
                modifier = Modifier
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics { contentDescription = back15sA11y },
            ) {
                Text(
                    text = "\u221215s",
                    color = if (state.isLoaded) colors.foreground else colors.foregroundTertiary,
                )
            }

            Button(
                onClick = { controller.togglePlayPause() },
                enabled = state.isLoaded || state.playRequested,
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.secondarySurface,
                    contentColor = colors.onSecondarySurface,
                ),
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text(text = playButtonLabel)
            }

            TextButton(
                onClick = { controller.seekBy(AUDIO_SEEK_STEP_MS) },
                enabled = state.isLoaded,
                modifier = Modifier
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics { contentDescription = forward15sA11y },
            ) {
                Text(
                    text = "+15s",
                    color = if (state.isLoaded) colors.foreground else colors.foregroundTertiary,
                )
            }
        }

        if (state.hasError) {
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(
                    text = stringResource(R.string.media_audio_playback_failed),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foreground,
                    textAlign = TextAlign.Center,
                )
                Button(
                    onClick = onRetry,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.secondarySurface,
                        contentColor = colors.onSecondarySurface,
                    ),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(text = stringResource(R.string.action_try_again))
                }
            }
        }
    }
}

/**
 * Inline audio attachment card for [MessageAttachmentList], matching RN
 * `features/threads/ThreadInlineFilePreview.tsx`.
 *
 * Keeps media buffers unallocated until the user explicitly taps Play, pauses when opening the
 * full attachment screen or leaving the foreground, and releases the temp file and `MediaPlayer`
 * when disposed.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun ThreadInlineFilePreviewCard(
    attachment: MessageAttachmentRef,
    scope: RichContentScope?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val navigator = LocalGoatNavigator.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val dispatchers = LocalAttachmentDispatchers.current
    val coroutineScope = rememberCoroutineScope()

    val controller = remember(context, attachment.attachmentId) {
        AudioPlaybackController(cacheDir = context.cacheDir)
    }
    val state by controller.state.collectAsStateWithLifecycle()
    var sharing by remember(attachment.attachmentId) { mutableStateOf(false) }
    var alertMessage by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(controller, state.isPlaying) {
        while (state.isPlaying) {
            controller.refreshProgress()
            delay(AUDIO_PROGRESS_POLL_MS)
        }
    }

    DisposableEffect(controller) {
        onDispose {
            controller.release()
        }
    }

    DisposableEffect(lifecycleOwner, controller) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_PAUSE || event == Lifecycle.Event.ON_STOP) {
                controller.onBackgrounded()
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
        }
    }

    val canNavigateThreadAttachment = scope != null &&
        !scope.threadId.isNullOrBlank() &&
        navigator.canOpen(GoatRouteName.ThreadAttachment)
    val audioKindLabel = stringResource(R.string.media_studio_kind_audio)
    val subtitle = if (attachment.sizeBytes > 0L) {
        stringResource(R.string.files_subtitle_with_size, audioKindLabel, formatAttachmentSize(attachment.sizeBytes))
    } else {
        audioKindLabel
    }

    val openFullScreen: () -> Unit = {
        controller.pause()
        if (scope != null && !scope.threadId.isNullOrBlank() && navigator.canOpen(GoatRouteName.ThreadAttachment)) {
            navigator.navigate(
                GoatRoute.ThreadAttachment(
                    ref = GoatThreadRef(scope.environmentId, scope.threadId),
                    attachmentId = attachment.attachmentId,
                    fileName = attachment.name,
                    mimeType = attachment.mimeType,
                    sizeBytes = attachment.sizeBytes,
                ),
            )
        }
    }

    val shareFile: () -> Unit = {
        val activeScope = scope
        if (activeScope != null && !sharing) {
            sharing = true
            coroutineScope.launch {
                try {
                    val result = withContext(dispatchers.io) {
                        activeScope.host.loadThreadAttachment(
                            activeScope.environmentId,
                            activeScope.threadId,
                            attachment.attachmentId,
                        )
                    }
                    when (result) {
                        is HostCallResult.Failure -> {
                            alertMessage = result.error.displayMessage
                                ?: context.getString(R.string.media_attachment_unavailable)
                        }
                        is HostCallResult.Success -> {
                            val payload = result.value
                            val shared = withContext(dispatchers.io) {
                                RichContentSharing.shareBytes(
                                    context = context,
                                    fileName = payload.name.ifBlank { attachment.name },
                                    mimeType = payload.mimeType.ifBlank { attachment.mimeType },
                                    bytes = payload.bytes,
                                )
                            }
                            if (!shared) {
                                alertMessage = context.getString(R.string.media_attachment_open_failed)
                            }
                        }
                    }
                } finally {
                    sharing = false
                }
            }
        }
    }

    val togglePlay: () -> Unit = {
        val current = controller.state.value
        when {
            current.isPlaying || current.playRequested -> controller.pause()
            current.isLoaded -> controller.play()
            current.phase == AudioPlaybackPhase.LOADING -> controller.play()
            scope != null -> {
                controller.markExternalLoading(playRequested = true)
                coroutineScope.launch {
                    val result = withContext(dispatchers.io) {
                        scope.host.loadThreadAttachment(
                            scope.environmentId,
                            scope.threadId,
                            attachment.attachmentId,
                        )
                    }
                    when (result) {
                        is HostCallResult.Failure -> controller.markExternalError()
                        is HostCallResult.Success -> {
                            val payload = result.value
                            withContext(dispatchers.io) {
                                controller.loadBytes(
                                    bytes = payload.bytes,
                                    fileName = payload.name.ifBlank { attachment.name },
                                    autoPlay = controller.state.value.playRequested,
                                )
                            }
                        }
                    }
                }
            }
            else -> controller.markExternalError()
        }
    }

    val playing = state.playRequested || state.isPlaying
    val busy = state.phase == AudioPlaybackPhase.LOADING
    val playAccessibilityLabel = stringResource(
        when {
            playing -> R.string.media_audio_pause_a11y
            state.hasError -> R.string.media_audio_retry_a11y
            else -> R.string.media_audio_play_a11y
        },
    )
    val rowA11y = if (canNavigateThreadAttachment) stringResource(R.string.action_open_named, attachment.name) else attachment.name
    val statusText = when {
        state.hasError -> stringResource(R.string.media_audio_unavailable_retry)
        busy -> stringResource(R.string.common_loading_ellipsis)
        else -> "${formatAudioTimestampMs(state.currentPositionMs)} / ${if (state.isLoaded) formatAudioTimestampMs(state.durationMs) else "--:--"}"
    }

    val cardShape = RoundedCornerShape(12.dp)
    Surface(
        shape = cardShape,
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier
            .widthIn(max = INLINE_AUDIO_CARD_MAX_WIDTH)
            .fillMaxWidth()
            .padding(vertical = 2.dp),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 72.dp)
                    .attachmentRowInteraction(
                        canOpen = canNavigateThreadAttachment,
                        tapEnabled = true,
                        canLongPress = scope != null,
                        onOpen = openFullScreen,
                        onLongPress = shareFile,
                    )
                    .padding(12.dp)
                    .semantics { contentDescription = rowA11y },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Box(
                    modifier = Modifier
                        .width(40.dp)
                        .height(48.dp)
                        .clip(RoundedCornerShape(8.dp))
                        .background(colors.groupedCard),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = Icons.Outlined.AudioFile,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(24.dp),
                    )
                }

                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = attachment.name,
                        style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = subtitle,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }

                if (canNavigateThreadAttachment) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(18.dp).testTag(ATTACHMENT_OPEN_CHEVRON_TAG),
                    )
                }
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 56.dp)
                    .padding(start = 12.dp, end = 12.dp, bottom = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Box(
                    contentAlignment = Alignment.Center,
                    modifier = Modifier
                        .size(GoatTokens.MinTouchTarget)
                        .clip(RoundedCornerShape(8.dp))
                        .background(colors.groupedCard)
                        .clickable(role = Role.Button, onClick = togglePlay)
                        .semantics { contentDescription = playAccessibilityLabel },
                ) {
                    Icon(
                        imageVector = if (playing) Icons.Rounded.Pause else Icons.Rounded.PlayArrow,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(20.dp),
                    )
                }

                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(4.dp)
                            .clip(RoundedCornerShape(2.dp))
                            .background(colors.groupedCard)
                            .semantics {
                                progressBarRangeInfo = ProgressBarRangeInfo(
                                    current = state.currentPositionMs.toFloat(),
                                    range = 0f..state.durationMs.coerceAtLeast(0).toFloat(),
                                )
                            },
                    ) {
                        Box(
                            modifier = Modifier
                                .fillMaxHeight()
                                .fillMaxWidth(state.progressFraction)
                                .background(colors.foregroundMuted),
                        )
                    }
                    Text(
                        text = statusText,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }

    alertMessage?.let { message ->
        AlertDialog(
            onDismissRequest = { alertMessage = null },
            title = { Text(stringResource(R.string.media_attachment_open_failed_title)) },
            text = { Text(message) },
            confirmButton = {
                TextButton(onClick = { alertMessage = null }) {
                    Text(stringResource(R.string.action_ok))
                }
            },
        )
    }
}
