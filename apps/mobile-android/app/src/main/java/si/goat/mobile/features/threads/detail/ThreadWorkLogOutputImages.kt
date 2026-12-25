package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.media.DirectDiskRichMediaHost
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.Beta18TurnItemHelpers
import si.goat.mobile.core.rpc.TurnItemDetailMeta
import si.goat.mobile.core.rpc.TurnItemRichMetadataStore
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.media.studio.UnifiedMediaCache
import si.goat.mobile.features.media.studio.attachmentMediaCacheKey
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.media.DecodedMedia
import si.goat.mobile.features.richcontent.media.GalleryEntry
import si.goat.mobile.features.richcontent.media.LocalMediaDecodeDispatcher
import si.goat.mobile.features.richcontent.media.MarkdownImageRef
import si.goat.mobile.features.richcontent.media.MediaImageGalleryDialog
import si.goat.mobile.features.richcontent.media.MessageAttachmentList
import si.goat.mobile.features.richcontent.media.RichMarkdownImage
import si.goat.mobile.features.richcontent.media.isImageAttachment
import si.goat.mobile.features.richcontent.media.loadAndDecodeCachedMedia
import si.goat.mobile.features.richcontent.media.lookupUnifiedDecodedMedia
import si.goat.mobile.features.richcontent.media.resolveMarkdownImageDisplaySize
import si.goat.mobile.features.richcontent.media.rememberConnectionReloads
import si.goat.mobile.features.richcontent.media.richMediaHostScopeTag
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ThreadControlOperationsClient

private val OUTPUT_IMAGE_SHAPE = RoundedCornerShape(8.dp)
private val OUTPUT_IMAGE_PLACEHOLDER_WIDTH = 260.dp

/** The images of a tool's output, each whole and on its own line (RN thread-work-log.tsx:1476-1491); a collage would crop a screenshot. */
@Composable
internal fun WorkLogOutputImages(attachments: List<ComposerAttachment>) {
    val (images, files) = remember(attachments) {
        attachments.map { MessageAttachmentRef(it.id, it.name, it.mimeType.orEmpty(), it.sizeBytes ?: 0L) }
            .partition { isImageAttachment(it.name, it.mimeType) }
    }
    val scope = LocalRichContentScope.current
    var openIndex by remember(images) { mutableStateOf<Int?>(null) }
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        images.forEachIndexed { index, image ->
            if (scope == null) MediaNote(stringResource(R.string.media_image_unavailable)) else WholeOutputImage(scope, image) { openIndex = index }
        }
        if (files.isNotEmpty()) MessageAttachmentList(files)
    }
    val initial = openIndex
    if (initial != null && scope != null) {
        MediaImageGalleryDialog(
            entries = remember(images, scope) { images.map { galleryEntry(scope, it) } },
            initialIndex = initial,
            seedDecoded = emptyMap(),
            onDismiss = { openIndex = null },
        )
    }
}

/** The same cache key as the message collage, so an image is downloaded once however it is drawn. */
private fun outputImageCacheKey(scope: RichContentScope, image: MessageAttachmentRef): String =
    richMediaHostScopeTag(scope.host) + ":" + attachmentMediaCacheKey(scope.environmentId, scope.threadId, image.attachmentId)

private fun galleryEntry(scope: RichContentScope, image: MessageAttachmentRef) = GalleryEntry(
    id = "att:" + image.attachmentId,
    title = image.name,
    contentDescription = image.name,
    mimeType = image.mimeType.ifBlank { "image/png" },
    fallbackName = image.name,
    cacheKey = outputImageCacheKey(scope, image),
    directDiskFetch = (scope.host as? DirectDiskRichMediaHost)?.let { host ->
        { sink -> host.fetchThreadAttachmentToFile(scope.environmentId, scope.threadId, image.attachmentId, sink) }
    },
    load = { scope.host.loadThreadAttachment(scope.environmentId, scope.threadId, image.attachmentId) },
)

@Composable
private fun WholeOutputImage(scope: RichContentScope, image: MessageAttachmentRef, onOpen: () -> Unit) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val dispatcher = LocalMediaDecodeDispatcher.current
    val entry = remember(scope, image) {
        UnifiedMediaCache.initCacheDir(context.applicationContext.cacheDir)
        galleryEntry(scope, image)
    }
    val cacheKey = remember(scope, image) { outputImageCacheKey(scope, image) }
    var attempt by remember(cacheKey) { mutableIntStateOf(0) }
    var decoded by remember(cacheKey) { mutableStateOf(lookupUnifiedDecodedMedia(cacheKey)) }
    val reloads = rememberConnectionReloads(scope, cacheKey, isLoaded = decoded != null && decoded !is DecodedMedia.Failed)
    LaunchedEffect(cacheKey, attempt, reloads.count) {
        if (reloads.count > 0 && decoded is DecodedMedia.Failed) decoded = null
        if (decoded == null) {
            decoded = reloads.track { loadAndDecodeCachedMedia(
                cacheKey = cacheKey,
                fallbackName = entry.fallbackName,
                fallbackMimeType = entry.mimeType,
                dispatcher = dispatcher,
                bypassCache = attempt > 0,
                directDiskFetch = entry.directDiskFetch,
                load = entry.load,
            ) }
        }
    }
    when (val media = decoded) {
        null -> Box(
            Modifier.widthIn(max = OUTPUT_IMAGE_PLACEHOLDER_WIDTH).fillMaxWidth().aspectRatio(16f / 9f).clip(OUTPUT_IMAGE_SHAPE).background(colors.groupedCard),
        )
        is DecodedMedia.Raster -> BoxWithConstraints(Modifier.fillMaxWidth()) {
            val size = resolveMarkdownImageDisplaySize(media.bitmap.width.toFloat(), media.bitmap.height.toFloat(), maxWidth.value)
            Image(
                bitmap = media.imageBitmap,
                contentDescription = stringResource(R.string.action_open_named, image.name),
                contentScale = ContentScale.Fit,
                modifier = (if (size == null) Modifier.fillMaxWidth() else Modifier.size(size.width.dp, size.height.dp))
                    .clip(OUTPUT_IMAGE_SHAPE)
                    .border(BorderStroke(GoatTokens.BorderWidth, colors.border), OUTPUT_IMAGE_SHAPE)
                    .clickable(role = Role.Image, onClick = onOpen),
            )
        }
        is DecodedMedia.Svg -> MessageAttachmentList(remember(image) { listOf(image) })
        else -> MediaUnavailable(onRetry = {
            decoded = null
            attempt++
        })
    }
}

