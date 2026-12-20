package si.goat.mobile.features.media

import si.goat.mobile.core.MediaByteStream
import java.io.File
import java.io.FileOutputStream
import java.io.InputStream
import java.util.Locale
import kotlin.math.max

/** Matches RN `DEFAULT_VIDEO_CACHE_MAX_BYTES` (`apps/mobile/src/connection/penHttpTunnel.ts:50`). */
internal const val MAX_VIDEO_CACHE_BYTES: Long = 96L * 1024L * 1024L
internal const val MEDIA_VIDEO_CACHE_SUBDIR: String = "goat-media-video-cache"
private const val VIDEO_STREAM_CHUNK_BYTES: Int = 64 * 1024
private val SAFE_VIDEO_EXTENSIONS = setOf(".mp4", ".m4v", ".mov", ".webm", ".mkv", ".ogv")

internal enum class MediaVideoLoadStatus {
    LOADING,
    READY,
    ERROR,
}

/** Pure playback state machine mirroring `apps/mobile/src/components/MediaVideoPlayer.tsx` in expanded mode. */
internal data class MediaVideoPlaybackState(
    val status: MediaVideoLoadStatus,
    val isPlaying: Boolean,
    val playRequested: Boolean,
    val durationMs: Long,
    val positionMs: Long,
    val attempt: Int,
) {
    fun onPrepared(durationMs: Long?, active: Boolean): MediaVideoPlaybackState {
        val resolvedDuration = durationMs?.takeIf { it > 0L } ?: this.durationMs
        val shouldPlay = playRequested && active
        return copy(
            status = MediaVideoLoadStatus.READY,
            durationMs = resolvedDuration,
            isPlaying = shouldPlay,
        )
    }

    fun onTogglePlayPause(active: Boolean): MediaVideoPlaybackState {
        if (status != MediaVideoLoadStatus.READY || !active) return this
        val nextPlaying = !isPlaying
        return copy(isPlaying = nextPlaying, playRequested = nextPlaying)
    }

    fun onLifecyclePause(): MediaVideoPlaybackState =
        copy(isPlaying = false, playRequested = false)

    fun onActiveChanged(active: Boolean): MediaVideoPlaybackState =
        if (active) this else copy(isPlaying = false, playRequested = false)

    fun onPositionUpdated(positionMs: Long): MediaVideoPlaybackState =
        copy(positionMs = positionMs.coerceIn(0L, max(durationMs, positionMs).coerceAtLeast(0L)))

    fun onCompleted(): MediaVideoPlaybackState =
        copy(isPlaying = false, playRequested = false, positionMs = 0L)

    fun onError(): MediaVideoPlaybackState =
        copy(status = MediaVideoLoadStatus.ERROR, isPlaying = false, playRequested = false)

    fun onRetry(): MediaVideoPlaybackState =
        copy(
            status = MediaVideoLoadStatus.LOADING,
            isPlaying = false,
            playRequested = false,
            positionMs = 0L,
            attempt = attempt + 1,
        )

    companion object {
        fun initial(fallbackDurationMs: Long?): MediaVideoPlaybackState = MediaVideoPlaybackState(
            status = MediaVideoLoadStatus.LOADING,
            isPlaying = false,
            playRequested = false,
            durationMs = fallbackDurationMs?.coerceAtLeast(0L) ?: 0L,
            positionMs = 0L,
            attempt = 0,
        )
    }
}

/**
 * True when [url] can be handed directly to Android's [android.media.MediaPlayer] without fetching
 * bytes through [si.goat.mobile.core.MediaHostCalls]. Excludes host-relative paths and RN's
 * `pen.invalid` pseudo-host.
 */
