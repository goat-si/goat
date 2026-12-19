package si.goat.mobile.features.richcontent.media

import android.media.AudioAttributes
import android.media.MediaPlayer
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.features.richcontent.RichContentSharing
import java.io.File
import java.util.Locale
import java.util.UUID

internal const val AUDIO_CACHE_FOLDER: String = "rich-content-audio"
const val AUDIO_SEEK_STEP_MS: Int = 15_000

/** Lifecycle phase of [AudioPlaybackController]. */
enum class AudioPlaybackPhase {
    IDLE,
    LOADING,
    READY,
    ERROR,
    RELEASED,
}

/** Observable playback state for both [AudioFilePreviewBody] and [ThreadInlineFilePreviewCard]. */
data class AudioPlaybackState(
    val phase: AudioPlaybackPhase = AudioPlaybackPhase.IDLE,
    val isPlaying: Boolean = false,
    val playRequested: Boolean = false,
    val currentPositionMs: Int = 0,
    val durationMs: Int = 0,
    val didFinish: Boolean = false,
    val hasError: Boolean = false,
) {
    val isLoaded: Boolean get() = phase == AudioPlaybackPhase.READY
    val progressFraction: Float
        get() = if (durationMs > 0) {
            (currentPositionMs.toFloat() / durationMs.toFloat()).coerceIn(0f, 1f)
        } else {
            0f
        }
}

/** Formats seconds as `m:ss` matching RN `AudioFilePreview.tsx:10-13`. */
fun formatAudioTimestamp(seconds: Int): String {
    val safe = seconds.coerceAtLeast(0)
    return String.format(Locale.US, "%d:%02d", safe / 60, safe % 60)
}

/** Formats milliseconds as `m:ss` (flooring partial seconds like RN `Math.floor`). */
fun formatAudioTimestampMs(milliseconds: Int): String =
    formatAudioTimestamp((milliseconds.coerceAtLeast(0)) / 1000)

/** Thin abstraction over [MediaPlayer] so the state machine can be unit-tested deterministically. */
internal interface AudioPlayerEngine {
    val currentPositionMs: Int
    val durationMs: Int
    val isPlaying: Boolean

    fun prepare(
        file: File,
        onPrepared: (durationMs: Int) -> Unit,
        onCompletion: () -> Unit,
        onError: () -> Unit,
    )

    fun start()
    fun pause()
    fun seekTo(positionMs: Int)
    fun release()
}

/** Platform [MediaPlayer] engine playing from a local temp file. */
internal class AndroidMediaPlayerEngine : AudioPlayerEngine {
    private var player: MediaPlayer? = null
    private var prepared = false
    private var released = false

    override val currentPositionMs: Int
        get() = if (prepared && !released) {
            runCatching { player?.currentPosition ?: 0 }.getOrDefault(0).coerceAtLeast(0)
        } else {
            0
        }

    override val durationMs: Int
        get() = if (prepared && !released) {
            runCatching { player?.duration ?: 0 }.getOrDefault(0).coerceAtLeast(0)
        } else {
            0
        }

    override val isPlaying: Boolean
        get() = if (prepared && !released) {
            runCatching { player?.isPlaying ?: false }.getOrDefault(false)
        } else {
            false
        }

    override fun prepare(
        file: File,
        onPrepared: (durationMs: Int) -> Unit,
        onCompletion: () -> Unit,
        onError: () -> Unit,
    ) {
        if (released) return
        releasePlayerOnly()
        val mp = MediaPlayer()
        player = mp
        try {
            mp.setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                    .build(),
            )
            mp.setOnPreparedListener { readyPlayer ->
                if (released || player !== readyPlayer) return@setOnPreparedListener
                prepared = true
                val duration = runCatching { readyPlayer.duration }.getOrDefault(0).coerceAtLeast(0)
                onPrepared(duration)
            }
            mp.setOnCompletionListener { finishedPlayer ->
                if (released || player !== finishedPlayer) return@setOnCompletionListener
                onCompletion()
            }
            mp.setOnErrorListener { failedPlayer, _, _ ->
                if (released || player !== failedPlayer) return@setOnErrorListener true
                prepared = false
                onError()
                true
            }
            mp.setDataSource(file.absolutePath)
            mp.prepareAsync()
        } catch (_: Exception) {
            releasePlayerOnly()
            onError()
        }
    }

    override fun start() {
        if (!prepared || released) return
        player?.start()
    }

    override fun pause() {
        if (!prepared || released) return
        val mp = player ?: return
        if (runCatching { mp.isPlaying }.getOrDefault(false)) {
            mp.pause()
        }
    }

    override fun seekTo(positionMs: Int) {
        if (!prepared || released) return
        player?.seekTo(positionMs.coerceAtLeast(0))
    }

    override fun release() {
        released = true
        releasePlayerOnly()
    }

    private fun releasePlayerOnly() {
        prepared = false
        val current = player
        player = null
        if (current != null) {
            runCatching { current.reset() }
            runCatching { current.release() }
        }
    }
}

