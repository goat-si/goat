package si.goat.mobile.features.richcontent.media

import android.content.Intent
import android.media.MediaMetadataRetriever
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
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.designsystem.theme.GoatTokens
import java.io.File
import kotlin.math.roundToInt

internal const val VIDEO_CACHE_FOLDER: String = "rich-content-video"

private const val MIN_INLINE_VIDEO_ASPECT_RATIO = 9f / 16f
private const val MAX_INLINE_VIDEO_ASPECT_RATIO = 16f / 9f
private const val DEFAULT_INLINE_VIDEO_ASPECT_RATIO = 16f / 9f
private const val MAX_INLINE_VIDEO_WIDTH = 480
private const val MAX_INLINE_VIDEO_HEIGHT = 360
private val MESSAGE_INLINE_VIDEO_WIDTH = 224.dp

/** RN `clampVideoAspectRatio` (`components/MediaVideoPlayer.tsx:219-224`). */
fun clampVideoAspectRatio(ratio: Float?): Float {
    if (ratio == null || !ratio.isFinite() || ratio <= 0f) {
        return DEFAULT_INLINE_VIDEO_ASPECT_RATIO
    }
    return ratio.coerceIn(MIN_INLINE_VIDEO_ASPECT_RATIO, MAX_INLINE_VIDEO_ASPECT_RATIO)
}

/** RN `resolveInlineVideoMaxWidth` (`components/MediaVideoPlayer.tsx:226-228`). */
fun resolveInlineVideoMaxWidth(aspectRatio: Float): Int {
    val safeRatio = clampVideoAspectRatio(aspectRatio)
    return minOf(MAX_INLINE_VIDEO_WIDTH, (MAX_INLINE_VIDEO_HEIGHT * safeRatio).roundToInt())
}

/** Display phase for an inline video attachment card. */
enum class InlineVideoPhase {
    POSTER,
    LOADING,
    PLAYING,
    ERROR,
}

data class InlineVideoState(
    val phase: InlineVideoPhase = InlineVideoPhase.POSTER,
    val videoFile: File? = null,
    val directUri: String? = null,
    val aspectRatio: Float = DEFAULT_INLINE_VIDEO_ASPECT_RATIO,
)

/**
 * Manages temp video file preparation and cleanup for [ThreadInlineVideoCard].
 *
 * File creation owns its candidate temp file in `try`/`finally` until ownership is atomically
 * handed over under [stateLock]. All state transitions and [release] serialize on [stateLock], so
 * a concurrent [release] during write or metadata probe can never publish `PLAYING` or leak the
 * temp file.
 */
