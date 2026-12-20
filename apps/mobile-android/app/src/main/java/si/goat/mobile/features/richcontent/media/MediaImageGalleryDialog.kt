package si.goat.mobile.features.richcontent.media

import android.graphics.Bitmap
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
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
import si.goat.mobile.features.media.studio.CachedDecodedMedia
import si.goat.mobile.features.media.studio.UnifiedMediaCache
import si.goat.mobile.features.media.studio.decodeBoundedAndroidBitmapFromFile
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

internal fun lookupUnifiedDecodedMedia(cacheKey: String): DecodedMedia? =
    when (val hit = UnifiedMediaCache.getMemory(cacheKey)) {
        is CachedDecodedMedia.Raster -> {
            val bmp = hit.bitmap ?: return null
            DecodedMedia.Raster(
                bitmap = bmp,
                imageBitmap = hit.imageBitmap,
                name = hit.name,
                mimeType = hit.mimeType,
                diskFile = hit.diskFile,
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

private fun storeUnifiedDecodedMedia(cacheKey: String, media: DecodedMedia, diskFile: File?) {
    when (media) {
        is DecodedMedia.Raster -> {
            UnifiedMediaCache.putMemory(
                cacheKey,
                CachedDecodedMedia.Raster(
                    bitmap = media.bitmap,
                    imageBitmap = media.imageBitmap,
                    byteCount = si.goat.mobile.features.media.studio.safeBitmapByteCount(media.bitmap),
                    name = media.name,
                    mimeType = media.mimeType,
                    diskFile = diskFile ?: media.diskFile,
                ),
            )
        }
        is DecodedMedia.Svg -> {
            UnifiedMediaCache.putMemory(
                cacheKey,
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
    val bitmap = decodeBoundedAndroidBitmapFromFile(file) ?: return DecodedMedia.Failed(null)
    return DecodedMedia.Raster(
        bitmap = bitmap,
        imageBitmap = bitmap.asImageBitmap(),
        name = fallbackName,
        mimeType = fallbackMimeType.ifBlank { "image/png" },
        diskFile = file,
    )
}

internal suspend fun loadAndDecodeCachedMedia(
    cacheKey: String,
    fallbackName: String,
    fallbackMimeType: String,
    dispatcher: CoroutineDispatcher = Dispatchers.IO,
    bypassCache: Boolean = false,
    directDiskFetch: (suspend (File) -> HostCallResult<Pair<String, String>>)? = null,
    load: suspend () -> HostCallResult<HostMediaPayload>,
): DecodedMedia {
    if (!bypassCache) {
        lookupUnifiedDecodedMedia(cacheKey)?.let { return it }
    }
    return UnifiedMediaCache.withSingleFlight(cacheKey) {
        if (!bypassCache) {
            lookupUnifiedDecodedMedia(cacheKey)?.let { return@withSingleFlight it }
            val diskHit = withContext(dispatcher) { UnifiedMediaCache.getDisk(cacheKey) }
            if (diskHit != null) {
                val decoded = withContext(dispatcher) {
                    decodeFromDiskFile(
                        file = diskHit.file,
                        fallbackName = diskHit.name.ifBlank { fallbackName },
                        fallbackMimeType = diskHit.mimeType.ifBlank { fallbackMimeType },
                    )
                }
                if (decoded !is DecodedMedia.Failed) {
                    storeUnifiedDecodedMedia(cacheKey, decoded, diskHit.file)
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
                            decodeFromDiskFile(committed, resolvedName, resolvedMime)
                        }
                        if (decoded !is DecodedMedia.Failed) {
                            storeUnifiedDecodedMedia(cacheKey, decoded, committed)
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
                val decoded = decodePayloadToMedia(payload.bytes, resolvedName, resolvedMime, diskFile, dispatcher)
                if (decoded !is DecodedMedia.Failed) {
                    storeUnifiedDecodedMedia(cacheKey, decoded, diskFile)
                }
                decoded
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
    val bitmap = decodeBoundedBitmap(bytes, dispatcher = dispatcher)
    if (bitmap != null) {
        DecodedMedia.Raster(
            bitmap = bitmap,
            imageBitmap = bitmap.asImageBitmap(),
            name = resolvedName,
            mimeType = resolvedMime.ifBlank { "image/png" },
            diskFile = diskFile,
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
 * Full-screen image gallery dialog built on top of the shared [ImageLightboxView].
 *
 * Parity references:
 * - RN `components/MediaImagePreview.tsx:21-90`
 * - RN `components/MediaActionsMenu.tsx:11-53`
 * - RN `state/mediaActions.ts:168-230`
 *
 * Lazily loads sibling images off the main thread without disturbing the active page or zoom,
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
                    val key = entry.cacheKey
                    decodedMap[entry.id] = if (key != null) {
                        loadAndDecodeCachedMedia(
                            cacheKey = key,
                            fallbackName = entry.fallbackName,
                            fallbackMimeType = entry.mimeType,
                            dispatcher = decodeDispatcher,
                            bypassCache = retryTick > 0,
                            directDiskFetch = entry.directDiskFetch,
                            load = entry.load,
                        )
                    } else {
                        loadAndDecodeMedia(
                            fallbackName = entry.fallbackName,
                            fallbackMimeType = entry.mimeType,
                            dispatcher = decodeDispatcher,
                            load = entry.load,
                        )
                    }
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
                                                    val ready = if (current is DecodedMedia.Raster || current is DecodedMedia.Svg) {
                                                        current
                                                    } else {
                                                        val key = entry.cacheKey
                                                        val loaded = if (key != null) {
                                                            loadAndDecodeCachedMedia(
                                                                cacheKey = key,
                                                                fallbackName = entry.fallbackName,
                                                                fallbackMimeType = entry.mimeType,
                                                                dispatcher = decodeDispatcher,
                                                                directDiskFetch = entry.directDiskFetch,
                                                                load = entry.load,
                                                            )
                                                        } else {
                                                            loadAndDecodeMedia(
                                                                fallbackName = entry.fallbackName,
                                                                fallbackMimeType = entry.mimeType,
                                                                dispatcher = decodeDispatcher,
                                                                load = entry.load,
                                                            )
                                                        }
                                                        decodedMap[entry.id] = loaded
                                                        loaded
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
                    GalleryPageContent(
                        decoded = decodedMap[item.id],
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
            Image(
                bitmap = decoded.imageBitmap,
                contentDescription = contentDescriptionText,
                contentScale = ContentScale.Fit,
                modifier = Modifier.fillMaxSize(),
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
