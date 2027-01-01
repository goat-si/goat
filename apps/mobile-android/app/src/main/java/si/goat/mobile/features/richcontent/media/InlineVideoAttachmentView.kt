package si.goat.mobile.features.richcontent.media

import android.content.Intent
import android.net.Uri
import android.widget.MediaController
import android.widget.VideoView
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Fullscreen
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.media.DirectDiskRichMediaHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.designsystem.l10n.describedAs
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.designsystem.theme.GoatTokens
import java.io.File

private val MESSAGE_INLINE_VIDEO_WIDTH = 224.dp

/**
 * Inline video attachment card for [MessageAttachmentList], matching RN
 * `MessageAttachments.tsx:168-176` + `ThreadMarkdownVideo` + `MediaVideoPlayer.tsx`.
 *
 * Shows a black rounded-10dp poster tile (max 224dp wide, aspect clamped to 9:16..16:9) with a
 * centered Play badge and bottom-right filename pill. Tapping Play downloads the attachment bytes
 * to a temp file and mounts `android.widget.VideoView` with `MediaController` inside `AndroidView`.
 */
@Composable
internal fun ThreadInlineVideoCard(
    attachment: MessageAttachmentRef,
    scope: RichContentScope?,
    modifier: Modifier = Modifier,
) {
    val directHost = (scope?.host as? DirectDiskRichMediaHost)?.takeIf { attachment.localUri == null }
    val context = LocalContext.current
    ThreadInlineVideoPlayerCard(
        cacheKey = "att:${attachment.attachmentId}",
        displayName = attachment.name,
        mimeType = attachment.mimeType,
        canPlay = scope != null,
        directRemoteUrl = null,
        directDiskFetch = if (scope != null && directHost != null) {
            { sink ->
                directHost.fetchThreadAttachmentToFile(
                    scope.environmentId,
                    scope.threadId,
                    attachment.attachmentId,
                    sink,
                )
            }
        } else {
            null
        },
        loadHostPayload = {
            val activeScope = scope ?: return@ThreadInlineVideoPlayerCard null
            activeScope.loadAttachment(context, attachment)
        },
        modifier = modifier,
    )
}

