package si.goat.mobile.features.pairing.flow

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.ImageFormat
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.media.ImageReader
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.view.Surface as AndroidSurface
import androidx.core.content.ContextCompat

/**
 * Pure generation-serialized Camera2 lifecycle coordinator.
 *
 * Eliminates async open/configure/error races against teardown, `ON_PAUSE`, and queued main-thread
 * deliveries:
 * - Callbacks for an outdated generation are rejected with `closeResource = true`.
 * - [shouldDeliverToMain] gates queued decoded frames so paused/dismissed/reopened scanners never
 *   receive stale payloads.
 * - [shouldNotifyUnavailable] gates queued failure callbacks so dismissed or reopened scanners
 *   are never marked unavailable by an older generation's error.
 * - Callers holding [lock] can perform generation checks and resource adoption atomically under
 *   a single lock.
 */
internal class CameraSessionCoordinator(
    val lock: Any = Any(),
) {
    data class CallbackDecision(
        val accept: Boolean,
        val closeResource: Boolean,
        val notifyUnavailable: Boolean,
    )

    private var activeGeneration: Long = 0L
    private var open: Boolean = false
    private var lastFailedGeneration: Long = -1L

    val currentGeneration: Long
        get() = synchronized(lock) { activeGeneration }

    val isOpen: Boolean
        get() = synchronized(lock) { open }

    fun beginOpen(): Long = synchronized(lock) {
        activeGeneration += 1L
        open = true
        lastFailedGeneration = -1L
        activeGeneration
    }

    fun isCurrentActiveLocked(generation: Long): Boolean = open && generation == activeGeneration

    fun onDeviceOpened(generation: Long): CallbackDecision = synchronized(lock) {
        if (open && generation == activeGeneration) {
            CallbackDecision(accept = true, closeResource = false, notifyUnavailable = false)
        } else {
            CallbackDecision(accept = false, closeResource = true, notifyUnavailable = false)
        }
    }

    fun onSessionConfigured(generation: Long): CallbackDecision = synchronized(lock) {
        if (open && generation == activeGeneration) {
            CallbackDecision(accept = true, closeResource = false, notifyUnavailable = false)
        } else {
            CallbackDecision(accept = false, closeResource = true, notifyUnavailable = false)
        }
    }

    fun onDeviceErrorOrDisconnect(generation: Long): CallbackDecision = synchronized(lock) {
        val isCurrent = open && generation == activeGeneration
        if (isCurrent) {
            lastFailedGeneration = generation
            activeGeneration += 1L
            open = false
        }
        CallbackDecision(accept = false, closeResource = true, notifyUnavailable = isCurrent)
    }

    fun onSessionConfigureFailed(generation: Long): CallbackDecision = synchronized(lock) {
        val isCurrent = open && generation == activeGeneration
        if (isCurrent) {
            lastFailedGeneration = generation
            activeGeneration += 1L
            open = false
        }
        CallbackDecision(accept = false, closeResource = true, notifyUnavailable = isCurrent)
    }

    fun shouldDeliverToMain(generation: Long): Boolean = synchronized(lock) {
        open && generation == activeGeneration
    }

    fun shouldNotifyUnavailable(failedGeneration: Long): Boolean = synchronized(lock) {
        !open && lastFailedGeneration == failedGeneration
    }

    fun close(): Long = synchronized(lock) {
        activeGeneration += 1L
        open = false
        lastFailedGeneration = -1L
        activeGeneration
    }
}

/**
 * Camera2 preview + YUV `ImageReader` session holder with live torch control (`FLASH_MODE_TORCH`).
 *
 * All async open/configure/error callbacks are serialized through [CameraSessionCoordinator] so
 * backgrounding (`ON_PAUSE`), deactivation, or disposal never leaks camera devices or surfaces
 * stale callbacks.
 */
internal class Camera2PreviewSessionHolder {
    private val lock = Any()
    private val coordinator = CameraSessionCoordinator(lock = lock)
    private val mainHandler = Handler(Looper.getMainLooper())

