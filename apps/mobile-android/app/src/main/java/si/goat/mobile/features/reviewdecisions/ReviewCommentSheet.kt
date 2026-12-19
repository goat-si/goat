package si.goat.mobile.features.reviewdecisions

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.content.MediaType
import androidx.compose.foundation.content.ReceiveContentListener
import androidx.compose.foundation.content.TransferableContent
import androidx.compose.foundation.content.consume
import androidx.compose.foundation.content.contentReceiver
import androidx.compose.foundation.content.hasMediaType
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Collections
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import si.goat.mobile.ui.features.thread.ImageScalingHelper
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private const val REVIEW_COMMENT_PREVIEW_MAX_LINES = 5
private val REVIEW_COMMENT_PREVIEW_ROW_HEIGHT = 26.dp

/**
 * Add Comment bottom sheet with highlighted selected-lines preview, system photo picker, and
 * rich-content image paste (`Modifier.contentReceiver`).
 *
 * RN truth: apps/mobile/src/features/review/ReviewCommentComposerSheet.tsx:55-86,158-395.
 * Android photo picker pattern: ui/features/thread/PhotoAttachmentPickerView.kt:745-760.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
internal fun CommentSheet(
    state: ReviewDecisionsUiState,
    onDismiss: () -> Unit,
    onCommentChange: (String) -> Unit,
    onPickImages: (List<ReviewCommentImageAttachment>) -> Unit,
    onPasteImages: (List<ReviewCommentImageAttachment>) -> Unit,
    onRemoveAttachment: (String) -> Unit,
    onSubmit: () -> Unit,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val releaser = remember(context) { AppOwnedReviewAttachmentReleaser(context) }
    val scope = rememberCoroutineScope()

    fun ingestUris(uris: List<Uri>, isPaste: Boolean) {
        if (uris.isEmpty()) return
        scope.launch {
            ingestReviewCommentUris(
                context = context,
                uris = uris,
                isPaste = isPaste,
                releaser = releaser,
                onDeliver = if (isPaste) onPasteImages else onPickImages,
            )
        }
    }

    val remainingSlots = (REVIEW_COMMENT_MAX_ATTACHMENTS - state.commentAttachments.size).coerceAtLeast(0)
    val singlePhotoLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.PickVisualMedia(),
    ) { uri ->
        if (uri != null) ingestUris(listOf(uri), isPaste = false)
    }
    val multiPickerCap = remainingSlots.coerceAtLeast(2)
    val multiPhotoLauncher = key(multiPickerCap) {
        rememberLauncherForActivityResult(
            contract = ActivityResultContracts.PickMultipleVisualMedia(maxItems = multiPickerCap),
        ) { uris ->
            if (uris.isNotEmpty()) ingestUris(uris, isPaste = false)
        }
    }

    val receiveContentListener = remember {
        object : ReceiveContentListener {
            override fun onReceive(transferableContent: TransferableContent): TransferableContent? {
                if (!transferableContent.hasMediaType(MediaType.Image)) return transferableContent
                val clipData = transferableContent.clipEntry.clipData
                val imageUris = buildList {
                    for (i in 0 until clipData.itemCount) {
                        clipData.getItemAt(i).uri?.let(::add)
                    }
                }
                if (imageUris.isNotEmpty()) {
                    ingestUris(imageUris, isPaste = true)
                }
                return transferableContent.consume { item -> item.uri != null }
            }
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
        properties = ModalBottomSheetProperties(shouldDismissOnBackPress = false),
    ) {
        BackHandler { onDismiss() }
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp)
                .padding(bottom = 28.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text("Add Comment", style = MaterialTheme.typography.titleLarge, color = colors.foreground)
                IconButton(onClick = onDismiss, modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp)) {
                    Icon(Icons.Outlined.Close, contentDescription = "Close", tint = colors.foreground)
                }
            }
            val target = state.target
            if (target == null) {
                Text("No selection", fontSize = 16.sp, color = colors.foreground)
                Text("Select a diff line or range first.", fontSize = 14.sp, color = colors.foregroundMuted)
            } else {
                Text(ReviewCommentFormat.selectionLabel(target), fontSize = 14.sp, color = colors.foregroundMuted)
                Text(
                    text = target.filePath,
                    fontSize = 13.sp,
                    color = colors.foregroundMuted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                ReviewSelectedLinesPreview(
                    target = target,
                    file = state.files.firstOrNull { it.path == target.filePath },
                )
                Text("Comment", fontSize = 14.sp, color = colors.foreground)
                val textFieldState = rememberTextFieldState(initialText = state.commentDraft)
                LaunchedEffect(state.commentDraft) {
                    if (textFieldState.text.toString() != state.commentDraft) {
                        textFieldState.setTextAndPlaceCursorAtEnd(state.commentDraft)
                    }
                }
                LaunchedEffect(textFieldState) {
                    snapshotFlow { textFieldState.text.toString() }
                        .distinctUntilChanged()
                        .collect { latest ->
                            if (latest != state.commentDraft) onCommentChange(latest)
                        }
                }
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(colors.card, RoundedCornerShape(GoatTokens.CardRadius))
                        .border(1.dp, colors.border, RoundedCornerShape(GoatTokens.CardRadius))
                        .padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Box(modifier = Modifier.fillMaxWidth().heightIn(min = 112.dp)) {
                        if (textFieldState.text.isEmpty()) {
                            Text("Leave a comment...", fontSize = 16.sp, color = colors.foregroundMuted)
                        }
                        BasicTextField(
                            state = textFieldState,
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 112.dp)
                                .contentReceiver(receiveContentListener)
                                .semantics { contentDescription = "Comment input" },
                            textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground),
                            cursorBrush = SolidColor(colors.foreground),
                        )
                    }
                    if (state.commentAttachments.isNotEmpty()) {
                        ReviewCommentAttachmentStrip(
                            attachments = state.commentAttachments,
                            onRemove = onRemoveAttachment,
                        )
                    }
                }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    IconButton(
                        onClick = {
                            if (remainingSlots <= 0) {
                                onPickImages(emptyList())
                            } else if (remainingSlots == 1) {
                                singlePhotoLauncher.launch(
                                    PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly),
                                )
                            } else {
                                multiPhotoLauncher.launch(
                                    PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly),
                                )
                            }
                        },
                        modifier = Modifier
                            .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                            .background(colors.secondarySurface, RoundedCornerShape(24.dp))
                            .semantics { contentDescription = "Add image" },
                    ) {
                        Icon(Icons.Outlined.Add, contentDescription = "Add image", tint = colors.foreground)
                    }
                    Spacer(Modifier.width(12.dp))
                    Button(
                        onClick = onSubmit,
                        enabled = state.canSubmitComment,
                        modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = "Comment" },
                        shape = RoundedCornerShape(GoatTokens.CardRadius),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.primary,
                            contentColor = colors.onPrimary,
                            disabledContainerColor = colors.secondarySurface,
                            disabledContentColor = colors.foregroundMuted,
                        ),
                    ) {
                        Text("Comment", fontSize = 14.sp)
                    }
                }
            }
        }
    }
}

/**
 * Highlighted preview of the selected diff lines inside Add Comment.
 * RN: apps/mobile/src/features/review/ReviewCommentComposerSheet.tsx:55-86,158-169,276-309.
 */
@Composable
private fun ReviewSelectedLinesPreview(
    target: ReviewCommentTarget,
    file: ReviewFile?,
) {
    val colors = GoatTheme.colors
    val selected = target.selectedLines
    if (selected.isEmpty()) return
    val visibleRows = selected.size.coerceIn(1, REVIEW_COMMENT_PREVIEW_MAX_LINES)
    val maxHeight = REVIEW_COMMENT_PREVIEW_ROW_HEIGHT * visibleRows
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = REVIEW_COMMENT_PREVIEW_ROW_HEIGHT, max = maxHeight)
            .background(colors.card, RoundedCornerShape(GoatTokens.CardRadius))
            .border(1.dp, colors.border, RoundedCornerShape(GoatTokens.CardRadius))
            .verticalScroll(rememberScrollState(), enabled = selected.size > REVIEW_COMMENT_PREVIEW_MAX_LINES)
            .horizontalScroll(rememberScrollState()),
    ) {
        Column {
            selected.forEach { line ->
                val rowSurface = when (line.change) {
                    ReviewChange.ADD -> colors.diffAddSurface
                    ReviewChange.DELETE -> colors.diffRemoveSurface
                    ReviewChange.CONTEXT -> colors.card
                }
                val barColor = when (line.change) {
                    ReviewChange.ADD -> colors.diffAddForeground
                    ReviewChange.DELETE -> colors.diffRemoveForeground
                    ReviewChange.CONTEXT -> colors.border
                }
                val ink = when (line.change) {
                    ReviewChange.ADD -> colors.diffAddForeground
                    ReviewChange.DELETE -> colors.diffRemoveForeground
                    ReviewChange.CONTEXT -> colors.foreground
                }
                val highlight = when (line.change) {
                    ReviewChange.ADD -> colors.diffAddForeground.copy(alpha = 0.24f)
                    ReviewChange.DELETE -> colors.diffRemoveForeground.copy(alpha = 0.24f)
                    ReviewChange.CONTEXT -> colors.foreground.copy(alpha = 0.20f)
                }
                val ranges = remember(file, line) {
                    if (file != null) wordRangesForLine(file.lines, line) else wordRangesForLine(target.lines, line)
                }
                val annotated = buildAnnotatedString {
                    if (ranges.isEmpty()) {
                        append(line.content.ifEmpty { " " })
                    } else {
                        var cursor = 0
                        for (range in ranges) {
                            val start = range.first.coerceIn(0, line.content.length)
                            val end = (range.last + 1).coerceIn(start, line.content.length)
                            if (start > cursor) append(line.content.substring(cursor, start))
                            if (end > start) {
                                withStyle(SpanStyle(color = ink, background = highlight, textDecoration = TextDecoration.None)) {
                                    append(line.content.substring(start, end))
                                }
                            }
                            cursor = end
                        }
                        if (cursor < line.content.length) append(line.content.substring(cursor))
                    }
                }
                Row(
                    modifier = Modifier
                        .height(REVIEW_COMMENT_PREVIEW_ROW_HEIGHT)
                        .background(rowSurface),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Box(
                        modifier = Modifier
                            .width(5.dp)
                            .height(REVIEW_COMMENT_PREVIEW_ROW_HEIGHT)
                            .background(barColor),
                    )
                    Text(
                        text = ReviewCommentFormat.unifiedLineNumber(line)?.toString() ?: "",
                        color = colors.foregroundMuted,
                        style = GoatTokens.MonoStyle.copy(fontSize = 12.sp),
                        modifier = Modifier.width(36.dp).padding(horizontal = 4.dp),
                    )
                    Text(
                        text = annotated,
                        color = ink,
                        style = GoatTokens.MonoStyle.copy(fontSize = 12.sp),
                        maxLines = 1,
                        modifier = Modifier.padding(end = 10.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun ReviewCommentAttachmentStrip(
    attachments: List<ReviewCommentImageAttachment>,
    onRemove: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        attachments.forEach { attachment ->
            Row(
                modifier = Modifier
                    .background(colors.secondarySurface, RoundedCornerShape(14.dp))
                    .border(1.dp, colors.border, RoundedCornerShape(14.dp))
                    .padding(start = 10.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Image,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
                Text(
                    text = attachment.name,
                    fontSize = 12.sp,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                IconButton(
                    onClick = { onRemove(attachment.id) },
                    modifier = Modifier.sizeIn(minWidth = 36.dp, minHeight = 36.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = "Remove ${attachment.name}",
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
        }
    }
}

internal fun wordRangesForLine(lines: List<ReviewLine>, line: ReviewLine): List<IntRange> {
    val pairIndex = line.comparisonIndex ?: return emptyList()
    val pair = lines.getOrNull(pairIndex) ?: return emptyList()
    return when (line.change) {
        ReviewChange.DELETE -> ReviewWordDiff.ranges(line.content, pair.content).first
        ReviewChange.ADD -> ReviewWordDiff.ranges(pair.content, line.content).second
        ReviewChange.CONTEXT -> emptyList()
    }
}

/**
 * Stages picked or pasted URIs into app-owned cache files before delivery, converting unsupported
 * image MIME types or oversized photos to JPEG and rejecting any staging failure without ever
 * falling back to an unstaged temporary URI.
 *
 * RN truth:
 * - apps/mobile/src/features/review/ReviewCommentComposerSheet.tsx:116-130,174-203
 * - apps/mobile/src/lib/composerImages.ts:574-582,1089-1234,1389-1492
 */
internal suspend fun ingestReviewCommentUris(
    context: Context,
    uris: List<Uri>,
    isPaste: Boolean,
    releaser: ReviewCommentAttachmentReleaser,
    onDeliver: (List<ReviewCommentImageAttachment>) -> Unit,
    dispatcher: CoroutineDispatcher = Dispatchers.IO,
    stageOriginal: suspend (Context, Uri, String, String, String, Long, CoroutineDispatcher, (String) -> Unit) -> ReviewCommentStagingResult =
        ReviewCommentAttachmentStorage::stageUriToCacheDetailed,
    stageConvertedJpeg: suspend (Context, Uri, String, String, Long, CoroutineDispatcher, (String) -> Unit) -> ReviewCommentStagingResult =
        ReviewCommentAttachmentStorage::stageConvertedJpegToCache,
) {
    if (uris.isEmpty()) return
    val stagedUris = Collections.synchronizedList(mutableListOf<String>())
    fun releaseStagedUris() {
        val snapshot = synchronized(stagedUris) { stagedUris.toList().also { stagedUris.clear() } }
        if (snapshot.isEmpty()) return
        releaser.release(
            snapshot.mapIndexed { i, uri -> ReviewCommentImageAttachment("staged-cleanup-$i", "staged", "image/jpeg", 1L, uri, uri) },
        )
    }
    try {
        val candidates = uris.map { uri ->
            currentCoroutineContext().ensureActive()
            val scaled = ImageScalingHelper.buildDraftAttachmentFromUri(context, uri, REVIEW_COMMENT_MAX_IMAGE_BYTES, dispatcher = dispatcher)
            currentCoroutineContext().ensureActive()
            val attachmentId = scaled?.id ?: "review-img-${UUID.randomUUID()}"
            val rawName = resolveReviewCommentDisplayName(context, uri, scaled?.displayName, isPaste)
            val effectiveMime = resolveReviewCommentMimeType(context, uri, rawName)
                ?: scaled?.mimeType?.trim()?.lowercase()?.takeIf { it.isNotBlank() }
                ?: if (isPaste) "image/png" else "image/jpeg"
            if (!ReviewCommentAttachmentPolicy.isConvertibleImageMimeType(effectiveMime) || scaled == null) {
                return@map ReviewCommentImageAttachment(attachmentId, rawName, effectiveMime, 0L, "", "")
            }

            val isSupported = ReviewCommentAttachmentPolicy.isSupportedImageMimeType(effectiveMime)
            val withinLimit = scaled.sizeBytes in 1L..REVIEW_COMMENT_MAX_IMAGE_BYTES
            val stagedResult = if (isSupported && withinLimit) {
                val targetName = if (isPaste) ReviewCommentAttachmentPolicy.pastedImageName(effectiveMime) else rawName
                stageOriginal(context, uri, attachmentId, targetName, effectiveMime, REVIEW_COMMENT_MAX_IMAGE_BYTES, dispatcher) {
                    stagedUris += it
                }
            } else {
                val jpegName = if (isPaste) {
                    ReviewCommentAttachmentPolicy.pastedImageName("image/jpeg")
                } else {
                    ReviewCommentAttachmentPolicy.convertedJpegName(rawName)
                }
                stageConvertedJpeg(context, uri, attachmentId, jpegName, REVIEW_COMMENT_MAX_IMAGE_BYTES, dispatcher) {
                    stagedUris += it
                }
            }

            when (stagedResult) {
                is ReviewCommentStagingResult.Staged -> ReviewCommentImageAttachment(
                    attachmentId, stagedResult.displayName, stagedResult.mimeType, stagedResult.sizeBytes, stagedResult.fileUri, stagedResult.fileUri,
                )
                is ReviewCommentStagingResult.TooLarge -> ReviewCommentImageAttachment(
                    attachmentId, rawName, if (isSupported) effectiveMime else "image/jpeg",
                    stagedResult.sizeBytes.coerceAtLeast(REVIEW_COMMENT_MAX_IMAGE_BYTES + 1L), "", "",
                )
                ReviewCommentStagingResult.Failed -> {
                    val failureSize = if (isSupported && scaled.sizeBytes > REVIEW_COMMENT_MAX_IMAGE_BYTES) scaled.sizeBytes else 0L
                    ReviewCommentImageAttachment(attachmentId, rawName, effectiveMime, failureSize, "", "")
                }
            }
        }
        // RN ReviewCommentComposerSheet.tsx:116-120: release staged files if sheet unmounted mid-pick.
        if (!currentCoroutineContext().isActive) {
            releaseStagedUris()
            return
        }
        synchronized(stagedUris) { stagedUris.clear() }
        onDeliver(candidates)
    } catch (cancelled: CancellationException) {
        releaseStagedUris()
        throw cancelled
    }
}

private fun resolveReviewCommentDisplayName(context: Context, uri: Uri, scaledDisplayName: String?, isPaste: Boolean): String {
    if (uri.scheme.equals("content", ignoreCase = true)) {
        val queried = runCatching {
            context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                val idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (idx >= 0 && c.moveToFirst()) c.getString(idx)?.takeIf { it.isNotBlank() } else null
            }
        }.getOrNull()
        if (!queried.isNullOrBlank()) return queried
    }
    uri.lastPathSegment?.trim()?.takeIf { it.isNotBlank() }?.let { return it }
    scaledDisplayName?.trim()?.takeIf { it.isNotBlank() }?.let { return it }
    return if (isPaste) "pasted-image.png" else "image"
}

private fun resolveReviewCommentMimeType(context: Context, uri: Uri, displayName: String?): String? =
    runCatching { context.contentResolver.getType(uri) }.getOrNull()?.trim()?.lowercase()?.takeIf { it.isNotBlank() }
        ?: ReviewCommentAttachmentPolicy.mimeTypeFromNameOrUri(uri, displayName)