/** An image file the agent opened. The path is literal, as the tool reported it. */
@Composable
internal fun WorkLogViewedImage(path: String, modifier: Modifier = Modifier) =
    RichMarkdownImage(remember(path) { MarkdownImageRef(path, path.substringAfterLast('/'), null) }, modifier)

/**
 * The images of a finished tool call. The feed usually leaves a tool's output out, so the whole item is read when its
 * images are not known yet (RN resource "tool-output-image", mediaMethods.ts:371-410): the host answers with attachments,
 * or with the path of a workspace image the agent viewed. [fallbackPath] is the file the call itself named.
 */
@Composable
internal fun ThreadItemImages(itemId: String, meta: TurnItemDetailMeta?, fallbackPath: String? = null, drawAttachments: Boolean = true) {
    val scope = LocalRichContentScope.current
    val operations = scope?.host as? ThreadControlOperationsClient
    val threadKey = scope?.threadId?.takeIf { it.isNotBlank() }?.let { HostScopedThreadId.parse(it, scope.environmentId).compositeId }
    var attempt by remember(itemId) { mutableIntStateOf(0) }
    var loading by remember(itemId) { mutableStateOf(true) }
    var failed by remember(itemId) { mutableStateOf(false) }
    var fetched by remember(itemId) { mutableStateOf(loadedImages(itemId)) }
    var fetchedPaths by remember(itemId) { mutableStateOf(emptyList<String>()) }
    val attachments = meta?.attachments.orEmpty().ifEmpty { fetched }
    val paths = meta?.viewedImagePaths.orEmpty().ifEmpty { fetchedPaths }
    val known = attachments.isNotEmpty() || paths.isNotEmpty() || (meta != null && (!meta.outputOmitted || meta.outputHasNoImages))
    val reloads = rememberConnectionReloads(scope, itemId, isLoaded = known)
    LaunchedEffect(itemId, operations, threadKey, attempt, known, reloads.count) {
        if (!known && operations != null && threadKey != null) {
            loading = true
            when (val answer = operations.getTurnItem(threadKey, itemId)) {
                is CoreValueResult.Success -> {
                    val output = FileChangeInlineDiffExtractor.unwrapTurnItemJson(answer.value).opt("output")
                    fetchedPaths = Beta18TurnItemHelpers.collectViewedImagePaths(output)
                    TurnItemLazyDetailStore.put(itemId, TurnItemLazyDetailExtractor.extractFromTurnItemResponse(answer.value))
                    fetched = loadedImages(itemId)
                    TurnItemRichMetadataStore.recordViewedImages(itemId, fetchedPaths, none = fetched.isEmpty() && fetchedPaths.isEmpty())
                    failed = false
                }
                is CoreValueResult.Failure -> failed = true
            }
        }
        loading = false
    }
    when {
        attachments.isNotEmpty() || paths.isNotEmpty() -> Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            if (drawAttachments && attachments.isNotEmpty()) WorkLogOutputImages(attachments)
            paths.forEach { WorkLogViewedImage(it) }
        }
        loading && !known -> MediaNote(stringResource(R.string.b22_tools_media_loading))
        fallbackPath != null -> WorkLogViewedImage(fallbackPath)
        else -> MediaUnavailable(onRetry = if (failed) ({ attempt++ }) else null)
    }
}

private fun loadedImages(itemId: String): List<ComposerAttachment> =
    (TurnItemLazyDetailStore.get(itemId) as? TurnItemLazyDetailState.Loaded)?.images.orEmpty()

@Composable
internal fun MediaUnavailable(onRetry: (() -> Unit)?) =
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        MediaNote(stringResource(R.string.b22_tools_media_unavailable), Modifier.weight(1f, fill = false))
        if (onRetry != null) GoatPillButton(stringResource(R.string.b22_tools_media_retry), onClick = onRetry)
    }

@Composable
private fun MediaNote(text: String, modifier: Modifier = Modifier) =
    Text(text, style = PendingNoteStyle, color = GoatTheme.colors.foregroundMuted, modifier = modifier)
