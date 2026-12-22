package si.goat.mobile.features.richcontent.media

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.graphics.Bitmap
import android.view.Window
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider
import androidx.core.view.WindowCompat
import java.io.ByteArrayOutputStream
import java.io.File
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.media.DirectDiskRichMediaHost
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.media.studio.CachedDecodedMedia
import si.goat.mobile.features.media.studio.DisplaySizedBitmap
import si.goat.mobile.features.media.studio.MediaDecodeTarget
import si.goat.mobile.features.media.studio.UnifiedMediaCache
import si.goat.mobile.features.media.studio.decodeBitmapForTarget
import si.goat.mobile.features.media.studio.decodeBoundedAndroidBitmapFromFile
import si.goat.mobile.features.media.studio.isAnimatedImageHeader
import si.goat.mobile.features.media.viewer.ImageLightboxView
import si.goat.mobile.features.media.viewer.LightboxImageItem
import si.goat.mobile.features.media.viewer.LightboxImageSource
import si.goat.mobile.designsystem.theme.GoatTokens

internal data class GalleryEntry(
    val id: String,
    val title: String?,
    val contentDescription: String?,
    val mimeType: String,
    val fallbackName: String,
    val reference: MediaReference? = null,
    val cacheKey: String? = null,
    val directDiskFetch: (suspend (File) -> HostCallResult<Pair<String, String>>)? = null,
    val load: suspend () -> HostCallResult<HostMediaPayload>,
)

internal sealed interface DecodedMedia {
    data class Raster(
        val bitmap: Bitmap,
        val imageBitmap: ImageBitmap,
        val name: String,
        val mimeType: String,
        val diskFile: File? = null,
        /** The file has more pixels than [bitmap], which was decoded for a feed image. */
        val reduced: Boolean = false,
        /** The file is a GIF or an animated WebP, and [bitmap] is its first frame. */
        val animated: Boolean = false,
        private val ephemeralBytes: ByteArray? = null,
    ) : DecodedMedia {
        /** Compatibility constructor for callers/tests supplying raw bytes explicitly. */
        constructor(
            bitmap: Bitmap,
            imageBitmap: ImageBitmap,
            bytes: ByteArray,
            name: String,
            mimeType: String,
        ) : this(
            bitmap = bitmap,
            imageBitmap = imageBitmap,
            name = name,
            mimeType = mimeType,
            diskFile = null,
            ephemeralBytes = bytes,
        )

        /**
         * Lazily reads bytes from the L2 disk cache file or encodes [bitmap] on demand; normal
         * display and L1 cache entries never retain raw `ByteArray` payloads in RAM.
         */
        val bytes: ByteArray
            get() {
                ephemeralBytes?.let { return it }
                diskFile?.takeIf { it.isFile && it.length() > 0L }?.let { file ->
                    runCatching { file.readBytes() }.getOrNull()?.let { return it }
                }
                return encodeBitmapPng(bitmap)
            }

        fun hasRetainedRawBytes(): Boolean = ephemeralBytes != null

        /** False when [bytes] could only re-encode the bitmap, so copy and share have to load the file again. */
        fun hasOriginal(): Boolean = ephemeralBytes != null || diskFile?.let { it.isFile && it.length() > 0L } == true

        fun withOriginalBytes(original: ByteArray): Raster = copy(ephemeralBytes = original)

        fun withMaterializedBytes(): Raster =
            if (ephemeralBytes != null) this else copy(ephemeralBytes = bytes)
    }

    data class Svg(
        val xml: String,
        val bytes: ByteArray,
        val name: String,
        val mimeType: String,
    ) : DecodedMedia

    data class Failed(val message: String?) : DecodedMedia
}

private fun encodeBitmapPng(bitmap: Bitmap): ByteArray {
    if (bitmap.isRecycled) return ByteArray(0)
    val out = ByteArrayOutputStream()
    bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
    return out.toByteArray()
}

internal fun richMediaHostScopeTag(host: GoatRichContentHost): String =
    if (host is DirectDiskRichMediaHost) "live" else "host@${System.identityHashCode(host)}"

private fun memoryKey(cacheKey: String, target: MediaDecodeTarget?): String = cacheKey + target?.cacheKeySuffix.orEmpty()