    private var thread: HandlerThread? = null
    private var bgHandler: Handler? = null
    private var cameraDevice: CameraDevice? = null
    private var captureSession: CameraCaptureSession? = null
    private var previewRequestBuilder: CaptureRequest.Builder? = null
    private var previewSurface: AndroidSurface? = null
    private var imageReader: ImageReader? = null
    private var flashAvailable: Boolean = false
    private var desiredTorchOn: Boolean = false
    private var lastAnalyzedNanos: Long = 0L

    private data class DetachedResources(
        val session: CameraCaptureSession?,
        val device: CameraDevice?,
        val reader: ImageReader?,
        val surface: AndroidSurface?,
        val thread: HandlerThread?,
    ) {
        fun closeAll() {
            runCatching { session?.close() }
            runCatching { device?.close() }
            runCatching { reader?.close() }
            runCatching { surface?.release() }
            runCatching { thread?.quitSafely() }
        }
    }

    @SuppressLint("MissingPermission")
    fun openRearCamera(
        context: Context,
        surfaceTexture: SurfaceTexture,
        frameDecoder: QrFrameDecoder,
        torchOn: Boolean,
        onFrameDecoded: (String) -> Unit,
        onUnavailable: () -> Unit,
    ): Boolean {
        if (!isCameraPermissionGranted(context)) return false
        close()

        val generation = coordinator.beginOpen()
        val appContext = context.applicationContext ?: context
        val workerThread = runCatching {
            HandlerThread("GoatQrCameraPreview-$generation").apply { start() }
        }.getOrNull() ?: run {
            close()
            return false
        }
        val workerHandler = Handler(workerThread.looper)
        val adoptedThread = synchronized(lock) {
            if (!coordinator.isCurrentActiveLocked(generation)) {
                false
            } else {
                thread = workerThread
                bgHandler = workerHandler
                desiredTorchOn = torchOn
                true
            }
        }
        if (!adoptedThread) {
            runCatching { workerThread.quitSafely() }
            return false
        }

        // Offload Camera2 enumeration, ImageReader allocation, and openCamera binder IPC off the main thread.
        val posted = workerHandler.post {
            openRearCameraOnWorker(
                context = appContext,
                surfaceTexture = surfaceTexture,
                frameDecoder = frameDecoder,
                workerHandler = workerHandler,
                generation = generation,
                onFrameDecoded = onFrameDecoded,
                onUnavailable = onUnavailable,
            )
        }
        if (!posted) {
            handleOpenFailure(generation, onUnavailable)
            return false
        }
        return true
    }

