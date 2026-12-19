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
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.HostCallResult
import si.goat.mobile.core.HostMediaPayload
import si.goat.mobile.features.mediaviewer.ImageLightboxView
import si.goat.mobile.features.mediaviewer.LightboxImageItem
import si.goat.mobile.features.mediaviewer.LightboxImageSource
import si.goat.mobile.ui.theme.GoatTokens

internal data class GalleryEntry(
    val id: String,
    val title: String?,
    val contentDescription: String?,
    val mimeType: String,
    val fallbackName: String,
    val reference: MediaReference? = null,
    val load: suspend () -> HostCallResult<HostMediaPayload>,
)

internal sealed interface DecodedMedia {
    data class Raster(
        val bitmap: Bitmap,
        val imageBitmap: ImageBitmap,
        val bytes: ByteArray,
        val name: String,
        val mimeType: String,
    ) : DecodedMedia

    data class Svg(
        val xml: String,
        val bytes: ByteArray,
        val name: String,
        val mimeType: String,
    ) : DecodedMedia

    data class Failed(val message: String?) : DecodedMedia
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
            if (isSvgPayload(resolvedName, resolvedMime, payload.bytes)) {
                val xml = decodeSvgXml(payload.bytes)
                if (xml != null) {
                    DecodedMedia.Svg(
                        xml = xml,
                        bytes = payload.bytes,
                        name = resolvedName,
                        mimeType = "image/svg+xml",
                    )
                } else {
                    DecodedMedia.Failed(null)
                }
            } else {
                val bitmap = decodeBoundedBitmap(payload.bytes, dispatcher = dispatcher)
                if (bitmap != null) {
                    DecodedMedia.Raster(
                        bitmap = bitmap,
                        imageBitmap = bitmap.asImageBitmap(),
                        bytes = payload.bytes,
                        name = resolvedName,
                        mimeType = resolvedMime.ifBlank { "image/png" },
                    )
                } else {
                    DecodedMedia.Failed(null)
                }
            }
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
                    decodedMap[entry.id] = loadAndDecodeMedia(
                        fallbackName = entry.fallbackName,
                        fallbackMimeType = entry.mimeType,
                        dispatcher = decodeDispatcher,
                        load = entry.load,
                    )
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
                                                    if (current is DecodedMedia.Raster || current is DecodedMedia.Svg) {
                                                        current
                                                    } else {
                                                        loadAndDecodeMedia(
                                                            fallbackName = entry.fallbackName,
                                                            fallbackMimeType = entry.mimeType,
                                                            dispatcher = decodeDispatcher,
                                                            load = entry.load,
                                                        ).also { decodedMap[entry.id] = it }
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