internal fun lookupUnifiedDecodedMedia(cacheKey: String, target: MediaDecodeTarget? = null): DecodedMedia? =
    when (val hit = UnifiedMediaCache.getMemory(memoryKey(cacheKey, target))) {
        is CachedDecodedMedia.Raster -> {
            val bmp = hit.bitmap ?: return null
            DecodedMedia.Raster(
                bitmap = bmp,
                imageBitmap = hit.imageBitmap,
                name = hit.name,
                mimeType = hit.mimeType,
                diskFile = hit.diskFile,
                reduced = hit.reduced,
                animated = hit.animated,
            )
        }
        is CachedDecodedMedia.Svg -> DecodedMedia.Svg(
            xml = hit.xml,
            bytes = hit.xml.toByteArray(Charsets.UTF_8),
            name = hit.name,
            mimeType = hit.mimeType,
        )
        null -> null
    }

private fun storeUnifiedDecodedMedia(cacheKey: String, target: MediaDecodeTarget?, media: DecodedMedia, diskFile: File?) {
    when (media) {
        is DecodedMedia.Raster -> {
            // The viewer reads a full-size image from disk again. In memory it would push out the feed's images.
            if (target == null) return
            UnifiedMediaCache.putMemory(
                memoryKey(cacheKey, target),
                CachedDecodedMedia.Raster(
                    bitmap = media.bitmap,
                    imageBitmap = media.imageBitmap,
                    byteCount = si.goat.mobile.features.media.studio.safeBitmapByteCount(media.bitmap),
                    name = media.name,
                    mimeType = media.mimeType,
                    diskFile = diskFile ?: media.diskFile,
                    reduced = media.reduced,
                    animated = media.animated,
                ),
            )
        }
        is DecodedMedia.Svg -> {
            UnifiedMediaCache.putMemory(
                memoryKey(cacheKey, target),
                CachedDecodedMedia.Svg(
                    xml = media.xml,
                    byteCount = (media.xml.length * 2).coerceAtLeast(1),
                    name = media.name,
                    mimeType = media.mimeType,
                    diskFile = diskFile,
                ),
            )
        }
        is DecodedMedia.Failed -> Unit
    }
}

private fun decodeFromDiskFile(
    file: File,
    fallbackName: String,
    fallbackMimeType: String,
    target: MediaDecodeTarget?,
): DecodedMedia {
    val head = runCatching {
        file.inputStream().use { stream ->
            val buf = ByteArray(512)
            val n = stream.read(buf)
            if (n > 0) buf.copyOf(n) else ByteArray(0)
        }
    }.getOrDefault(ByteArray(0))
    if (isSvgPayload(fallbackName, fallbackMimeType, head)) {
        val raw = runCatching { file.readBytes() }.getOrNull() ?: return DecodedMedia.Failed(null)
        val xml = decodeSvgXml(raw) ?: return DecodedMedia.Failed(null)
        return DecodedMedia.Svg(xml = xml, bytes = raw, name = fallbackName, mimeType = "image/svg+xml")
    }
    val decoded = if (target != null) {
        decodeBitmapForTarget(file, target)
    } else {
        decodeBoundedAndroidBitmapFromFile(file)?.let { DisplaySizedBitmap(it, reduced = false) }
    } ?: return DecodedMedia.Failed(null)
    return DecodedMedia.Raster(
        bitmap = decoded.bitmap,
        imageBitmap = decoded.bitmap.asImageBitmap(),
        name = fallbackName,
        mimeType = fallbackMimeType.ifBlank { "image/png" },
        diskFile = file,
        reduced = decoded.reduced,
        animated = isAnimatedImageHeader(head),
    )
}