    @SuppressLint("MissingPermission")
    private fun openRearCameraOnWorker(
        context: Context,
        surfaceTexture: SurfaceTexture,
        frameDecoder: QrFrameDecoder,
        workerHandler: Handler,
        generation: Long,
        onFrameDecoded: (String) -> Unit,
        onUnavailable: () -> Unit,
    ) {
        if (!synchronized(lock) { coordinator.isCurrentActiveLocked(generation) }) return
        var createdSurface: AndroidSurface? = null
        var createdReader: ImageReader? = null
        var adopted = false
        val opened = runCatching {
            val manager = context.getSystemService(Context.CAMERA_SERVICE) as? CameraManager
                ?: return@runCatching false
            val cameraId = manager.cameraIdList.firstOrNull { id ->
                manager.getCameraCharacteristics(id)
                    .get(CameraCharacteristics.LENS_FACING) == CameraCharacteristics.LENS_FACING_BACK
            } ?: manager.cameraIdList.firstOrNull() ?: return@runCatching false

            val characteristics = manager.getCameraCharacteristics(cameraId)
            val sensorOrientation = characteristics.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 0
            val hasFlash = characteristics.get(CameraCharacteristics.FLASH_INFO_AVAILABLE) == true

            if (!synchronized(lock) { coordinator.isCurrentActiveLocked(generation) }) {
                return@runCatching true
            }

            val surface = AndroidSurface(surfaceTexture)
            createdSurface = surface
            val reader = ImageReader.newInstance(
                ANALYSIS_WIDTH,
                ANALYSIS_HEIGHT,
                ImageFormat.YUV_420_888,
                ANALYSIS_MAX_IMAGES,
            ).apply {
                setOnImageAvailableListener(
                    { imgReader ->
                        // Acquire, copy luma bytes, and close the Image under the single session
                        // lock so teardown can never close ImageReader mid-plane-read.
                        val copiedFrame: QrCameraFrame? = synchronized(lock) {
                            if (!coordinator.isCurrentActiveLocked(generation) || imageReader !== imgReader) {
                                return@synchronized null
                            }
                            val image = runCatching { imgReader.acquireLatestImage() }.getOrNull()
                                ?: return@synchronized null
                            try {
                                val nowNanos = System.nanoTime()
                                if (nowNanos - lastAnalyzedNanos < ANALYSIS_INTERVAL_NANOS) {
                                    return@synchronized null
                                }
                                lastAnalyzedNanos = nowNanos
                                val yPlane = image.planes.firstOrNull() ?: return@synchronized null
                                val buffer = yPlane.buffer
                                val bytes = ByteArray(buffer.remaining())
                                buffer.get(bytes)
                                QrCameraFrame(
                                    lumaBytes = bytes,
                                    width = image.width,
                                    height = image.height,
                                    rowStride = yPlane.rowStride,
                                    rotationDegrees = sensorOrientation,
                                )
                            } finally {
                                runCatching { image.close() }
                            }
                        }
                        if (copiedFrame == null) return@setOnImageAvailableListener

                        val decoded = runCatching { frameDecoder.decode(copiedFrame) }.getOrNull()
                        if (!decoded.isNullOrBlank() && coordinator.shouldDeliverToMain(generation)) {
                            mainHandler.post {
                                if (coordinator.shouldDeliverToMain(generation)) {
                                    onFrameDecoded(decoded)
                                }
                            }
                        }
                    },
                    workerHandler,
                )
            }
            createdReader = reader

            adopted = synchronized(lock) {
                if (!coordinator.isCurrentActiveLocked(generation)) {
                    false
                } else {
                    previewSurface = surface
                    imageReader = reader
                    flashAvailable = hasFlash
                    true
                }
            }
            if (!adopted) {
                DetachedResources(null, null, reader, surface, null).closeAll()
                return@runCatching true
            }

            manager.openCamera(
                cameraId,
                object : CameraDevice.StateCallback() {
                    override fun onOpened(camera: CameraDevice) {
                        val targets = synchronized(lock) {
                            val decision = coordinator.onDeviceOpened(generation)
                            if (!decision.accept) {
                                null
                            } else {
                                val pSurface = previewSurface
                                val aSurface = imageReader?.surface
                                if (pSurface == null || aSurface == null) {
                                    null
                                } else {
                                    cameraDevice = camera
                                    pSurface to aSurface
                                }
                            }
                        }
                        if (targets == null) {
                            runCatching { camera.close() }
                            return
                        }
                        startPreview(camera, targets.first, targets.second, workerHandler, generation, onUnavailable)
                    }

                    override fun onDisconnected(camera: CameraDevice) {
                        handleDeviceFailure(camera, generation, onUnavailable)
                    }

                    override fun onError(camera: CameraDevice, error: Int) {
                        handleDeviceFailure(camera, generation, onUnavailable)
                    }
                },
                workerHandler,
            )
            true
        }.getOrElse {
            false
        }
        if (!opened) {
            if (!adopted) {
                DetachedResources(null, null, createdReader, createdSurface, null).closeAll()
            }
            handleOpenFailure(generation, onUnavailable)
        }
    }

    private fun handleOpenFailure(generation: Long, onUnavailable: () -> Unit) {
        val (decision, detached) = synchronized(lock) {
            val d = coordinator.onDeviceErrorOrDisconnect(generation)
            val resources = if (d.notifyUnavailable) detachResourcesLocked() else null
            d to resources
        }
        detached?.closeAll()
        if (decision.notifyUnavailable) {
            mainHandler.post {
                if (coordinator.shouldNotifyUnavailable(generation)) {
                    onUnavailable()
                }
            }
        }
    }

    /** Updates torch mode on the live repeating preview request without reopening the camera. */
    fun setTorchEnabled(enabled: Boolean) {
        val update = synchronized(lock) {
            desiredTorchOn = enabled
            if (!flashAvailable) return@synchronized null
            val session = captureSession ?: return@synchronized null
            val builder = previewRequestBuilder ?: return@synchronized null
            val handler = bgHandler ?: return@synchronized null
            applyFlashModeLocked(builder)
            Triple(session, builder.build(), handler)
        } ?: return
        runCatching {
            update.first.setRepeatingRequest(update.second, null, update.third)
        }
    }

