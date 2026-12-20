package si.goat.mobile.features.richcontent.media

import android.media.AudioAttributes
import android.media.MediaPlayer
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import java.io.File
import java.util.Locale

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
    private val lock = Any()
    private var player: MediaPlayer? = null
    private var prepared = false
    private var released = false

    override val currentPositionMs: Int
        get() = synchronized(lock) {
            if (prepared && !released) {
                runCatching { player?.currentPosition ?: 0 }.getOrDefault(0).coerceAtLeast(0)
            } else {
                0
            }
        }

    override val durationMs: Int
        get() = synchronized(lock) {
            if (prepared && !released) {
                runCatching { player?.duration ?: 0 }.getOrDefault(0).coerceAtLeast(0)
            } else {
                0
            }
        }

    override val isPlaying: Boolean
        get() = synchronized(lock) {
            if (prepared && !released) {
                runCatching { player?.isPlaying ?: false }.getOrDefault(false)
            } else {
                false
            }
        }

    override fun prepare(
        file: File,
        onPrepared: (durationMs: Int) -> Unit,
        onCompletion: () -> Unit,
        onError: () -> Unit,
    ) {
        var failed = false
        synchronized(lock) {
            if (released) return
            releasePlayerOnlyLocked()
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
                    val duration = synchronized(lock) {
                        if (released || player !== readyPlayer) return@setOnPreparedListener
                        prepared = true
                        runCatching { readyPlayer.duration }.getOrDefault(0).coerceAtLeast(0)
                    }
                    onPrepared(duration)
                }
                mp.setOnCompletionListener { finishedPlayer ->
                    val active = synchronized(lock) { !released && player === finishedPlayer }
                    if (active) {
                        onCompletion()
                    }
                }
                mp.setOnErrorListener { failedPlayer, _, _ ->
                    val active = synchronized(lock) {
                        if (released || player !== failedPlayer) {
                            false
                        } else {
                            prepared = false
                            true
                        }
                    }
                    if (active) {
                        onError()
                    }
                    true
                }
                mp.setDataSource(file.absolutePath)
                mp.prepareAsync()
            } catch (_: Exception) {
                releasePlayerOnlyLocked()
                failed = true
            }
        }
        if (failed) {
            onError()
        }
    }

    override fun start() {
        synchronized(lock) {
            if (!prepared || released) return
            player?.start()
        }
    }

    override fun pause() {
        synchronized(lock) {
            if (!prepared || released) return
            val mp = player ?: return
            if (runCatching { mp.isPlaying }.getOrDefault(false)) {
                mp.pause()
            }
        }
    }

    override fun seekTo(positionMs: Int) {
        synchronized(lock) {
            if (!prepared || released) return
            player?.seekTo(positionMs.coerceAtLeast(0))
        }
    }

    override fun release() {
        synchronized(lock) {
            if (released) return
            released = true
            releasePlayerOnlyLocked()
        }
    }

    private fun releasePlayerOnlyLocked() {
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
 * File creation owns its candidate temp file in `try`/`finally` until ownership is atomically
 * handed over under [stateLock]. All state transitions, engine calls, and [release] serialize on
 * [stateLock], so a concurrent [release] during write or prepare can never leak a temp file or
 * invoke `prepare` on a released engine.
 */
internal class AudioPlaybackController(
    private val cacheDir: File,
    private val engine: AudioPlayerEngine = AndroidMediaPlayerEngine(),
    private val fileWriter: MediaTempFileWriter? = null,
) {
    private val stateLock = Any()
    private val _state = MutableStateFlow(AudioPlaybackState())
    val state: StateFlow<AudioPlaybackState> = _state.asStateFlow()

    @Volatile
    private var released: Boolean = false
    @Volatile
    private var loadGeneration: Int = 0
    private var tempFile: File? = null
    private var autoPlayOnReady: Boolean = false

    /** Writes [bytes] into a temp file under `cacheDir/rich-content-audio/` and starts preparing. */
    fun loadBytes(bytes: ByteArray, fileName: String, autoPlay: Boolean = false) {
        val (generation, staleFile) = synchronized(stateLock) {
            if (released) return
            val nextGen = ++loadGeneration
            autoPlayOnReady = autoPlay
            val previous = takeTempFileLocked()
            if (bytes.isEmpty()) {
                _state.value = AudioPlaybackState(
                    phase = AudioPlaybackPhase.ERROR,
                    hasError = true,
                )
                return@synchronized -1 to previous
            }
            _state.value = AudioPlaybackState(
                phase = AudioPlaybackPhase.LOADING,
                playRequested = autoPlay,
            )
            nextGen to previous
        }
        staleFile?.let { runCatching { it.delete() } }
        if (generation < 0) return

        var ownedFile: File? = null
        var replacedFile: File? = null
        try {
            val candidate = createMediaTempFilePath(
                cacheDir = cacheDir,
                folderName = AUDIO_CACHE_FOLDER,
                fileName = fileName,
                fallbackName = "audio",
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

            synchronized(stateLock) {
                if (released || generation != loadGeneration) {
                    return
                }
                replacedFile = takeTempFileLocked()
                tempFile = candidate
                ownedFile = null
                try {
                    engine.prepare(
                        file = candidate,
                        onPrepared = { durationMs -> handlePrepared(generation, durationMs) },
                        onCompletion = { handleCompletion(generation) },
                        onError = { handleError(generation) },
                    )
                } catch (t: Throwable) {
                    val failedFile = takeTempFileLocked()
                    if (failedFile != null) {
                        ownedFile = failedFile
                    }
                    if (t is Error) throw t
                    if (!released && generation == loadGeneration) {
                        autoPlayOnReady = false
                        _state.value = AudioPlaybackState(
                            phase = AudioPlaybackPhase.ERROR,
                            hasError = true,
                        )
                    }
                    if (t is CancellationException) throw t
                }
            }
        } catch (t: Throwable) {
            if (t is CancellationException || t is Error) {
                throw t
            }
            synchronized(stateLock) {
                if (!released && generation == loadGeneration) {
                    autoPlayOnReady = false
                    _state.value = AudioPlaybackState(
                        phase = AudioPlaybackPhase.ERROR,
                        hasError = true,
                    )
                }
            }
        } finally {
            ownedFile?.let { orphan -> runCatching { orphan.delete() } }
            replacedFile?.let { old -> runCatching { old.delete() } }
        }
    }

    private fun handlePrepared(generation: Int, durationMs: Int) {
        val failedFile = synchronized(stateLock) {
            if (released || generation != loadGeneration) return
            val shouldStart = autoPlayOnReady
            autoPlayOnReady = false
            if (shouldStart) {
                val started = runCatching { engine.start() }.isSuccess
                val toDelete = if (started) null else takeTempFileLocked()
                _state.value = AudioPlaybackState(
                    phase = if (started) AudioPlaybackPhase.READY else AudioPlaybackPhase.ERROR,
                    isPlaying = started,
                    playRequested = started,
                    currentPositionMs = 0,
                    durationMs = durationMs.coerceAtLeast(0),
                    didFinish = false,
                    hasError = !started,
                )
                toDelete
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
                null
            }
        }
        failedFile?.let { runCatching { it.delete() } }
    }

    private fun handleCompletion(generation: Int) {
        synchronized(stateLock) {
            if (released || generation != loadGeneration) return
            _state.update { current ->
                current.copy(
                    isPlaying = false,
                    playRequested = false,
                    currentPositionMs = current.durationMs,
                    didFinish = true,
                )
            }
        }
    }

    private fun handleError(generation: Int) {
        synchronized(stateLock) {
            if (released || generation != loadGeneration) return
            autoPlayOnReady = false
            _state.update { current ->
                current.copy(
                    phase = AudioPlaybackPhase.ERROR,
                    isPlaying = false,
                    playRequested = false,
                    hasError = true,
                )
            }
        }
    }

    /** Marks the controller loading while the caller fetches bytes asynchronously. */
    fun markExternalLoading(playRequested: Boolean) {
        val staleFile = synchronized(stateLock) {
            if (released) return
            loadGeneration++
            autoPlayOnReady = playRequested
            val previous = takeTempFileLocked()
            _state.update {
                it.copy(
                    phase = AudioPlaybackPhase.LOADING,
                    playRequested = playRequested,
                    hasError = false,
                )
            }
            previous
        }
        staleFile?.let { runCatching { it.delete() } }
    }

    /** Marks an external fetch failure. */
    fun markExternalError() {
        val staleFile = synchronized(stateLock) {
            if (released) return
            loadGeneration++
            autoPlayOnReady = false
            val previous = takeTempFileLocked()
            _state.update {
                it.copy(
                    phase = AudioPlaybackPhase.ERROR,
                    isPlaying = false,
                    playRequested = false,
                    hasError = true,
                )
            }
            previous
        }
        staleFile?.let { runCatching { it.delete() } }
    }

    /** Starts or resumes playback, restarting at 0 when finished (`AudioFilePreview.tsx:66-73`). */
    fun play() {
        synchronized(stateLock) {
            val current = _state.value
            if (released || current.phase == AudioPlaybackPhase.RELEASED) return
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
    }

    /** Pauses active or pending playback. */
    fun pause() {
        synchronized(stateLock) {
            val current = _state.value
            if (released || current.phase == AudioPlaybackPhase.RELEASED) return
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
    }

    /** Toggles play/pause matching RN `AudioFilePreview.tsx:63-76`. */
    fun togglePlayPause() {
        synchronized(stateLock) {
            val current = _state.value
            if (current.isPlaying || current.playRequested) {
                pause()
            } else {
                play()
            }
        }
    }

    /** Seeks by [deltaMs] (e.g. `-15_000` or `+15_000`), clamped to `0..durationMs`. */
    fun seekBy(deltaMs: Int) {
        synchronized(stateLock) {
            val current = _state.value
            if (released || current.phase != AudioPlaybackPhase.READY) return
            val base = if (current.isPlaying) engine.currentPositionMs else current.currentPositionMs
            seekTo(base + deltaMs)
        }
    }

    /** Seeks to [positionMs], clamped to `0..durationMs`. */
    fun seekTo(positionMs: Int) {
        synchronized(stateLock) {
            val current = _state.value
            if (released || current.phase != AudioPlaybackPhase.READY) return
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
    }

    /** Polls the engine's current playback position while playing. */
    fun refreshProgress() {
        synchronized(stateLock) {
            val current = _state.value
            if (released || current.phase != AudioPlaybackPhase.READY || !current.isPlaying) return
            val pos = engine.currentPositionMs.coerceIn(0, current.durationMs.coerceAtLeast(0))
            if (pos != current.currentPositionMs) {
                _state.update { it.copy(currentPositionMs = pos) }
            }
        }
    }

    /** Pauses playback when the app leaves the foreground (`AudioFilePreview.tsx:36-43`). */
    fun onBackgrounded() {
        pause()
    }

    /** Releases the underlying [MediaPlayer] and removes the temp file from disk. */
    fun release() {
        val toDelete = synchronized(stateLock) {
            if (released) return
            released = true
            loadGeneration++
            autoPlayOnReady = false
            runCatching { engine.release() }
            _state.value = AudioPlaybackState(phase = AudioPlaybackPhase.RELEASED)
            takeTempFileLocked()
        }
        toDelete?.let { runCatching { it.delete() } }
    }

    internal val activeTempFile: File?
        get() = synchronized(stateLock) { tempFile }

    private fun takeTempFileLocked(): File? {
        val existing = tempFile
        tempFile = null
        return existing
    }
}