/** Decodes for [target], or at full size when it is null. Both sizes share one download and one file on disk. */
internal suspend fun loadAndDecodeCachedMedia(
    cacheKey: String,
    fallbackName: String,
    fallbackMimeType: String,
    dispatcher: CoroutineDispatcher = Dispatchers.IO,
    bypassCache: Boolean = false,
    target: MediaDecodeTarget? = null,
    directDiskFetch: (suspend (File) -> HostCallResult<Pair<String, String>>)? = null,
    load: suspend () -> HostCallResult<HostMediaPayload>,
): DecodedMedia {
    if (!bypassCache) {
        lookupUnifiedDecodedMedia(cacheKey, target)?.let { return it }
    }
    return UnifiedMediaCache.withSingleFlight(cacheKey) {
        if (!bypassCache) {
            lookupUnifiedDecodedMedia(cacheKey, target)?.let { return@withSingleFlight it }
            val diskHit = withContext(dispatcher) { UnifiedMediaCache.getDisk(cacheKey) }
            if (diskHit != null) {
                val decoded = withContext(dispatcher) {
                    decodeFromDiskFile(
                        file = diskHit.file,
                        fallbackName = diskHit.name.ifBlank { fallbackName },
                        fallbackMimeType = diskHit.mimeType.ifBlank { fallbackMimeType },
                        target = target,
                    )
                }
                if (decoded !is DecodedMedia.Failed) {
                    storeUnifiedDecodedMedia(cacheKey, target, decoded, diskHit.file)
                    return@withSingleFlight decoded
                }
            }
        }
        if (directDiskFetch != null) {
            val staging = withContext(dispatcher) { UnifiedMediaCache.prepareDiskStagingFile(cacheKey) }
            when (val res = withContext(dispatcher) { directDiskFetch(staging) }) {
                is HostCallResult.Failure -> {
                    withContext(dispatcher) { staging.delete() }
                    return@withSingleFlight DecodedMedia.Failed(res.error.displayMessage)
                }
                is HostCallResult.Success -> {
                    val (fetchedName, fetchedMime) = res.value
                    val resolvedName = fetchedName.ifBlank { fallbackName }
                    val resolvedMime = fetchedMime.ifBlank { fallbackMimeType }
                    val committed = withContext(dispatcher) {
                        UnifiedMediaCache.commitDiskStagingFile(cacheKey, staging, mimeType = resolvedMime, name = resolvedName)
                    }
                    if (committed != null) {
                        val decoded = withContext(dispatcher) {
                            decodeFromDiskFile(committed, resolvedName, resolvedMime, target)
                        }
                        if (decoded !is DecodedMedia.Failed) {
                            storeUnifiedDecodedMedia(cacheKey, target, decoded, committed)
                        }
                        return@withSingleFlight decoded
                    }
                    withContext(dispatcher) { staging.delete() }
                }
            }
        }
        val result = withContext(dispatcher) { load() }
        when (result) {
            is HostCallResult.Failure -> DecodedMedia.Failed(result.error.displayMessage)
            is HostCallResult.Success -> {
                val payload = result.value
                val resolvedName = payload.name.ifBlank { fallbackName }
                val resolvedMime = payload.mimeType.ifBlank { fallbackMimeType }
                val diskFile = withContext(dispatcher) {
                    UnifiedMediaCache.putDiskBytes(cacheKey, payload.bytes, mimeType = resolvedMime, name = resolvedName)
                }
                val decoded = decodePayloadToMedia(payload.bytes, resolvedName, resolvedMime, diskFile, dispatcher, target)
                if (decoded !is DecodedMedia.Failed) {
                    storeUnifiedDecodedMedia(cacheKey, target, decoded, diskFile)
                }
                // Without a file on disk, copy and share need the bytes that were just downloaded.
                if (target == null && diskFile == null && decoded is DecodedMedia.Raster) {
                    decoded.withOriginalBytes(payload.bytes)
                } else {
                    decoded
                }
            }
        }
    }
}

private suspend fun decodePayloadToMedia(
    bytes: ByteArray,
    resolvedName: String,
    resolvedMime: String,
    diskFile: File?,
    dispatcher: CoroutineDispatcher,
    target: MediaDecodeTarget? = null,
): DecodedMedia = if (isSvgPayload(resolvedName, resolvedMime, bytes)) {
    val xml = decodeSvgXml(bytes)
    if (xml != null) {
        DecodedMedia.Svg(
            xml = xml,
            bytes = bytes,
            name = resolvedName,
            mimeType = "image/svg+xml",
        )
    } else {
        DecodedMedia.Failed(null)
    }
} else {
    val decoded = if (target != null) {
        withContext(dispatcher) { decodeBitmapForTarget(bytes, target) }
    } else {
        decodeBoundedBitmap(bytes, MAX_VIEWER_DIMENSION_PX, dispatcher)?.let { DisplaySizedBitmap(it, reduced = false) }
    }
    if (decoded != null) {
        DecodedMedia.Raster(
            bitmap = decoded.bitmap,
            imageBitmap = decoded.bitmap.asImageBitmap(),
            name = resolvedName,
            mimeType = resolvedMime.ifBlank { "image/png" },
            diskFile = diskFile,
            reduced = decoded.reduced,
            animated = isAnimatedImageHeader(bytes),
        )
    } else {
        DecodedMedia.Failed(null)
    }
}

internal suspend fun loadAndDecodeMedia(
    fallbackName: String,
    fallbackMimeType: String,
    dispatcher: CoroutineDispatcher = Dispatchers.IO,
    load: suspend () -> HostCallResult<HostMediaPayload>,
): DecodedMedia {
    val result = withContext(dispatcher) { load() }
    return when (result) {
        is HostCallResult.Failure -> DecodedMedia.Failed(result.error.displayMessage)
        is HostCallResult.Success -> {
            val payload = result.value
            val resolvedName = payload.name.ifBlank { fallbackName }
            val resolvedMime = payload.mimeType.ifBlank { fallbackMimeType }
            decodePayloadToMedia(payload.bytes, resolvedName, resolvedMime, diskFile = null, dispatcher = dispatcher)
        }
    }
}

private val PLACEHOLDER_BITMAP: ImageBitmap by lazy {
    Bitmap.createBitmap(1, 1, Bitmap.Config.ARGB_8888).asImageBitmap()
}

/**
 * Longest side the viewer decodes, the same as [decodeBoundedAndroidBitmapFromFile] keeps for a file. The default of
 * [decodeBoundedBitmap] would halve a 1179x2556 screenshot.
 */
private const val MAX_VIEWER_DIMENSION_PX: Int = 4095

/** Loads this image for [target], or at full size when it is null. */
private suspend fun GalleryEntry.decode(
    dispatcher: CoroutineDispatcher,
    target: MediaDecodeTarget?,
    bypassCache: Boolean = false,
): DecodedMedia {
    val key = cacheKey ?: return loadAndDecodeMedia(fallbackName, mimeType, dispatcher, load)
    return loadAndDecodeCachedMedia(
        cacheKey = key,
        fallbackName = fallbackName,
        fallbackMimeType = mimeType,
        dispatcher = dispatcher,
        bypassCache = bypassCache,
        target = target,
        directDiskFetch = directDiskFetch,
        load = load,
    )
}

/**
 * Full-screen image gallery dialog built on top of the shared [ImageLightboxView].
 *
 * Parity references:
 * - RN `components/MediaImagePreview.tsx:21-90`
 * - RN `components/MediaActionsMenu.tsx:11-53`
 * - RN `state/mediaActions.ts:168-230`
 *
 * Loads sibling images at feed size off the main thread without disturbing the active page or zoom, and the page
 * on screen at full resolution,
 * exposes RN's `MediaActionsMenu` and source caption in the header, and renders raster, SVG,
 * loading, and retryable error pages consistently.
 */