    private fun applyFlashModeLocked(builder: CaptureRequest.Builder) {
        if (!flashAvailable) return
        builder.set(
            CaptureRequest.FLASH_MODE,
            if (desiredTorchOn) CaptureRequest.FLASH_MODE_TORCH else CaptureRequest.FLASH_MODE_OFF,
        )
    }

    private fun handleDeviceFailure(
        camera: CameraDevice,
        generation: Long,
        onUnavailable: () -> Unit,
    ) {
        val (decision, detached) = synchronized(lock) {
            val d = coordinator.onDeviceErrorOrDisconnect(generation)
            val resources = if (d.notifyUnavailable) detachResourcesLocked() else null
            d to resources
        }
        runCatching { camera.close() }
        detached?.closeAll()
        if (decision.notifyUnavailable) {
            mainHandler.post {
                if (coordinator.shouldNotifyUnavailable(generation)) {
                    onUnavailable()
                }
            }
        }
    }

    private fun handleSessionFailure(
        session: CameraCaptureSession?,
        generation: Long,
        onUnavailable: () -> Unit,
    ) {
        val (decision, detached) = synchronized(lock) {
            val d = coordinator.onSessionConfigureFailed(generation)
            val resources = if (d.notifyUnavailable) detachResourcesLocked() else null
            d to resources
        }
        runCatching { session?.close() }
        detached?.closeAll()
        if (decision.notifyUnavailable) {
            mainHandler.post {
                if (coordinator.shouldNotifyUnavailable(generation)) {
                    onUnavailable()
                }
            }
        }
    }

    @Suppress("DEPRECATION")
    private fun startPreview(
        camera: CameraDevice,
        previewTarget: AndroidSurface,
        analysisTarget: AndroidSurface,
        workerHandler: Handler,
        generation: Long,
        onUnavailable: () -> Unit,
    ) {
        runCatching {
            val requestBuilder = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                addTarget(previewTarget)
                addTarget(analysisTarget)
            }
            camera.createCaptureSession(
                listOf(previewTarget, analysisTarget),
                object : CameraCaptureSession.StateCallback() {
                    override fun onConfigured(session: CameraCaptureSession) {
                        val initialRequest = synchronized(lock) {
                            val decision = coordinator.onSessionConfigured(generation)
                            if (decision.accept) {
                                captureSession = session
                                previewRequestBuilder = requestBuilder
                                applyFlashModeLocked(requestBuilder)
                                requestBuilder.build()
                            } else {
                                null
                            }
                        }
                        if (initialRequest == null) {
                            runCatching { session.close() }
                            return
                        }
                        val repeatingOk = runCatching {
                            session.setRepeatingRequest(initialRequest, null, workerHandler)
                            true
                        }.getOrDefault(false)
                        if (!repeatingOk) {
                            handleSessionFailure(session, generation, onUnavailable)
                        }
                    }

                    override fun onConfigureFailed(session: CameraCaptureSession) {
                        handleSessionFailure(session, generation, onUnavailable)
                    }
                },
                workerHandler,
            )
        }.onFailure {
            handleSessionFailure(null, generation, onUnavailable)
        }
    }

    fun close() {
        val detached = synchronized(lock) {
            coordinator.close()
            detachResourcesLocked()
        }
        detached.closeAll()
    }

    private fun detachResourcesLocked(): DetachedResources {
        val resources = DetachedResources(
            session = captureSession,
            device = cameraDevice,
            reader = imageReader,
            surface = previewSurface,
            thread = thread,
        )
        captureSession = null
        previewRequestBuilder = null
        cameraDevice = null
        imageReader = null
        previewSurface = null
        bgHandler = null
        thread = null
        flashAvailable = false
        desiredTorchOn = false
        return resources
    }

    companion object {
        private const val ANALYSIS_WIDTH = 640
        private const val ANALYSIS_HEIGHT = 480
        private const val ANALYSIS_MAX_IMAGES = 2
        private const val ANALYSIS_INTERVAL_NANOS = 125_000_000L // ~8 FPS analysis cap
    }
}

internal fun isCameraPermissionGranted(context: Context): Boolean =
    ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED
