package si.goat.mobile.features.richcontent.media

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.media.DirectDiskRichMediaHost
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.features.media.studio.UnifiedMediaCache
import si.goat.mobile.features.media.studio.markdownImageCacheKey
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.threads.attach.inferVideoMimeType
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import kotlin.math.min

private val MARKDOWN_IMAGE_CORNER_RADIUS = 10.dp

/**
 * Renders a Markdown image (`![alt](src)`) inside a thread feed, artifact, or Markdown document.
 *
 * Parity references:
 * - RN `features/threads/thread-feed/useThreadFeedMarkdown.tsx:396-470`
 * - RN `features/artifacts/ArtifactsBrowser.tsx:726-732` -> `GoatBotMarkdown` (`threadId = null`)
 * - RN `components/markdown/MarkdownImage.tsx` (`ThreadMarkdownImageView`, `ThreadMarkdownImage`)
 * - RN `components/MediaActionsMenu.tsx`, `state/mediaActions.ts`
 * - RN `components/markdown/markdownImageSize.ts`
 *
 * Loads bytes off-main through [LocalRichContentScope] `host.loadThreadImage` (with nullable
 * `threadId` so artifact and bot Markdown images load against the environment), fits the image
 * using RN's 480dp max-width / 480dp max-height rules and 10dp rounded border, exposes RN's
 * long-press `MediaActionsMenu`, and opens the full gallery in `ImageLightboxView` on tap.
 * Only a missing host scope falls back to RN's link-text rendering.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun RichMarkdownImage(
    image: MarkdownImageRef,
    modifier: Modifier = Modifier,
    gallery: List<MarkdownImageRef> = listOf(image),
) {
    val scope = LocalRichContentScope.current
    if (isMarkdownVideoSource(image.source) && isAllowedMarkdownVideoHref(image.source)) {
        ThreadInlineMarkdownVideoCard(
            source = image.source,
            label = image.alt.trim().ifEmpty {
                image.title?.trim().orEmpty().ifEmpty { videoFileNameFromSource(image.source) }
            },
            mimeType = inferVideoMimeType(image.source, null),
            scope = scope,
            modifier = modifier,
        )
        return
    }
    val colors = GoatTheme.colors
    val defaultImageLabel = stringResource(R.string.media_studio_kind_image)
    val fallbackLabel = remember(image, defaultImageLabel) {
        markdownImageFallbackLabel(image, defaultImageLabel)
    }

    // Only a missing host scope falls back to link text; null/blank threadId loads against the machine (artifacts).
    if (scope == null) {
        GoatSelectionContainer {
            Text(
                text = fallbackLabel,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.link,
                modifier = modifier.semantics { contentDescription = fallbackLabel },
            )
        }
        return
    }

    val context = LocalContext.current
    val coroutineScope = rememberCoroutineScope()
    val decodeDispatcher = LocalMediaDecodeDispatcher.current
    val threadId = scope.threadId?.trim()?.takeIf { it.isNotEmpty() }
    val defaultMimeType = remember(image.source) {
        if (isSvgImageSource(image.source)) "image/svg+xml" else "image/png"
    }
    val reference = remember(image.source) { resolveMediaReference(image.source) }
    val decodeTarget = rememberFittedDecodeTarget()

    val cacheKey = remember(scope.host, scope.environmentId, threadId, image.source) {
        UnifiedMediaCache.initCacheDir(context.applicationContext.cacheDir)
        "${richMediaHostScopeTag(scope.host)}:${markdownImageCacheKey(scope.environmentId, threadId, image.source)}"
    }
    var retryRevision by remember(cacheKey) { mutableIntStateOf(0) }
    var decoded by remember(cacheKey) {
        mutableStateOf<DecodedMedia?>(lookupUnifiedDecodedMedia(cacheKey, decodeTarget))
    }
    var loading by remember(cacheKey) { mutableStateOf(decoded == null) }
    var galleryOpen by remember { mutableStateOf(false) }
    var menuExpanded by remember { mutableStateOf(false) }
    var busyAction by remember { mutableStateOf<MediaActionId?>(null) }
    var actionError by remember { mutableStateOf<MediaActionError?>(null) }

    val reloads = rememberConnectionReloads(scope, cacheKey, isLoaded = decoded != null && decoded !is DecodedMedia.Failed)

    LaunchedEffect(cacheKey, decodeTarget, retryRevision, reloads.count) {
        if (retryRevision == 0) {
            val hit = lookupUnifiedDecodedMedia(cacheKey, decodeTarget)
            if (hit != null) {
                decoded = hit
                loading = false
                return@LaunchedEffect
            }
        }
        loading = true
        val directHost = scope.host as? DirectDiskRichMediaHost
        decoded = reloads.track { loadAndDecodeCachedMedia(
            cacheKey = cacheKey,
            fallbackName = fallbackLabel,
            fallbackMimeType = defaultMimeType,
            dispatcher = decodeDispatcher,
            bypassCache = retryRevision > 0,
            target = decodeTarget,
            directDiskFetch = directHost?.let { host ->
                { sink -> host.fetchThreadImageToFile(scope.environmentId, threadId, image.source, sink) }
            },
            load = { scope.host.loadThreadImage(scope.environmentId, threadId, image.source) },
        ) }
        loading = false
    }

    val resolvedMimeType = when (val state = decoded) {
        is DecodedMedia.Raster -> state.mimeType
        is DecodedMedia.Svg -> state.mimeType
        else -> defaultMimeType
    }
    val mediaActions = remember(reference, resolvedMimeType, busyAction, context) {
        buildMediaActions(
            MediaActionAvailability(
                reference = reference,
                mimeType = resolvedMimeType,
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
    val menuTitle = remember(reference) { mediaActionsTitle(reference) }
    val onSelectMediaAction: (MediaActionId) -> Unit = { actionId ->
        val isAsync = actionId == MediaActionId.OPEN_FILE ||
            actionId == MediaActionId.COPY_IMAGE ||
            actionId == MediaActionId.SAVE
        if (!isAsync || busyAction == null) {
            coroutineScope.launch {
                if (isAsync) busyAction = actionId
                try {
                    val error = executeMediaAction(
                        actionId = actionId,
                        context = context,
                        reference = reference,
                        resolveMedia = {
                            val current = decoded
                            val ready = if (current != null && current.hasOriginalMedia()) {
                                current
                            } else {
                                val directHost = scope.host as? DirectDiskRichMediaHost
                                loadAndDecodeCachedMedia(
                                    cacheKey = cacheKey,
                                    fallbackName = fallbackLabel,
                                    fallbackMimeType = defaultMimeType,
                                    dispatcher = decodeDispatcher,
                                    directDiskFetch = directHost?.let { host ->
                                        { sink -> host.fetchThreadImageToFile(scope.environmentId, threadId, image.source, sink) }
                                    },
                                    load = {
                                        scope.host.loadThreadImage(scope.environmentId, threadId, image.source)
                                    },
                                ).also { if (current !is DecodedMedia.Raster) decoded = it }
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
    }

    val shape = RoundedCornerShape(MARKDOWN_IMAGE_CORNER_RADIUS)
    val accessibilityLabel = image.alt.trim().ifEmpty {
        stringResource(R.string.media_markdown_image_a11y)
    }
    val openLongPressMenu: (() -> Unit)? = if (mediaActions.isNotEmpty()) {
        { menuExpanded = true }
    } else {
        null
    }
    val longPressLabel: String? = if (mediaActions.isNotEmpty()) {
        stringResource(R.string.media_actions_a11y)
    } else {
        null
    }

    BoxWithConstraints(modifier = modifier.fillMaxWidth()) {
        val availableWidthDp = maxWidth.value.coerceAtLeast(1f)
        val placeholderWidthDp = min(availableWidthDp, MARKDOWN_IMAGE_MAX_WIDTH)

        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Box {
                when (val state = decoded) {
                    is DecodedMedia.Raster -> {
                        val displaySize = resolveMarkdownImageDisplaySize(
                            sourceWidth = state.bitmap.width.toFloat(),
                            sourceHeight = state.bitmap.height.toFloat(),
                            availableWidth = availableWidthDp,
                        )
                        val frameModifier = if (displaySize != null) {
                            Modifier
                                .width(displaySize.width.dp)
                                .height(displaySize.height.dp)
                        } else {
                            Modifier
                                .width(placeholderWidthDp.dp)
                                .aspectRatio(16f / 9f)
                        }

                        Surface(
                            shape = shape,
                            color = colors.groupedCard,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            modifier = frameModifier
                                .heightIn(min = GoatTokens.MinTouchTarget)
                                .widthIn(min = GoatTokens.MinTouchTarget)
                                .clip(shape)
                                .combinedClickable(
                                    role = Role.Image,
                                    onClick = { galleryOpen = true },
                                    onLongClick = openLongPressMenu,
                                    onLongClickLabel = longPressLabel,
                                )
                                .semantics { contentDescription = accessibilityLabel },
                        ) {
                            DecodedRasterImage(
                                raster = state,
                                contentDescription = null,
                                contentScale = ContentScale.Fit,
                                modifier = Modifier.fillMaxSize(),
                                target = decodeTarget,
                            )
                        }
                    }

                    is DecodedMedia.Svg -> {
                        val intrinsic = remember(state.xml) { resolveSvgIntrinsicSize(state.xml) }
                        val displaySize = intrinsic?.let {
                            resolveMarkdownImageDisplaySize(it.width, it.height, availableWidthDp)
                        }
                        val frameModifier = if (displaySize != null) {
                            Modifier
                                .width(displaySize.width.dp)
                                .height(displaySize.height.dp)
                        } else {
                            Modifier
                                .width(placeholderWidthDp.dp)
                                .aspectRatio(16f / 9f)
                        }

                        Surface(
                            shape = shape,
                            color = colors.groupedCard,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            modifier = frameModifier
                                .heightIn(min = GoatTokens.MinTouchTarget)
                                .widthIn(min = GoatTokens.MinTouchTarget)
                                .clip(shape),
                        ) {
                            Box(modifier = Modifier.fillMaxSize()) {
                                LockedDownSvgView(
                                    svgXml = state.xml,
                                    contentDescriptionText = "",
                                    modifier = Modifier.fillMaxSize(),
                                )
                                Box(
                                    modifier = Modifier
                                        .fillMaxSize()
                                        .combinedClickable(
                                            role = Role.Image,
                                            onClick = { galleryOpen = true },
                                            onLongClick = openLongPressMenu,
                                            onLongClickLabel = longPressLabel,
                                        )
                                        .semantics { contentDescription = accessibilityLabel },
                                )
                            }
                        }
                    }

                    is DecodedMedia.Failed -> {
                        val isRetrying = loading && retryRevision > 0
                        val retryImageA11y = stringResource(R.string.media_retry_image_a11y)
                        val failureCopy = if (isRetrying) {
                            stringResource(R.string.media_retrying_image)
                        } else {
                            val detail = state.message
                            val base = if (detail != null) {
                                stringResource(R.string.media_image_unavailable_detail, detail)
                            } else {
                                stringResource(R.string.media_image_unavailable)
                            }
                            stringResource(R.string.media_tap_to_retry_suffix, base)
                        }

                        Surface(
                            shape = shape,
                            color = colors.groupedCard,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            modifier = Modifier
                                .width(placeholderWidthDp.dp)
                                .heightIn(min = GoatTokens.MinTouchTarget)
                                .clip(shape)
                                .combinedClickable(
                                    enabled = !isRetrying,
                                    role = Role.Button,
                                    onClick = { retryRevision++ },
                                    onLongClick = openLongPressMenu,
                                    onLongClickLabel = longPressLabel,
                                )
                                .semantics {
                                    contentDescription = retryImageA11y
                                    stateDescription = failureCopy
                                },
                        ) {
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 12.dp, vertical = 14.dp),
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                Text(
                                    text = fallbackLabel,
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = colors.link,
                                    textAlign = TextAlign.Center,
                                )
                                Text(
                                    text = failureCopy,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.foregroundMuted,
                                    textAlign = TextAlign.Center,
                                )
                            }
                        }
                    }

                    null -> {
                        val loadingImageText = stringResource(R.string.media_loading_image)
                        Surface(
                            shape = shape,
                            color = colors.groupedCard,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            modifier = Modifier
                                .width(placeholderWidthDp.dp)
                                .aspectRatio(16f / 9f)
                                .clip(shape)
                                .combinedClickable(
                                    enabled = openLongPressMenu != null,
                                    role = Role.Image,
                                    onClick = {},
                                    onLongClick = openLongPressMenu,
                                    onLongClickLabel = longPressLabel,
                                )
                                .semantics { contentDescription = loadingImageText },
                        ) {
                            Column(
                                modifier = Modifier.fillMaxSize(),
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically),
                            ) {
                                CircularProgressIndicator(
                                    color = colors.foregroundMuted,
                                    strokeWidth = 2.dp,
                                    modifier = Modifier.size(22.dp),
                                )
                                Text(
                                    text = loadingImageText,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.foregroundMuted,
                                )
                            }
                        }
                    }
                }

                MediaActionsDropdown(
                    expanded = menuExpanded,
                    title = menuTitle,
                    actions = mediaActions,
                    onDismiss = { menuExpanded = false },
                    onSelect = onSelectMediaAction,
                )
            }

            if (image.alt.isNotBlank() && decoded !is DecodedMedia.Failed) {
                GoatSelectionContainer {
                    Text(
                        text = image.alt,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            }
        }
    }

    actionError?.let { error ->
        MediaActionErrorDialog(
            error = error,
            onDismiss = { actionError = null },
        )
    }

    if (galleryOpen) {
        val (dedupedRefs, startIndex) = remember(image, gallery) {
            buildDeduplicatedGallery(
                selected = image,
                gallery = gallery,
                keyOf = { it.source },
            )
        }
        val entries = remember(dedupedRefs, scope.host, scope.environmentId, threadId, defaultImageLabel) {
            val hostTag = richMediaHostScopeTag(scope.host)
            val directHost = scope.host as? DirectDiskRichMediaHost
            dedupedRefs.map { ref ->
                val label = markdownImageFallbackLabel(ref, defaultImageLabel)
                GalleryEntry(
                    id = "md:${ref.source}",
                    title = ref.alt.ifBlank { ref.title?.ifBlank { null } ?: label },
                    contentDescription = ref.alt.ifBlank { label },
                    mimeType = if (isSvgImageSource(ref.source)) "image/svg+xml" else "image/png",
                    fallbackName = label,
                    reference = resolveMediaReference(ref.source),
                    cacheKey = "$hostTag:${markdownImageCacheKey(scope.environmentId, threadId, ref.source)}",
                    directDiskFetch = directHost?.let { host ->
                        { sink -> host.fetchThreadImageToFile(scope.environmentId, threadId, ref.source, sink) }
                    },
                    load = { scope.host.loadThreadImage(scope.environmentId, threadId, ref.source) },
                )
            }
        }
        val seed = remember(decoded, image.source) {
            decoded?.let { mapOf("md:${image.source}" to it) } ?: emptyMap()
        }
        MediaImageGalleryDialog(
            entries = entries,
            initialIndex = startIndex,
            seedDecoded = seed,
            onDismiss = { galleryOpen = false },
        )
    }
}
