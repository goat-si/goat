package si.goat.mobile.features.media.studio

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
import kotlin.math.roundToLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.media.LiveMediaHostCalls
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaLibraryItem
import si.goat.mobile.core.ffi.PenMediaProxyClient
import si.goat.mobile.core.ffi.UniFFIReflectionSupport

internal sealed interface ResolvedVideoSource {
    val uri: Uri

    data class DirectUri(override val uri: Uri) : ResolvedVideoSource
    data class ProxyUri(override val uri: Uri, val routeUrl: String) : ResolvedVideoSource
}

/**
 * Unwraps [FleetRoutedMediaHostCalls] so fleet-relayed videos resolve against the hub transport
 * target (`goat2-fleet-media:<hubEnvId>\u0000<peerEnvId>`) while avoiding accidentally matching a
 * global [LivePenHttp] for non-live preview/fake [MediaHostCalls].
 */
internal fun resolveMediaProxyTarget(
    environmentId: String,
    hostCalls: MediaHostCalls,
): Pair<String, MediaHostCalls> {
    var currentEnv = environmentId
    var currentHost = hostCalls
    while (currentHost is FleetRoutedMediaHostCalls) {
        val (peerEnv, wireTarget, delegate) = extractFleetRoutedFields(currentHost)
        if (peerEnv != null && wireTarget != null && currentEnv == peerEnv) {
            currentEnv = wireTarget
        }
        if (delegate == null || delegate === currentHost) break
        currentHost = delegate
    }
    return currentEnv to currentHost
}

/**
 * Extracts `(peerEnvironmentId, wireTarget, delegate)` from [FleetRoutedMediaHostCalls] safely
 * across both unminified Debug and R8-obfuscated Release builds (falls back to field-type &
 * fleet-target value-shape scanning when R8 renames private fields).
 */
internal fun extractFleetRoutedFields(
    host: Any,
): Triple<String?, String?, MediaHostCalls?> {
    var peerEnv = UniFFIReflectionSupport.readNullableString(host, "peerEnvironmentId")
    var wireTarget = UniFFIReflectionSupport.readNullableString(host, "wireTarget")
    var delegate = UniFFIReflectionSupport.readProperty(host, "delegate") as? MediaHostCalls
    if (peerEnv != null && wireTarget != null && delegate != null) {
        return Triple(peerEnv, wireTarget, delegate)
    }
    val stringValues = ArrayList<String>(2)
    for (field in host.javaClass.declaredFields) {
        val value = runCatching {
            field.isAccessible = true
            field.get(host)
        }.getOrNull() ?: continue
        when {
            delegate == null && value is MediaHostCalls -> delegate = value
            value is String -> stringValues.add(value)
        }
    }
    if (wireTarget == null) {
        wireTarget = stringValues.firstOrNull { LiveMediaHostCalls.parseFleetTarget(it).second != null }
    }
    if (peerEnv == null) {
        peerEnv = stringValues.firstOrNull { it != wireTarget }
            ?: wireTarget?.let { LiveMediaHostCalls.parseFleetTarget(it).second }
    }
    return Triple(peerEnv, wireTarget, delegate)
}

private fun isLiveMediaHost(hostCalls: MediaHostCalls): Boolean =
    hostCalls is LiveGoatCoreClient ||
        hostCalls is CutoverGatedGoatCoreClient ||
        hostCalls is LiveMediaHostCalls

/**
 * Resolves a video source for streaming playback: direct URLs play as-is, while host-relative /
 * `pen.invalid` URLs register a Rust `PenHttpMedia` Range-206 loopback proxy route (zero full-blob
 * download buffering) and bind its lifecycle to [holder]. Safe to invoke on [Dispatchers.IO].
 */
internal suspend fun resolveStreamingVideoSource(
    url: String,
    environmentId: String,
    hostCalls: MediaHostCalls,
    holder: VideoViewResourceHolder,
    mediaProxyClient: PenMediaProxyClient? = null,
): Result<ResolvedVideoSource> {
    holder.releaseProxyRoute()
    if (isDirectPlayableVideoUrl(url)) {
        return Result.success(ResolvedVideoSource.DirectUri(Uri.parse(url.trim())))
    }
    val proxyPath = LivePenHttp.normalizeMediaProxyPath(url)
        ?: return Result.failure(IllegalArgumentException("Unsupported video source path"))
    val (routedEnvId, effectiveHostCalls) = resolveMediaProxyTarget(environmentId, hostCalls)
    val proxyClient = mediaProxyClient
        ?: (effectiveHostCalls as? PenMediaProxyClient)
        ?: (if (isLiveMediaHost(effectiveHostCalls)) LivePenHttp.resolveMediaProxyClient(routedEnvId) else null)
        ?: return Result.failure(IllegalStateException("Pen media proxy unavailable"))

    var registeredRouteUrl: String? = null
    return try {
        val rawRouteUrl = proxyClient.registerMediaProxyRoute(routedEnvId, proxyPath)
        val validUrl = LivePenHttp.validateLoopbackMediaProxyUrl(rawRouteUrl)
        if (validUrl == null) {
            runCatching { proxyClient.unregisterMediaProxyRoute(rawRouteUrl) }
            return Result.failure(IllegalStateException("Rejected non-loopback media proxy URL"))
        }
        registeredRouteUrl = validUrl
        if (!holder.bindProxyRoute(proxyClient, validUrl)) {
            return Result.failure(IllegalStateException("Video player disposed during proxy registration"))
        }
        Result.success(ResolvedVideoSource.ProxyUri(Uri.parse(validUrl), validUrl))
    } catch (ce: CancellationException) {
        registeredRouteUrl?.let { routeUrl ->
            runCatching { proxyClient.unregisterMediaProxyRoute(routeUrl) }
        }
        throw ce
    } catch (error: Throwable) {
        registeredRouteUrl?.let { routeUrl ->
            runCatching { proxyClient.unregisterMediaProxyRoute(routeUrl) }
        }
        Result.failure(error)
    }
}