/**
 * State machine managing audio attachment playback over a temp file in [cacheDir] and an
 * [AudioPlayerEngine] (defaults to [AndroidMediaPlayerEngine]).
 *
 * Always deletes its temp file and releases the underlying player when [release] is called.
 */
internal class AudioPlaybackController(
    private val cacheDir: File,
    private val engine: AudioPlayerEngine = AndroidMediaPlayerEngine(),
) {
    private val _state = MutableStateFlow(AudioPlaybackState())
    val state: StateFlow<AudioPlaybackState> = _state.asStateFlow()

    private var tempFile: File? = null
    private var loadGeneration: Int = 0
    private var autoPlayOnReady: Boolean = false

    /** Writes [bytes] into a temp file under `cacheDir/rich-content-audio/` and starts preparing. */
    fun loadBytes(bytes: ByteArray, fileName: String, autoPlay: Boolean = false) {
        if (_state.value.phase == AudioPlaybackPhase.RELEASED) return
        val generation = ++loadGeneration
        autoPlayOnReady = autoPlay
        deleteTempFile()

        if (bytes.isEmpty()) {
            _state.value = AudioPlaybackState(
                phase = AudioPlaybackPhase.ERROR,
                hasError = true,
            )
            return
        }

        _state.value = AudioPlaybackState(
            phase = AudioPlaybackPhase.LOADING,
            playRequested = autoPlay,
        )

        val file = try {
            val folder = File(cacheDir, AUDIO_CACHE_FOLDER).apply { mkdirs() }
            val safeName = RichContentSharing.safeFileName(fileName.ifBlank { "audio" })
            val target = File(folder, "${UUID.randomUUID()}-$safeName")
            target.writeBytes(bytes)
            target
        } catch (_: Exception) {
            _state.value = AudioPlaybackState(
                phase = AudioPlaybackPhase.ERROR,
                hasError = true,
            )
            return
        }
        tempFile = file

        engine.prepare(
            file = file,
            onPrepared = { durationMs ->
                if (generation != loadGeneration || _state.value.phase == AudioPlaybackPhase.RELEASED) return@prepare
                val shouldStart = autoPlayOnReady
                autoPlayOnReady = false
                if (shouldStart) {
                    val started = runCatching { engine.start() }.isSuccess
                    _state.value = AudioPlaybackState(
                        phase = if (started) AudioPlaybackPhase.READY else AudioPlaybackPhase.ERROR,
                        isPlaying = started,
                        playRequested = started,
                        currentPositionMs = 0,
                        durationMs = durationMs.coerceAtLeast(0),
                        didFinish = false,
                        hasError = !started,
                    )
                } else {
                    _state.value = AudioPlaybackState(
                        phase = AudioPlaybackPhase.READY,
                        isPlaying = false,
                        playRequested = false,
                        currentPositionMs = 0,
                        durationMs = durationMs.coerceAtLeast(0),
                        didFinish = false,
                        hasError = false,
                    )
                }
            },
            onCompletion = {
                if (generation != loadGeneration || _state.value.phase == AudioPlaybackPhase.RELEASED) return@prepare
                _state.update { current ->
                    current.copy(
                        isPlaying = false,
                        playRequested = false,
                        currentPositionMs = current.durationMs,
                        didFinish = true,
                    )
                }
            },
            onError = {
                if (generation != loadGeneration || _state.value.phase == AudioPlaybackPhase.RELEASED) return@prepare
                autoPlayOnReady = false
                _state.update { current ->
                    current.copy(
                        phase = AudioPlaybackPhase.ERROR,
                        isPlaying = false,
                        playRequested = false,
                        hasError = true,
                    )
                }
            },
        )
    }

    /** Marks the controller loading while the caller fetches bytes asynchronously. */
    fun markExternalLoading(playRequested: Boolean) {
        if (_state.value.phase == AudioPlaybackPhase.RELEASED) return
        autoPlayOnReady = playRequested
        _state.update {
            it.copy(
                phase = AudioPlaybackPhase.LOADING,
                playRequested = playRequested,
                hasError = false,
            )
        }
    }

    /** Marks an external fetch failure. */
    fun markExternalError() {
        if (_state.value.phase == AudioPlaybackPhase.RELEASED) return
        autoPlayOnReady = false
        _state.update {
            it.copy(
                phase = AudioPlaybackPhase.ERROR,
                isPlaying = false,
                playRequested = false,
                hasError = true,
            )
        }
    }

    /** Starts or resumes playback, restarting at 0 when finished (`AudioFilePreview.tsx:66-73`). */
    fun play() {
        val current = _state.value
        if (current.phase == AudioPlaybackPhase.RELEASED) return
        if (current.phase == AudioPlaybackPhase.LOADING) {
            autoPlayOnReady = true
            _state.update { it.copy(playRequested = true, hasError = false) }
            return
        }
        if (current.phase != AudioPlaybackPhase.READY) return

        val needsRestart = current.didFinish ||
            (current.durationMs > 0 && current.currentPositionMs >= current.durationMs)
        val ok = runCatching {
            if (needsRestart) {
                engine.seekTo(0)
            }
            engine.start()
        }.isSuccess

        _state.update { state ->
            if (ok) {
                state.copy(
                    isPlaying = true,
                    playRequested = true,
                    currentPositionMs = if (needsRestart) 0 else state.currentPositionMs,
                    didFinish = false,
                    hasError = false,
                )
            } else {
                state.copy(
                    isPlaying = false,
                    playRequested = false,
                    hasError = true,
                )
            }
        }
    }

    /** Pauses active or pending playback. */
    fun pause() {
        val current = _state.value
        if (current.phase == AudioPlaybackPhase.RELEASED) return
        autoPlayOnReady = false
        if (current.phase == AudioPlaybackPhase.READY && current.isPlaying) {
            runCatching { engine.pause() }
        }
        _state.update { state ->
            state.copy(
                isPlaying = false,
                playRequested = false,
                currentPositionMs = if (state.phase == AudioPlaybackPhase.READY) {
                    engine.currentPositionMs.coerceIn(0, state.durationMs.coerceAtLeast(0))
                } else {
                    state.currentPositionMs
                },
            )
        }
    }

    /** Toggles play/pause matching RN `AudioFilePreview.tsx:63-76`. */
    fun togglePlayPause() {
        val current = _state.value
        if (current.isPlaying || current.playRequested) {
            pause()
        } else {
            play()
        }
    }

    /** Seeks by [deltaMs] (e.g. `-15_000` or `+15_000`), clamped to `0..durationMs`. */
    fun seekBy(deltaMs: Int) {
        val current = _state.value
        if (current.phase != AudioPlaybackPhase.READY) return
        val base = if (current.isPlaying) engine.currentPositionMs else current.currentPositionMs
        seekTo(base + deltaMs)
    }

    /** Seeks to [positionMs], clamped to `0..durationMs`. */
    fun seekTo(positionMs: Int) {
        val current = _state.value
        if (current.phase != AudioPlaybackPhase.READY) return
        val clamped = positionMs.coerceIn(0, current.durationMs.coerceAtLeast(0))
        val ok = runCatching { engine.seekTo(clamped) }.isSuccess
        _state.update { state ->
            if (ok) {
                state.copy(
                    currentPositionMs = clamped,
                    didFinish = false,
                    hasError = false,
                )
            } else {
                state.copy(hasError = true)
            }
        }
    }

    /** Polls the engine's current playback position while playing. */
    fun refreshProgress() {
        val current = _state.value
        if (current.phase != AudioPlaybackPhase.READY || !current.isPlaying) return
        val pos = engine.currentPositionMs.coerceIn(0, current.durationMs.coerceAtLeast(0))
        if (pos != current.currentPositionMs) {
            _state.update { it.copy(currentPositionMs = pos) }
        }
    }

    /** Pauses playback when the app leaves the foreground (`AudioFilePreview.tsx:36-43`). */
    fun onBackgrounded() {
        pause()
    }

    /** Releases the underlying [MediaPlayer] and removes the temp file from disk. */
    fun release() {
        loadGeneration++
        autoPlayOnReady = false
        runCatching { engine.release() }
        deleteTempFile()
        _state.value = AudioPlaybackState(phase = AudioPlaybackPhase.RELEASED)
    }

    internal val activeTempFile: File? get() = tempFile

    private fun deleteTempFile() {
        val existing = tempFile
        tempFile = null
        if (existing != null) {
            runCatching { existing.delete() }
        }
    }
}