@Composable
internal fun ThreadInlineMarkdownVideoCardImpl(
    source: String,
    label: String,
    mimeType: String,
    scope: RichContentScope?,
    modifier: Modifier = Modifier,
) {
    val isDirect = isDirectRemoteVideoUrl(source)
    val directHost = scope?.host as? DirectDiskRichMediaHost
    ThreadInlineVideoPlayerCard(
        cacheKey = "md:${scope?.environmentId.orEmpty()}:${scope?.threadId.orEmpty()}:$source",
        displayName = label,
        mimeType = mimeType,
        canPlay = isDirect || scope != null,
        directRemoteUrl = if (isDirect) source else null,
        directDiskFetch = if (!isDirect && scope != null && directHost != null) {
            { sink ->
                directHost.fetchThreadImageToFile(
                    scope.environmentId,
                    scope.threadId,
                    source,
                    sink,
                )
            }
        } else {
            null
        },
        loadHostPayload = {
            val activeScope = scope ?: return@ThreadInlineVideoPlayerCard null
            activeScope.host.loadThreadImage(
                activeScope.environmentId,
                activeScope.threadId,
                source,
            )
        },
        modifier = modifier,
    )
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ThreadInlineVideoPlayerCard(
    cacheKey: String,
    displayName: String,
    mimeType: String,
    canPlay: Boolean,
    directRemoteUrl: String?,
    directDiskFetch: (suspend (File) -> HostCallResult<Pair<String, String>>)?,
    loadHostPayload: suspend () -> HostCallResult<si.goat.mobile.core.media.HostMediaPayload>?,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val dispatchers = LocalAttachmentDispatchers.current
    val coroutineScope = rememberCoroutineScope()

    val controller = remember(context, cacheKey) {
        InlineVideoController(cacheDir = context.cacheDir)
    }
    val state by controller.state.collectAsStateWithLifecycle()
    var videoViewRef by remember { mutableStateOf<VideoView?>(null) }
    var sharing by remember(cacheKey) { mutableStateOf(false) }
    var alertMessage by remember { mutableStateOf<String?>(null) }
    var fullscreenOpen by remember(cacheKey) { mutableStateOf(false) }
    var fullscreenStartMs by remember(cacheKey) { mutableIntStateOf(0) }
    var resumePositionMs by remember(cacheKey) { mutableIntStateOf(0) }

    DisposableEffect(controller) {
        onDispose {
            runCatching { videoViewRef?.stopPlayback() }
            videoViewRef = null
            controller.release()
        }
    }

    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_PAUSE || event == Lifecycle.Event.ON_STOP) {
                runCatching {
                    val view = videoViewRef
                    if (view != null && view.isPlaying) {
                        view.pause()
                    }
                }
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
        }
    }

    val startPlayback: () -> Unit = {
        if (!canPlay) {
            controller.markError()
        } else if (controller.tryMarkLoading()) {
            if (!directRemoteUrl.isNullOrBlank()) {
                if (isDirectRemoteVideoUrl(directRemoteUrl)) {
                    controller.onDirectUriReady(directRemoteUrl)
                } else {
                    controller.markError()
                }
            } else if (directDiskFetch != null) {
                coroutineScope.launch {
                    withContext(dispatchers.io) {
                        controller.loadViaDirectDisk(
                            fileName = displayName,
                            writeToSink = directDiskFetch,
                        )
                    }
                }
            } else {
                coroutineScope.launch {
                    val result = withContext(dispatchers.io) { loadHostPayload() }
                    when (result) {
                        null, is HostCallResult.Failure -> controller.markError()
                        is HostCallResult.Success -> {
                            val payload = result.value
                            withContext(dispatchers.io) {
                                controller.onBytesLoaded(
                                    bytes = payload.bytes,
                                    fileName = payload.name.ifBlank { displayName },
                                )
                            }
                        }
                    }
                }
            }
        }
    }

    val shareVideo: () -> Unit = {
        if (!sharing && canPlay) {
            if (!directRemoteUrl.isNullOrBlank()) {
                val shareIntent = Intent(Intent.ACTION_SEND).apply {
                    type = "text/plain"
                    putExtra(Intent.EXTRA_TEXT, directRemoteUrl)
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                }
                runCatching { context.startActivity(Intent.createChooser(shareIntent, displayName).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
                    .onFailure { alertMessage = context.getString(R.string.media_attachment_open_failed) }
            } else {
                sharing = true
                coroutineScope.launch {
                    try {
                        val result = withContext(dispatchers.io) { loadHostPayload() }
                        when (result) {
                            null -> alertMessage = context.getString(R.string.media_attachment_unavailable)
                            is HostCallResult.Failure -> {
                                alertMessage = result.error.displayMessage
                                    ?: context.getString(R.string.media_attachment_unavailable)
                            }
                            is HostCallResult.Success -> {
                                val payload = result.value
                                val shared = withContext(dispatchers.io) {
                                    RichContentSharing.shareBytes(
                                        context = context,
                                        fileName = payload.name.ifBlank { displayName },
                                        mimeType = payload.mimeType.ifBlank { mimeType },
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
    }

    val containerShape = RoundedCornerShape(10.dp)
    Box(
        modifier = modifier
            .padding(vertical = 4.dp)
            .widthIn(max = MESSAGE_INLINE_VIDEO_WIDTH)
            .fillMaxWidth()
            .aspectRatio(state.aspectRatio)
            .clip(containerShape)
            .background(Color.Black),
        contentAlignment = Alignment.Center,
    ) {
        when (state.phase) {
            InlineVideoPhase.POSTER -> {
                val playNamedA11y = stringResource(R.string.media_video_play_named_a11y, displayName)
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .combinedClickable(
                            enabled = canPlay,
                            role = Role.Button,
                            onClick = startPlayback,
                            onLongClick = shareVideo,
                        )
                        .semantics { contentDescription = playNamedA11y },
                    contentAlignment = Alignment.Center,
                ) {
                    Box(
                        modifier = Modifier
                            .size(GoatTokens.MinTouchTarget)
                            .clip(CircleShape)
                            .background(Color.Black.copy(alpha = 0.6f)),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.PlayArrow,
                            contentDescription = null,
                            tint = Color.White,
                            modifier = Modifier.size(28.dp),
                        )
                    }
                    Text(
                        text = displayName,
                        style = MaterialTheme.typography.labelSmall,
                        color = Color.White,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier
                            .align(Alignment.BottomEnd)
                            .padding(8.dp)
                            .clip(RoundedCornerShape(4.dp))
                            .background(Color.Black.copy(alpha = 0.6f))
                            .padding(horizontal = 8.dp, vertical = 4.dp),
                    )
                }
            }

            InlineVideoPhase.LOADING -> {
                val loadingVideoA11y = stringResource(R.string.media_video_loading_a11y)
                CircularProgressIndicator(
                    color = Color.White,
                    strokeWidth = 2.dp,
                    modifier = Modifier
                        .size(28.dp)
                        .semantics { contentDescription = loadingVideoA11y },
                )
            }

            InlineVideoPhase.PLAYING -> {
                val file = state.videoFile
                val direct = state.directUri
                val sourceTag = file?.absolutePath ?: direct
                if (sourceTag != null) {
                    Box(modifier = Modifier.fillMaxSize()) {
                        if (!fullscreenOpen) {
                            AndroidView(
                                modifier = Modifier.fillMaxSize(),
                                factory = { ctx ->
                                    VideoView(ctx).apply {
                                        val mediaController = MediaController(ctx)
                                        mediaController.setAnchorView(this)
                                        setMediaController(mediaController)
                                        setOnPreparedListener { mp ->
                                            mp.isLooping = false
                                            if (resumePositionMs > 0) seekTo(resumePositionMs)
                                            start()
                                        }
                                        setOnErrorListener { _, _, _ ->
                                            controller.markError()
                                            true
                                        }
                                        tag = sourceTag
                                        if (file != null) {
                                            setVideoPath(file.absolutePath)
                                        } else if (direct != null) {
                                            setVideoURI(Uri.parse(direct))
                                        }
                                        videoViewRef = this
                                    }
                                },
                                update = { view ->
                                    if (view.tag != sourceTag) {
                                        view.tag = sourceTag
                                        if (file != null) {
                                            view.setVideoPath(file.absolutePath)
                                        } else if (direct != null) {
                                            view.setVideoURI(Uri.parse(direct))
                                        }
                                    }
                                },
                                onRelease = { view ->
                                    runCatching {
                                        view.setMediaController(null)
                                        view.stopPlayback()
                                    }
                                    if (videoViewRef === view) videoViewRef = null
                                },
                            )
                        }
                        Box(
                            modifier = Modifier
                                .align(Alignment.TopEnd)
                                .padding(6.dp)
                                .size(GoatTokens.MinTouchTarget)
                                .clip(CircleShape)
                                .background(Color.Black.copy(alpha = 0.55f))
                                .clickable(role = Role.Button) {
                                    val pos = runCatching { videoViewRef?.currentPosition?.coerceAtLeast(0) }.getOrNull() ?: 0
                                    runCatching { videoViewRef?.pause() }
                                    fullscreenStartMs = pos
                                    fullscreenOpen = true
                                }
                                .describedAs(stringResource(R.string.label_open_video, displayName)),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.Fullscreen,
                                contentDescription = null,
                                tint = Color.White,
                                modifier = Modifier.size(20.dp),
                            )
                        }
                    }
                }
            }

            InlineVideoPhase.ERROR -> {
                val retryVideoA11y = stringResource(R.string.media_video_retry_a11y)
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(horizontal = 16.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically),
                ) {
                    Text(
                        text = stringResource(R.string.media_video_unavailable),
                        style = MaterialTheme.typography.bodySmall,
                        color = Color.White.copy(alpha = 0.8f),
                        textAlign = TextAlign.Center,
                    )
                    TextButton(
                        onClick = startPlayback,
                        modifier = Modifier
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .semantics { contentDescription = retryVideoA11y },
                    ) {
                        Text(text = stringResource(R.string.action_retry), color = Color.White)
                    }
                }
            }
        }
    }

    if (fullscreenOpen && (state.videoFile != null || !state.directUri.isNullOrBlank())) {
        InlineVideoFullscreenDialog(
            file = state.videoFile,
            directUri = state.directUri,
            title = displayName,
            initialPositionMs = fullscreenStartMs,
            onDismiss = { returnedPos ->
                resumePositionMs = returnedPos
                fullscreenOpen = false
            },
            onError = {
                fullscreenOpen = false
                controller.markError()
            },
        )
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