internal class InlineVideoController(
    private val cacheDir: File,
    private val fileWriter: MediaTempFileWriter? = null,
    private val aspectRatioProber: ((File) -> Float?)? = null,
) {
    private val stateLock = Any()
    private val _state = MutableStateFlow(InlineVideoState())
    val state: StateFlow<InlineVideoState> = _state.asStateFlow()

    @Volatile
    private var released: Boolean = false
    @Volatile
    private var loadGeneration: Int = 0
    private var ownedVideoFile: File? = null

    fun tryMarkLoading(): Boolean {
        val (started, staleFile) = synchronized(stateLock) {
            if (released || _state.value.phase == InlineVideoPhase.LOADING) {
                return@synchronized false to null
            }
            loadGeneration++
            val previous = takeOwnedFileLocked()
            _state.value = _state.value.copy(phase = InlineVideoPhase.LOADING, videoFile = null, directUri = null)
            true to previous
        }
        staleFile?.let { runCatching { it.delete() } }
        return started
    }

    fun markLoading() {
        val staleFile = synchronized(stateLock) {
            if (released) return
            loadGeneration++
            val previous = takeOwnedFileLocked()
            _state.value = _state.value.copy(phase = InlineVideoPhase.LOADING, videoFile = null, directUri = null)
            previous
        }
        staleFile?.let { runCatching { it.delete() } }
    }

    fun onDirectUriReady(uri: String) {
        val staleFile = synchronized(stateLock) {
            if (released) return
            loadGeneration++
            val previous = takeOwnedFileLocked()
            if (uri.isBlank()) {
                _state.value = _state.value.copy(
                    phase = InlineVideoPhase.ERROR,
                    videoFile = null,
                    directUri = null,
                )
            } else {
                _state.value = InlineVideoState(
                    phase = InlineVideoPhase.PLAYING,
                    videoFile = null,
                    directUri = uri,
                    aspectRatio = _state.value.aspectRatio,
                )
            }
            previous
        }
        staleFile?.let { runCatching { it.delete() } }
    }

    fun onBytesLoaded(bytes: ByteArray, fileName: String, probedAspectRatio: Float? = null) {
        val (generation, staleFile) = synchronized(stateLock) {
            if (released) return
            val nextGen = ++loadGeneration
            val previous = takeOwnedFileLocked()
            if (bytes.isEmpty()) {
                _state.value = _state.value.copy(
                    phase = InlineVideoPhase.ERROR,
                    videoFile = null,
                )
                return@synchronized -1 to previous
            }
            nextGen to previous
        }
        staleFile?.let { runCatching { it.delete() } }
        if (generation < 0) return

        var ownedFile: File? = null
        var replacedFile: File? = null
        try {
            val candidate = createMediaTempFilePath(
                cacheDir = cacheDir,
                folderName = VIDEO_CACHE_FOLDER,
                fileName = fileName,
                fallbackName = "video.mp4",
            )
            ownedFile = candidate
            val writeCompleted = if (fileWriter != null) {
                fileWriter.invoke(candidate, bytes)
                true
            } else {
                writeMediaTempBytes(
                    target = candidate,
                    bytes = bytes,
                    isAborted = { released || generation != loadGeneration },
                )
            }
            if (!writeCompleted) return

            val stillCurrent = synchronized(stateLock) { !released && generation == loadGeneration }
            if (!stillCurrent) return

            val probed = probedAspectRatio ?: try {
                aspectRatioProber?.invoke(candidate) ?: probeVideoAspectRatio(candidate)
            } catch (t: Throwable) {
                if (t is CancellationException || t is Error) throw t
                null
            }
            val aspect = clampVideoAspectRatio(probed)

            synchronized(stateLock) {
                if (released || generation != loadGeneration) {
                    return
                }
                replacedFile = takeOwnedFileLocked()
                ownedVideoFile = candidate
                ownedFile = null
                _state.value = InlineVideoState(
                    phase = InlineVideoPhase.PLAYING,
                    videoFile = candidate,
                    directUri = null,
                    aspectRatio = aspect,
                )
            }
        } catch (t: Throwable) {
            if (t is CancellationException || t is Error) {
                throw t
            }
            synchronized(stateLock) {
                if (!released && generation == loadGeneration) {
                    _state.value = _state.value.copy(
                        phase = InlineVideoPhase.ERROR,
                        videoFile = null,
                        directUri = null,
                    )
                }
            }
        } finally {
            ownedFile?.let { orphan -> runCatching { orphan.delete() } }
            replacedFile?.let { old -> runCatching { old.delete() } }
        }
    }

    fun markError() {
        val staleFile = synchronized(stateLock) {
            if (released) return
            loadGeneration++
            val previous = takeOwnedFileLocked()
            _state.value = _state.value.copy(
                phase = InlineVideoPhase.ERROR,
                videoFile = null,
                directUri = null,
            )
            previous
        }
        staleFile?.let { runCatching { it.delete() } }
    }

    fun release() {
        val staleFile = synchronized(stateLock) {
            if (released) return
            released = true
            loadGeneration++
            val previous = takeOwnedFileLocked()
            _state.value = InlineVideoState(phase = InlineVideoPhase.POSTER, videoFile = null, directUri = null)
            previous
        }
        staleFile?.let { runCatching { it.delete() } }
    }

    private fun takeOwnedFileLocked(): File? {
        val current = ownedVideoFile
        ownedVideoFile = null
        return current
    }

    private fun probeVideoAspectRatio(file: File): Float? = runCatching {
        val retriever = MediaMetadataRetriever()
        try {
            retriever.setDataSource(file.absolutePath)
            val width = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH)
                ?.toFloatOrNull() ?: return@runCatching null
            val height = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT)
                ?.toFloatOrNull() ?: return@runCatching null
            val rotation = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_ROTATION)
                ?.toIntOrNull() ?: 0
            if (width <= 0f || height <= 0f) return@runCatching null
            if (rotation == 90 || rotation == 270) height / width else width / height
        } finally {
            runCatching { retriever.release() }
        }
    }.getOrNull()
}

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
    ThreadInlineVideoPlayerCard(
        cacheKey = "att:${attachment.attachmentId}",
        displayName = attachment.name,
        mimeType = attachment.mimeType,
        canPlay = scope != null,
        directRemoteUrl = null,
        loadHostPayload = {
            val activeScope = scope ?: return@ThreadInlineVideoPlayerCard null
            activeScope.host.loadThreadAttachment(
                activeScope.environmentId,
                activeScope.threadId,
                attachment.attachmentId,
            )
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
    ThreadInlineVideoPlayerCard(
        cacheKey = "md:${scope?.environmentId.orEmpty()}:${scope?.threadId.orEmpty()}:$source",
        displayName = label,
        mimeType = mimeType,
        canPlay = isDirect || scope != null,
        directRemoteUrl = if (isDirect) source else null,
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
                                .semantics { contentDescription = "Open fullscreen video $displayName" },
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
