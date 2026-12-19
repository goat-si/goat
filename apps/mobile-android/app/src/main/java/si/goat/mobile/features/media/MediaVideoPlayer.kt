package si.goat.mobile.features.media

import android.net.Uri
import android.widget.VideoView
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Pause
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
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
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.io.File
import kotlin.math.roundToLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.MediaHostCalls
import si.goat.mobile.core.MediaLibraryItem

private sealed interface ResolvedVideoSource {
    data class DirectUri(val uri: Uri) : ResolvedVideoSource
    data class CachedFile(val file: File) : ResolvedVideoSource
}

/**
 * Framework-only (`android.widget.VideoView`) video player for fullscreen Media Viewer,
 * matching RN `MediaVideoPlayer.tsx` controls, copy, lifecycle pause, and bounded cache cleanup.
 */
@Composable
internal fun MediaVideoPlayerView(
    item: MediaLibraryItem,
    url: String,
    active: Boolean,
    environmentId: String,
    hostCalls: MediaHostCalls,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val currentActive by rememberUpdatedState(active)

    var state by remember(item.id, url) {
        mutableStateOf(MediaVideoPlaybackState.initial(item.durationMs))
    }
    var hasBeenActive by remember(item.id, url) { mutableStateOf(active) }
    if (active && !hasBeenActive) {
        hasBeenActive = true
    }
    var videoAspect by remember(item.id, url) {
        mutableFloatStateOf(mediaAspect(item.aspectRatio, item.width, item.height))
    }
    var resolvedSource by remember(item.id, url) { mutableStateOf<ResolvedVideoSource?>(null) }

    val holder = remember(item.id, url) { VideoViewResourceHolder() }

    if (!hasBeenActive) {
        Box(
            modifier = modifier
                .fillMaxSize()
                .background(Color.Black),
        )
        return
    }

    fun pauseLivePlayer() {
        val view = holder.videoView ?: return
        runCatching {
            if (view.isPlaying) view.pause()
        }
    }

    fun applyPlaybackToggle() {
        val next = state.onTogglePlayPause(active = currentActive)
        state = next
        val view = holder.videoView ?: return
        runCatching {
            if (next.isPlaying) {
                if (!view.isPlaying) view.start()
            } else {
                if (view.isPlaying) view.pause()
            }
        }.onFailure {
            state = state.onError()
        }
    }

    // Pause when swiping away from this pager page (matches RN `paused={!props.active}`).
    LaunchedEffect(active) {
        if (!active) {
            state = state.onActiveChanged(active = false)
            pauseLivePlayer()
        }
    }

    // Pause on lifecycle ON_PAUSE and release VideoView + delete temp cache file on dispose.
    DisposableEffect(lifecycleOwner, holder) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_PAUSE || event == Lifecycle.Event.ON_STOP) {
                state = state.onLifecyclePause()
                pauseLivePlayer()
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
            holder.releaseAll()
        }
    }

    // Resolve source (direct URI or bounded host byte cache file under context.cacheDir).
    LaunchedEffect(item.id, url, state.attempt) {
        resolvedSource = null
        holder.stopAndClearCache()
        val nextSource = if (isDirectPlayableVideoUrl(url)) {
            ResolvedVideoSource.DirectUri(Uri.parse(url.trim()))
        } else {
            var createdFile: File? = null
            val fetched = try {
                withContext(Dispatchers.IO) {
                    when (val res = hostCalls.openMediaStream(environmentId, url)) {
                        is CoreValueResult.Success -> cacheHostVideoStream(
                            cacheRoot = context.cacheDir,
                            fileName = item.fileName,
                            body = res.value,
                            maxBytes = MAX_VIDEO_CACHE_BYTES,
                        ).also { result ->
                            createdFile = result.getOrNull()
                        }
                        is CoreValueResult.Failure -> Result.failure(IllegalStateException(res.message))
                    }
                }
            } catch (ce: CancellationException) {
                deleteVideoCacheFile(createdFile)
                throw ce
            } catch (error: Throwable) {
                // A host call or file error shows "Video unavailable" with Retry; it never escapes the effect.
                Result.failure(error)
            }
            val file = fetched.getOrElse {
                deleteVideoCacheFile(createdFile)
                state = state.onError()
                return@LaunchedEffect
            }
            holder.cachedFile = file
            ResolvedVideoSource.CachedFile(file)
        }
        resolvedSource = nextSource
    }

    // Track current playback position while playing.
    LaunchedEffect(state.isPlaying, state.status) {
        if (!state.isPlaying || state.status != MediaVideoLoadStatus.READY) return@LaunchedEffect
        while (state.isPlaying && state.status == MediaVideoLoadStatus.READY) {
            val pos = runCatching { holder.videoView?.currentPosition?.toLong() }.getOrNull()
            if (pos != null) {
                state = state.onPositionUpdated(pos)
            }
            delay(250L)
        }
    }

    BoxWithConstraints(
        modifier = modifier
            .fillMaxSize()
            .background(Color.Black),
        contentAlignment = Alignment.Center,
    ) {
        val stageAspect = if (maxHeight > 0.dp) maxWidth / maxHeight else 1f
        val videoFrameModifier = if (videoAspect >= stageAspect) {
            Modifier.fillMaxWidth().aspectRatio(videoAspect)
        } else {
            Modifier.fillMaxHeight().aspectRatio(videoAspect, matchHeightConstraintsFirst = true)
        }

        val currentSource = resolvedSource
        if (currentSource != null) {
            AndroidView(
                factory = { ctx ->
                    VideoView(ctx).apply {
                        holder.videoView = this
                        setOnPreparedListener { mp ->
                            if (holder.videoView !== this) return@setOnPreparedListener
                            val w = runCatching { mp.videoWidth }.getOrDefault(0)
                            val h = runCatching { mp.videoHeight }.getOrDefault(0)
                            if (w > 0 && h > 0) {
                                videoAspect = (w.toFloat() / h.toFloat()).coerceIn(0.25f, 4f)
                            }
                            val dur = runCatching { mp.duration.toLong() }.getOrDefault(0L)
                            val next = state.onPrepared(durationMs = dur, active = currentActive)
                            state = next
                            runCatching {
                                if (next.isPlaying) {
                                    start()
                                } else {
                                    seekTo(1)
                                }
                            }
                        }
                        setOnCompletionListener {
                            if (holder.videoView !== this) return@setOnCompletionListener
                            state = state.onCompleted()
                            runCatching { seekTo(0) }
                        }
                        setOnErrorListener { _, _, _ ->
                            if (holder.videoView !== this) return@setOnErrorListener true
                            state = state.onError()
                            true
                        }
                    }
                },
                update = { view ->
                    holder.videoView = view
                    val sourceKey = when (currentSource) {
                        is ResolvedVideoSource.DirectUri -> "uri:${currentSource.uri}#${state.attempt}"
                        is ResolvedVideoSource.CachedFile -> "file:${currentSource.file.absolutePath}#${state.attempt}"
                    }
                    if (holder.boundSourceKey != sourceKey) {
                        holder.boundSourceKey = sourceKey
                        val bound = runCatching {
                            when (currentSource) {
                                is ResolvedVideoSource.DirectUri -> view.setVideoURI(currentSource.uri)
                                is ResolvedVideoSource.CachedFile -> view.setVideoPath(currentSource.file.absolutePath)
                            }
                        }
                        if (bound.isFailure) {
                            state = state.onError()
                        }
                    }
                },
                onRelease = { view ->
                    runCatching { view.stopPlayback() }
                    if (holder.videoView === view) {
                        holder.videoView = null
                        holder.boundSourceKey = null
                    }
                },
                modifier = videoFrameModifier.clickable(enabled = state.status == MediaVideoLoadStatus.READY) {
                    applyPlaybackToggle()
                },
            )
        }

        when (state.status) {
            MediaVideoLoadStatus.ERROR -> {
                val retryVideoA11y = stringResource(R.string.a8_media_video_retry)
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .background(Color.Black)
                        .padding(horizontal = 16.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Text(
                        text = stringResource(R.string.a8_media_video_unavailable),
                        style = MaterialTheme.typography.bodyMedium,
                        color = Color.White.copy(alpha = 0.8f),
                        textAlign = TextAlign.Center,
                    )
                    Box(
                        modifier = Modifier
                            .heightIn(min = 44.dp)
                            .clip(CircleShape)
                            .clickable(role = Role.Button) { state = state.onRetry() }
                            .semantics { contentDescription = retryVideoA11y }
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = stringResource(R.string.a8_media_retry),
                            style = MaterialTheme.typography.bodyMedium,
                            color = Color.White,
                        )
                    }
                }
            }
            MediaVideoLoadStatus.LOADING -> {
                val loadingVideo = stringResource(R.string.a8_media_video_loading)
                Text(
                    text = loadingVideo,
                    style = MaterialTheme.typography.bodyMedium,
                    color = Color.White.copy(alpha = 0.8f),
                    modifier = Modifier.semantics { contentDescription = loadingVideo },
                )
            }
            MediaVideoLoadStatus.READY -> {
                val playPauseA11y = stringResource(
                    if (state.isPlaying) R.string.a8_media_video_pause else R.string.a8_media_video_play,
                )
                Surface(
                    shape = CircleShape,
                    color = Color.Black.copy(alpha = 0.65f),
                    border = BorderStroke(1.dp, Color.White.copy(alpha = 0.25f)),
                    modifier = Modifier
                        .size(64.dp)
                        .clip(CircleShape)
                        .clickable(role = Role.Button) { applyPlaybackToggle() }
                        .semantics { contentDescription = playPauseA11y },
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Icon(
                            imageVector = if (state.isPlaying) Icons.Rounded.Pause else Icons.Rounded.PlayArrow,
                            contentDescription = null,
                            tint = Color.White,
                            modifier = Modifier.size(32.dp),
                        )
                    }
                }

                if (state.durationMs > 0L) {
                    Row(
                        modifier = Modifier
                            .align(Alignment.BottomCenter)
                            .fillMaxWidth()
                            .background(Color.Black.copy(alpha = 0.55f))
                            .padding(horizontal = 16.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Text(
                            text = formatVideoTime(state.positionMs),
                            style = MaterialTheme.typography.labelSmall,
                            color = Color.White,
                        )
                        Slider(
                            value = (state.positionMs.toFloat() / state.durationMs.toFloat()).coerceIn(0f, 1f),
                            onValueChange = { fraction ->
                                val targetMs = (fraction * state.durationMs).roundToLong()
                                state = state.onPositionUpdated(targetMs)
                                runCatching { holder.videoView?.seekTo(targetMs.toInt()) }
                            },
                            colors = SliderDefaults.colors(
                                thumbColor = Color.White,
                                activeTrackColor = Color.White,
                                inactiveTrackColor = Color.White.copy(alpha = 0.3f),
                            ),
                            modifier = Modifier.weight(1f),
                        )
                        Text(
                            text = formatVideoTime(state.durationMs),
                            style = MaterialTheme.typography.labelSmall,
                            color = Color.White,
                        )
                    }
                }
            }
        }
    }
}

private class VideoViewResourceHolder {
    var videoView: VideoView? = null
    var boundSourceKey: String? = null
    var cachedFile: File? = null

    fun stopAndClearCache() {
        runCatching { videoView?.stopPlayback() }
        boundSourceKey = null
        deleteVideoCacheFile(cachedFile)
        cachedFile = null
    }

    fun releaseAll() {
        stopAndClearCache()
        videoView = null
    }
}