@Composable
internal fun MediaImageGalleryDialog(
    entries: List<GalleryEntry>,
    initialIndex: Int,
    seedDecoded: Map<String, DecodedMedia>,
    onDismiss: () -> Unit,
) {
    if (entries.isEmpty()) return

    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val decodeDispatcher = LocalMediaDecodeDispatcher.current
    val previewTarget = rememberFittedDecodeTarget()
    val entryIds = remember(entries) { entries.map { it.id } }
    val decodedMap = remember(entryIds) {
        mutableStateMapOf<String, DecodedMedia>().apply { putAll(seedDecoded) }
    }
    var retryTick by remember { mutableIntStateOf(0) }
    var busyAction by remember { mutableStateOf<MediaActionId?>(null) }
    var actionError by remember { mutableStateOf<MediaActionError?>(null) }

    // Load any gallery entries that were not already decoded by the thumbnail/inline view.
    LaunchedEffect(entryIds, retryTick) {
        entries.forEach { entry ->
            val existing = decodedMap[entry.id]
            if (existing == null || existing is DecodedMedia.Failed) {
                launch {
                    decodedMap[entry.id] = entry.decode(decodeDispatcher, previewTarget, bypassCache = retryTick > 0)
                }
            }
        }
    }

    val lightboxItems = entries.map { entry ->
        val decoded = decodedMap[entry.id]
        val source = when (decoded) {
            is DecodedMedia.Raster -> LightboxImageSource.BitmapSource(decoded.imageBitmap)
            else -> LightboxImageSource.BitmapSource(PLACEHOLDER_BITMAP)
        }
        val mime = when (decoded) {
            is DecodedMedia.Raster -> decoded.mimeType
            is DecodedMedia.Svg -> decoded.mimeType
            else -> entry.mimeType
        }
        LightboxImageItem(
            id = entry.id,
            title = entry.title,
            contentDescription = entry.contentDescription,
            mimeType = mime,
            source = source,
        )
    }

    val safeStartIndex = clampGalleryIndex(initialIndex, entries.size)

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(
            usePlatformDefaultWidth = false,
            decorFitsSystemWindows = false,
        ),
    ) {
        LightStatusBarIcons()
        Box(modifier = Modifier.fillMaxSize()) {
            ImageLightboxView(
                images = lightboxItems,
                initialIndex = safeStartIndex,
                onDismiss = onDismiss,
                headerCaption = { item ->
                    val entry = entries.firstOrNull { it.id == item.id }
                    mediaActionsTitle(entry?.reference)
                },
                headerActions = { item ->
                    val entry = entries.firstOrNull { it.id == item.id }
                    if (entry != null) {
                        val decoded = decodedMap[entry.id]
                        val resolvedMime = when (decoded) {
                            is DecodedMedia.Raster -> decoded.mimeType
                            is DecodedMedia.Svg -> decoded.mimeType
                            else -> entry.mimeType
                        }
                        val actions = remember(entry.reference, resolvedMime, busyAction, context) {
                            buildMediaActions(
                                MediaActionAvailability(
                                    reference = entry.reference,
                                    mimeType = resolvedMime,
                                    canOpenInFileViewer = true,
                                    canShare = true,
                                    canCopyImage = true,
                                    isCopyingImage = busyAction == MediaActionId.COPY_IMAGE,
                                    isSharing = busyAction == MediaActionId.SAVE,
                                    isOpeningFileViewer = busyAction == MediaActionId.OPEN_FILE,
                                ),
                                resources = context.resources,
                            )
                        }
                        MediaActionsMenuButton(
                            title = mediaActionsTitle(entry.reference),
                            actions = actions,
                            iconTint = GoatTokens.DarkPrimaryInk,
                            onSelect = { actionId ->
                                val isAsync = actionId == MediaActionId.OPEN_FILE ||
                                    actionId == MediaActionId.COPY_IMAGE ||
                                    actionId == MediaActionId.SAVE
                                if (!isAsync || busyAction == null) {
                                    scope.launch {
                                        if (isAsync) busyAction = actionId
                                        try {
                                            val error = executeMediaAction(
                                                actionId = actionId,
                                                context = context,
                                                reference = entry.reference,
                                                resolveMedia = {
                                                    val current = decodedMap[entry.id]
                                                    val ready = if (current != null && current.hasOriginalMedia()) {
                                                        current
                                                    } else {
                                                        entry.decode(decodeDispatcher, target = null).also {
                                                            if (current !is DecodedMedia.Raster) decodedMap[entry.id] = it
                                                        }
                                                    }
                                                    if (ready is DecodedMedia.Raster) {
                                                        withContext(decodeDispatcher) { ready.withMaterializedBytes() }
                                                    } else {
                                                        ready
                                                    }
                                                },
                                                io = decodeDispatcher,
                                            )
                                            if (error != null) actionError = error
                                        } finally {
                                            if (busyAction == actionId) busyAction = null
                                        }
                                    }
                                }
                            },
                        )
                    }
                },
                imageContent = { item ->
                    val preview = decodedMap[item.id]
                    val needsFullSize = preview is DecodedMedia.Raster && preview.reduced
                    var fullSize by remember(item.id) { mutableStateOf<DecodedMedia.Raster?>(null) }
                    // Only pages on screen are composed, so a full-size bitmap is dropped when its page leaves.
                    LaunchedEffect(item.id, needsFullSize) {
                        val entry = entries.firstOrNull { it.id == item.id }
                        if (needsFullSize && fullSize == null && entry != null) {
                            fullSize = entry.decode(decodeDispatcher, target = null) as? DecodedMedia.Raster
                        }
                    }
                    GalleryPageContent(
                        decoded = fullSize ?: preview,
                        contentDescriptionText = item.contentDescription
                            ?: item.title
                            ?: stringResource(R.string.media_studio_kind_image),
                        onRetry = {
                            decodedMap.remove(item.id)
                            retryTick++
                        },
                    )
                },
            )

            actionError?.let { error ->
                MediaActionErrorDialog(
                    error = error,
                    onDismiss = { actionError = null },
                )
            }
        }
    }
}