/**
 * Framework-only (`android.widget.VideoView`) video player for fullscreen Media Viewer,
 * matching RN `MediaVideoPlayer.tsx` controls, copy, lifecycle pause, and Range-206 loopback
 * streaming via Rust `PenHttpMedia.registerMediaProxyRoute` / `unregisterMediaProxyRoute`.
 */
@Composable
internal fun MediaVideoPlayerView(
    item: MediaLibraryItem,
    url: String,
    active: Boolean,
    environmentId: String,
    hostCalls: MediaHostCalls,
    modifier: Modifier = Modifier,
    mediaProxyClient: PenMediaProxyClient? = null,
) {
    val lifecycleOwner = LocalLifecycleOwner.current
    val currentActive by rememberUpdatedState(active)

    var state by remember(item.id, url, environmentId) {
        mutableStateOf(MediaVideoPlaybackState.initial(item.durationMs))
    }
    var hasBeenActive by remember(item.id, url, environmentId) { mutableStateOf(active) }
    if (active && !hasBeenActive) {
        hasBeenActive = true
    }
    var videoAspect by remember(item.id, url, environmentId) {
        mutableFloatStateOf(mediaAspect(item.aspectRatio, item.width, item.height))
    }
    var resolvedSource by remember(item.id, url, environmentId) { mutableStateOf<ResolvedVideoSource?>(null) }

    val holder = remember(item.id, url, environmentId) { VideoViewResourceHolder() }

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

    // Pause on lifecycle ON_PAUSE/ON_STOP without disposing the holder when lifecycleOwner changes.
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_PAUSE || event == Lifecycle.Event.ON_STOP) {
                state = state.onLifecyclePause()
                pauseLivePlayer()
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
        }
    }

    // Release VideoView and unregister Range-206 proxy route only when this player holder disposes.
    DisposableEffect(holder) {
        onDispose {
            holder.releaseAll()
        }
    }

    // Resolve direct URI or Range-206 streaming loopback proxy route (zero full-blob buffering).
    LaunchedEffect(item.id, url, environmentId, hostCalls, mediaProxyClient, state.attempt) {
        resolvedSource = null
        holder.stopVideoViewOnMainThread()
        val nextSource = withContext(Dispatchers.IO) {
            resolveStreamingVideoSource(
                url = url,
                environmentId = environmentId,
                hostCalls = hostCalls,
                holder = holder,
                mediaProxyClient = mediaProxyClient,
            )
        }.getOrElse {
            state = state.onError()
            return@LaunchedEffect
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
                        is ResolvedVideoSource.ProxyUri -> "proxy:${currentSource.routeUrl}#${state.attempt}"
                    }
                    if (holder.boundSourceKey != sourceKey) {
                        holder.boundSourceKey = sourceKey
                        val bound = runCatching {
                            view.setVideoURI(currentSource.uri)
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

internal class VideoViewResourceHolder {
    private val lock = Any()
    @Volatile
    var videoView: VideoView? = null
    @Volatile
    var boundSourceKey: String? = null
    private var disposed: Boolean = false
    private var activeProxyClient: PenMediaProxyClient? = null
    private var activeProxyUrl: String? = null

    /**
     * Binds a newly registered Range-206 proxy route to this player's lifecycle.
     * Unregisters any prior route; if already disposed, immediately unregisters [routeUrl] and returns false.
     */
    fun bindProxyRoute(client: PenMediaProxyClient, routeUrl: String): Boolean {
        var previous: Pair<PenMediaProxyClient, String>? = null
        val accepted = synchronized(lock) {
            if (disposed) {
                false
            } else {
                val prevClient = activeProxyClient
                val prevUrl = activeProxyUrl
                if (prevClient != null && prevUrl != null) {
                    previous = prevClient to prevUrl
                }
                activeProxyClient = client
                activeProxyUrl = routeUrl
                true
            }
        }
        if (!accepted) {
            runCatching { client.unregisterMediaProxyRoute(routeUrl) }
            return false
        }
        previous?.let { (prevClient, prevUrl) ->
            runCatching { prevClient.unregisterMediaProxyRoute(prevUrl) }
        }
        return true
    }

    fun releaseProxyRoute() {
        val prev = synchronized(lock) {
            val client = activeProxyClient
            val url = activeProxyUrl
            activeProxyClient = null
            activeProxyUrl = null
            if (client != null && url != null) client to url else null
        }
        prev?.let { (client, url) ->
            runCatching { client.unregisterMediaProxyRoute(url) }
        }
    }

    /** Stops the UI [VideoView] on the Main thread without touching proxy state. */
    fun stopVideoViewOnMainThread() {
        runCatching { videoView?.stopPlayback() }
        boundSourceKey = null
    }

    fun releaseAll() {
        synchronized(lock) {
            disposed = true
        }
        stopVideoViewOnMainThread()
        releaseProxyRoute()
        videoView = null
    }
}
