package si.goat.mobile.features.richcontent.media

import android.media.MediaMetadataRetriever
import java.io.File
import kotlin.math.roundToInt
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.core.media.HostCallResult

internal const val VIDEO_CACHE_FOLDER: String = "rich-content-video"

private const val MIN_INLINE_VIDEO_ASPECT_RATIO = 9f / 16f
private const val MAX_INLINE_VIDEO_ASPECT_RATIO = 16f / 9f
private const val DEFAULT_INLINE_VIDEO_ASPECT_RATIO = 16f / 9f
private const val MAX_INLINE_VIDEO_WIDTH = 480
private const val MAX_INLINE_VIDEO_HEIGHT = 360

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

    /**
     * Streams a video directly into a controller-owned temp file via [writeToSink] without
     * buffering up to 100 MB in a JVM `ByteArray`. Cleans up the candidate file on failure,
     * cancellation, superseded load, or [release].
     */
    suspend fun loadViaDirectDisk(
        fileName: String,
        writeToSink: suspend (File) -> HostCallResult<Pair<String, String>>,
    ) {
        val (generation, staleFile) = synchronized(stateLock) {
            if (released) return
            val nextGen = ++loadGeneration
            val previous = takeOwnedFileLocked()
            nextGen to previous
        }
        staleFile?.let { runCatching { it.delete() } }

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
            val fetchResult = writeToSink(candidate)
            if (fetchResult is HostCallResult.Failure || !candidate.isFile || candidate.length() <= 0L) {
                synchronized(stateLock) {
                    if (!released && generation == loadGeneration) {
                        _state.value = _state.value.copy(
                            phase = InlineVideoPhase.ERROR,
                            videoFile = null,
                            directUri = null,
                        )
                    }
                }
                return
            }

            val stillCurrent = synchronized(stateLock) { !released && generation == loadGeneration }
            if (!stillCurrent) return

            val probed = try {
                aspectRatioProber?.invoke(candidate) ?: probeVideoAspectRatio(candidate)
            } catch (t: Throwable) {
                if (t is CancellationException || t is Error) throw t
                null
            }
            val aspect = clampVideoAspectRatio(probed)

            synchronized(stateLock) {
                if (released || generation != loadGeneration) return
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
            if (t is CancellationException || t is Error) throw t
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

    fun onBytesLoaded(bytes: ByteArray, fileName: String, probedAspectRatio: Float? = null) {
        val (generation, staleFile) = synchronized(stateLock) {
            if (released) return
            val nextGen = ++loadGeneration
            val previous = takeOwnedFileLocked()
            if (bytes.isEmpty()) {
                _state.value = _state.value.copy(
                    phase = InlineVideoPhase.ERROR,
                    videoFile = null,
                    directUri = null,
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