@Composable
private fun GalleryPageContent(
    decoded: DecodedMedia?,
    contentDescriptionText: String,
    onRetry: () -> Unit,
) {
    when (decoded) {
        is DecodedMedia.Raster -> {
            DecodedRasterImage(
                raster = decoded,
                contentDescription = contentDescriptionText,
                contentScale = ContentScale.Fit,
                modifier = Modifier.fillMaxSize(),
                playWhenMotionIsReduced = true,
            )
        }
        is DecodedMedia.Svg -> {
            LockedDownSvgView(
                svgXml = decoded.xml,
                contentDescriptionText = contentDescriptionText,
                modifier = Modifier.fillMaxSize(),
            )
        }
        is DecodedMedia.Failed -> {
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.padding(24.dp),
            ) {
                Text(
                    text = decoded.message?.let {
                        stringResource(R.string.media_image_unavailable_detail, it)
                    } ?: stringResource(R.string.media_image_unavailable),
                    style = MaterialTheme.typography.bodyMedium,
                    color = GoatTokens.DarkColors.foregroundMuted,
                    textAlign = TextAlign.Center,
                )
                TextButton(
                    onClick = onRetry,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = stringResource(R.string.action_try_again),
                        color = GoatTokens.DarkPrimaryInk,
                    )
                }
            }
        }
        null -> {
            val loadingImageText = stringResource(R.string.media_loading_image)
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier
                    .padding(24.dp)
                    .semantics { contentDescription = loadingImageText },
            ) {
                CircularProgressIndicator(
                    color = GoatTokens.DarkPrimaryInk,
                    strokeWidth = 2.dp,
                    modifier = Modifier.size(28.dp),
                )
                Text(
                    text = loadingImageText,
                    style = MaterialTheme.typography.bodySmall,
                    color = GoatTokens.DarkColors.foregroundMuted,
                )
            }
        }
    }
}

/** True when sharing or copying this media gives the person the file itself. */
internal fun DecodedMedia.hasOriginalMedia(): Boolean =
    this is DecodedMedia.Svg || (this is DecodedMedia.Raster && hasOriginal())

/**
 * Background of a dark overlay inside a page. A pushed page starts below the status bar, and the navigation host paints
 * the strip behind the bar in the theme's screen color. An overlay as wide as the window paints [color] over that strip
 * and turns the icons light. Beside a rail or a list, or below a fold, the bar lies over light content, so the strip and
 * the icons stay as the theme has them.
 */
@Composable
internal fun Modifier.darkOverlayBackground(color: Color): Modifier {
    val windowView = LocalView.current.rootView
    val statusBarHeight = WindowInsets.statusBars.getTop(LocalDensity.current)
    var ownsStatusBar by remember { mutableStateOf(false) }
    var stripHeight by remember { mutableFloatStateOf(0f) }
    if (ownsStatusBar) LightStatusBarIcons()
    return onGloballyPositioned { overlay ->
        val top = overlay.positionInWindow().y
        ownsStatusBar = overlay.size.width >= windowView.width && top <= statusBarHeight
        stripHeight = if (ownsStatusBar) top.coerceAtLeast(0f) else 0f
    }.drawBehind { drawRect(color, Offset(0f, -stripHeight), Size(size.width, size.height + stripHeight)) }
}

/**
 * Keeps the clock and battery icons light while a dark full-screen surface is open, whatever the app theme is. They
 * follow the theme again when it closes.
 */
@Composable
internal fun LightStatusBarIcons() {
    val view = LocalView.current
    val themeWantsDarkIcons by rememberUpdatedState(!GoatTheme.colors.isDark)
    val statusBars = remember(view) {
        listOfNotNull((view.parent as? DialogWindowProvider)?.window, view.context.activityWindow())
            .map { WindowCompat.getInsetsController(it, it.decorView) }
    }
    SideEffect { statusBars.forEach { it.isAppearanceLightStatusBars = false } }
    DisposableEffect(statusBars) {
        onDispose { statusBars.forEach { it.isAppearanceLightStatusBars = themeWantsDarkIcons } }
    }
}

private tailrec fun Context.activityWindow(): Window? = when (this) {
    is Activity -> window
    is ContextWrapper -> baseContext.activityWindow()
    else -> null
}