internal fun isDirectPlayableVideoUrl(url: String): Boolean {
    val trimmed = url.trim()
    if (trimmed.isEmpty()) return false
    val lower = trimmed.lowercase(Locale.US)
    if (lower.startsWith("file://") || lower.startsWith("content://")) return true
    if (lower.startsWith("https://") || lower.startsWith("http://")) {
        val afterScheme = lower.substringAfter("://")
        val host = afterScheme.substringBefore('/').substringBefore(':').substringBefore('?')
        return host.isNotEmpty() && host != "pen.invalid"
    }
    return false
}

/**
 * Copies an open host video body into the bounded cache file and always closes it. A declared length over
 * [maxBytes] is refused before reading; an undeclared one stops one byte past the cap.
 */
internal fun cacheHostVideoStream(
    cacheRoot: File,
    fileName: String,
    body: MediaByteStream,
    maxBytes: Long = MAX_VIDEO_CACHE_BYTES,
): Result<File> {
    val input = body.stream
    val declared = body.contentLength
    val copied = try {
        if (declared != null && declared > maxBytes) {
            Result.failure(IllegalStateException("Video exceeds cache size limit"))
        } else {
            writeBoundedVideoCacheFile(cacheRoot, fileName, input, maxBytes)
        }
    } finally {
        // The copy decides the outcome: a failed close after a complete copy leaves a whole file, and after a failed
        // copy the partial file is already deleted. A close error must never escape into the player's effect.
        runCatching { input.close() }
    }
    return copied
}

/**
 * Streams video bytes into a bounded temporary file under `[cacheRoot]/[MEDIA_VIDEO_CACHE_SUBDIR]`,
 * stopping immediately if [maxBytes] is exceeded and deleting any partial file on failure.
 */
internal fun writeBoundedVideoCacheFile(
    cacheRoot: File,
    fileName: String,
    input: InputStream,
    maxBytes: Long = MAX_VIDEO_CACHE_BYTES,
): Result<File> {
    if (maxBytes <= 0L) {
        return Result.failure(IllegalArgumentException("Invalid video cache size limit"))
    }
    val dir = File(cacheRoot, MEDIA_VIDEO_CACHE_SUBDIR)
    if (!dir.exists() && !dir.mkdirs()) {
        return Result.failure(IllegalStateException("Could not create video cache directory"))
    }
    val ext = safeVideoExtension(fileName)
    val tempFile = runCatching { File.createTempFile("goat-video-", ext, dir) }
        .getOrElse { return Result.failure(it) }
    var totalRead = 0L
    return try {
        FileOutputStream(tempFile).use { out ->
            val buffer = ByteArray(VIDEO_STREAM_CHUNK_BYTES)
            while (true) {
                val remaining = maxBytes - totalRead
                val toRead = minOf(buffer.size.toLong(), remaining + 1L).toInt().coerceAtLeast(1)
                val read = input.read(buffer, 0, toRead)
                if (read <= 0) break
                totalRead += read
                if (totalRead > maxBytes) {
                    throw IllegalStateException("Video exceeds cache size limit")
                }
                out.write(buffer, 0, read)
            }
            out.flush()
        }
        if (totalRead <= 0L) {
            deleteVideoCacheFile(tempFile)
            Result.failure(IllegalStateException("Video unavailable"))
        } else {
            Result.success(tempFile)
        }
    } catch (t: Throwable) {
        deleteVideoCacheFile(tempFile)
        Result.failure(t)
    }
}

internal fun deleteVideoCacheFile(file: File?) {
    if (file == null) return
    runCatching {
        if (file.exists()) file.delete()
    }
}

internal fun formatVideoTime(ms: Long): String {
    val totalSeconds = (ms.coerceAtLeast(0L) / 1000L).toInt()
    val minutes = totalSeconds / 60
    val seconds = totalSeconds % 60
    return String.format(Locale.US, "%d:%02d", minutes, seconds)
}

private fun safeVideoExtension(fileName: String): String {
    val dot = fileName.lastIndexOf('.')
    if (dot < 0) return ".mp4"
    val ext = fileName.substring(dot).lowercase(Locale.US)
    return if (ext in SAFE_VIDEO_EXTENSIONS) ext else ".mp4"
}
