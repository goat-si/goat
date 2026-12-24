package si.goat.mobile.features.threads.detail

import androidx.annotation.StringRes
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.util.Locale
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaKind
import si.goat.mobile.core.media.MediaLibraryItem
import si.goat.mobile.core.media.MediaLibraryQuery
import si.goat.mobile.core.media.MediaOperation
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.core.rpc.MediaGenCardData
import si.goat.mobile.core.rpc.MediaGenCardStatus
import si.goat.mobile.core.rpc.TurnItemDetailMeta
import si.goat.mobile.core.rpc.TurnItemRichMetadataStore
import si.goat.mobile.designsystem.components.GoatCard
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.media.studio.MediaStudioDraftRegistry
import si.goat.mobile.features.media.studio.MediaStudioItemIntent
import si.goat.mobile.core.media.MediaStudioMode
import si.goat.mobile.features.media.studio.MediaStudioReference
import si.goat.mobile.features.media.studio.MediaText
import si.goat.mobile.features.media.studio.formatMobileMediaModelLabel
import si.goat.mobile.features.media.studio.mediaAspect
import si.goat.mobile.features.media.studio.sanitizeMobileMediaError
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.media.MarkdownImageRef
import si.goat.mobile.features.richcontent.media.MessageAttachmentList
import si.goat.mobile.features.richcontent.media.RichMarkdownImage
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator

private const val MEDIA_GEN_ROW_PREFIX = "media-gen:"
private const val LIBRARY_LOOKUP_LIMIT = 100

/** RN renderFeedEntry.tsx:151. */
private val VIEWED_IMAGE_MAX_WIDTH = 260.dp

/** Providers Media Studio itself offers; a thread tool can also name an agent such as "cursor". */
private val STUDIO_PROVIDERS = setOf("openai", "google", "xai", "codex_cli", "antigravity_cli", "grok_cli")

internal fun isMediaGenRow(row: ThreadFeedRow.WorkRow): Boolean = row.key.startsWith(MEDIA_GEN_ROW_PREFIX)

/**
 * Adds a card row for each generated image or video. Like RN's `viewed-images` entries
 * (`thread-feed/renderFeedEntry.tsx:145-205`) the card stays visible while its turn's work is folded, so it sits
 * before the next visible message instead of inside the work group. An image file the agent opened gets the same place.
 */
internal fun withMediaGenRows(rows: List<ThreadFeedRow>, source: ThreadFeedSource): List<ThreadFeedRow> {
    if (rows.isEmpty()) return rows
    val messageRowIndex = HashMap<String, Int>()
    rows.forEachIndexed { index, row -> if (row is ThreadFeedRow.Message) messageRowIndex[row.message.item.id] = index }
    var insertAt = rows.indexOfLast { !it.isFeedTail }.plus(1)
    val cardsByIndex = HashMap<Int, ArrayDeque<ThreadFeedRow>>()
    for (entry in source.entries.asReversed()) {
        when (entry) {
            is ThreadFeedSourceEntry.Message -> messageRowIndex[entry.message.item.id]?.let { index ->
                insertAt = index
                while (insertAt > 0 && rows[insertAt - 1] is ThreadFeedRow.TurnThreadCards) insertAt--
            }
            is ThreadFeedSourceEntry.Activity -> {
                val activity = entry.activity
                if (activity.kind != ThreadFeedItemKind.DYNAMIC_TOOL) continue
                val itemId = activity.resolvedTurnItemId
                val cards = cardsByIndex.getOrPut(insertAt) { ArrayDeque() }
                if (TurnItemRichMetadataStore.mediaGenForItem(itemId) == null) {
                    val viewed = viewedImage(activity) ?: continue
                    val path = viewed.shownImagePath
                    if (path != null && cards.any { row -> (row as? ThreadFeedRow.WorkRow)?.let { viewedImage(it.activity)?.shownImagePath } == path }) continue
                }
                cards.addFirst(ThreadFeedRow.WorkRow(key = MEDIA_GEN_ROW_PREFIX + itemId, activity = activity))
            }
        }
    }
    if (cardsByIndex.values.all { it.isEmpty() }) return rows
    return buildList(rows.size + cardsByIndex.size) {
        rows.forEachIndexed { index, row ->
            cardsByIndex[index]?.let(::addAll)
            add(row)
        }
        cardsByIndex[rows.size]?.let(::addAll)
    }
}

/** The facts of a finished call that opened an image file. A running call may not have written the file yet. */
private fun viewedImage(activity: ThreadFeedActivity): TurnItemDetailMeta? =
    TurnItemRichMetadataStore.itemDetail(activity.resolvedTurnItemId)
        ?.takeIf { it.viewsImage && activity.lifecycle == ThreadFeedLifecycle.COMPLETED && !activity.indicatesFailure }

private val ThreadFeedRow.isFeedTail: Boolean
    get() = this is ThreadFeedRow.Thinking || this is ThreadFeedRow.PendingMessage ||
        this is ThreadFeedRow.TurnThreadCards || this is ThreadFeedRow.Working

/** RN `MobileMediaGenCard.tsx:176-192`. */
@StringRes
private fun mediaGenHeading(data: MediaGenCardData): Int {
    val video = data.kind == MediaKind.VIDEO
    val edit = data.operation == MediaOperation.EDIT_IMAGE
    return when (data.status) {
        MediaGenCardStatus.FAILED -> R.string.b22_tools_media_failed
        MediaGenCardStatus.INTERRUPTED -> R.string.b22_tools_media_interrupted
        MediaGenCardStatus.RUNNING -> when {
            video -> R.string.b22_tools_media_generating_video
            edit -> R.string.b22_tools_media_editing_image
            else -> R.string.b22_tools_media_generating_image
        }
        MediaGenCardStatus.COMPLETED -> when {
            video -> R.string.b22_tools_media_generated_video
            edit -> R.string.b22_tools_media_edited_image
            else -> R.string.b22_tools_media_generated_image
        }
    }
}

/** The words of [mediaGenChips]; English unless the card passes the reader's language. */
internal class MediaGenChipText(
    val references: (Int) -> String = { if (it == 1) "1 ref" else "$it refs" },
    val keyframes: (Int) -> String = { if (it == 1) "1 keyframe" else "$it keyframes" },
    val audio: String = "Audio",
    val alpha: String = "Alpha",
)

@Composable
private fun localizedChips(data: MediaGenCardData): List<String> {
    val references = if (data.referenceCount == 1) stringResource(R.string.b22_tools_media_ref_one) else stringResource(R.string.b22_tools_media_refs, data.referenceCount)
    val keyframes = if (data.keyframeCount == 1) stringResource(R.string.b22_tools_media_keyframe_one) else stringResource(R.string.b22_tools_media_keyframes, data.keyframeCount)
    return mediaGenChips(
        data, MediaGenChipText({ references }, { keyframes }, stringResource(R.string.b22_tools_media_audio), stringResource(R.string.b22_tools_media_alpha)),
    )
}

/** RN MobileMediaGenCard.tsx:300-350: size, length, ratio, then the inputs the media was made from. */
internal fun mediaGenChips(data: MediaGenCardData, text: MediaGenChipText = MediaGenChipText()): List<String> = buildList {
    if (data.width != null && data.height != null && data.width > 0 && data.height > 0) add(data.width.toString() + "×" + data.height)
    data.durationMs?.takeIf { it > 0 }?.let { ms ->
        val seconds = ms / 1000.0
        add(if (seconds % 1.0 == 0.0) seconds.toLong().toString() + "s" else String.format(Locale.US, "%.1fs", seconds))
    }
    data.aspectRatio?.let(::add)
    if (data.referenceCount > 0) add(text.references(data.referenceCount))
    if (data.keyframeCount > 0) add(text.keyframes(data.keyframeCount))
    if (data.hasAudio) add(text.audio)
    if (data.transparentBackground) add(text.alpha)
}

/**
 * Fills the Media Studio draft from a card (RN `openFromCard`, `MobileMediaGenCard.tsx:194-219`). Edit uses the library
 * item of this media as its reference; the host names a thread's file after its attachment id
 * (`goat2-host-assets/src/assets/service.rs:375`). Without that item an image saved in the workspace is the reference,
 * and otherwise only the prompt carries over.
 */
internal suspend fun prepareMediaGenDraft(environmentId: String, data: MediaGenCardData, edit: Boolean, hostCalls: MediaHostCalls?) {
    val item = if (edit) findLibraryItem(environmentId, data, hostCalls) else null
    val savedImage = data.savedPath?.takeIf { edit && item == null && data.kind == MediaKind.IMAGE }
    MediaStudioDraftRegistry.updateDraft(environmentId) { it.copy(references = emptyList(), maskPath = null) }
    MediaStudioDraftRegistry.prepareOpenDraft(
        environmentId = environmentId,
        item = item,
        intent = MediaStudioItemIntent.EDIT,
        prompt = data.prompt,
        model = data.model,
        aspectRatio = data.aspectRatio,
        mode = when {
            item != null || savedImage != null -> MediaStudioMode.EDIT
            data.kind == MediaKind.VIDEO -> MediaStudioMode.VIDEO
            else -> MediaStudioMode.IMAGE
        },
    )
    MediaStudioDraftRegistry.updateDraft(environmentId) { draft ->
        draft.copy(
            provider = if (data.model != null) data.provider?.takeIf { it in STUDIO_PROVIDERS } else draft.provider,
            references = if (savedImage != null) listOf(MediaStudioReference(path = savedImage)) else draft.references,
        )
    }
}

private suspend fun findLibraryItem(environmentId: String, data: MediaGenCardData, hostCalls: MediaHostCalls?): MediaLibraryItem? {
    val attachmentId = data.attachmentId ?: return null
    val page = hostCalls?.fetchMediaLibrary(environmentId, MediaLibraryQuery(kind = data.kind, limit = LIBRARY_LOOKUP_LIMIT))
    return (page as? CoreValueResult.Success)?.value?.items?.firstOrNull { item ->
        item.id == attachmentId || item.inputPath.substringAfterLast('/').substringBeforeLast('.') == attachmentId
    }
}

@Composable
internal fun ThreadMediaGenRow(row: ThreadFeedRow.WorkRow, storeRevision: Long) {
    val itemId = row.activity.resolvedTurnItemId
    val data = remember(itemId, storeRevision) { TurnItemRichMetadataStore.mediaGenForItem(itemId) }
    if (data != null) {
        ThreadMediaGenCard(data, Modifier.padding(vertical = 4.dp))
        return
    }
    val meta = remember(itemId, storeRevision) { TurnItemRichMetadataStore.itemDetail(itemId) } ?: return
    Box(Modifier.padding(vertical = 4.dp).widthIn(max = VIEWED_IMAGE_MAX_WIDTH)) { ThreadItemImages(itemId, meta, meta.namedImagePath) }
}

/** The generated image or video of a turn (RN `MobileMediaGenCard.tsx`): preview, details, prompt, then Reuse and Edit. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ThreadMediaGenCard(data: MediaGenCardData, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val heading = stringResource(mediaGenHeading(data))
    val model = remember(data.provider, data.model) { formatMobileMediaModelLabel(data.provider, data.model) }
    GoatCard(modifier = modifier.fillMaxWidth(), radius = 16.dp, contentPadding = PaddingValues(12.dp)) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    heading,
                    style = PendingBadgeStyle.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    modifier = Modifier.weight(1f).semantics { heading() },
                )
                if (model.isNotEmpty()) {
                    Text(model, style = PendingNoteStyle, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            MediaGenPreview(data, heading)
            val chips = localizedChips(data)
            if (chips.isNotEmpty()) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    chips.forEach { chip ->
                        Text(
                            chip,
                            style = PendingNoteStyle,
                            color = colors.foregroundMuted,
                            modifier = Modifier.clip(RoundedCornerShape(6.dp)).background(colors.groupedCard)
                                .padding(horizontal = 6.dp, vertical = 2.dp),
                        )
                    }
                }
            }
            data.prompt?.let {
                Text(it, style = PendingNoteStyle, color = colors.foreground, maxLines = 3, overflow = TextOverflow.Ellipsis)
            }
            MediaGenActions(data)
        }
    }
}

@Composable
private fun MediaGenPreview(data: MediaGenCardData, heading: String) {
    val colors = GoatTheme.colors
    val video = data.kind == MediaKind.VIDEO
    val attachmentId = data.attachmentId
    val savedPath = data.savedPath
    when {
        data.status == MediaGenCardStatus.RUNNING -> Box(
            Modifier.fillMaxWidth()
                .aspectRatio((data.aspectRatio?.let { mediaAspect(it) } ?: (16f / 9f)).coerceIn(0.75f, 2f))
                .clip(RoundedCornerShape(12.dp))
                .background(colors.groupedCard),
        )
        data.status != MediaGenCardStatus.COMPLETED -> data.errorMessage?.let { raw ->
            val message = when (val text = sanitizeMobileMediaError(raw, MediaText.Raw(heading))) {
                is MediaText.Raw -> text.text
                is MediaText.Res -> stringResource(text.id, *text.args.toTypedArray())
            }
            if (message != heading) Text(message, style = PendingNoteStyle, color = colors.foregroundMuted)
        }
        attachmentId != null -> {
            val name = savedPath?.substringAfterLast('/') ?: if (video) "video.mp4" else "image.png"
            MessageAttachmentList(remember(attachmentId, name) { listOf(MessageAttachmentRef(attachmentId, name, data.mimeType, 0L)) })
        }
        savedPath != null -> RichMarkdownImage(remember(savedPath) { MarkdownImageRef(savedPath, data.prompt ?: heading, null) })
        video -> MediaUnavailable(onRetry = null)
        // The host kept the image in the tool's output (RN resolveImageResource, MobileMediaGenCard.tsx:60-67).
        else -> ThreadItemImages(data.itemId, TurnItemRichMetadataStore.itemDetail(data.itemId))
    }
}

@Composable
private fun MediaGenActions(data: MediaGenCardData) {
    val scope = LocalRichContentScope.current ?: return
    val navigator = LocalGoatNavigator.current
    val environmentId = scope.environmentId
    if (environmentId.isBlank() || !navigator.canOpen(GoatRouteName.MediaStudio)) return
    val coroutines = rememberCoroutineScope()
    var opening by remember { mutableStateOf(false) }
    val open: (Boolean) -> Unit = { edit ->
        if (!opening) {
            opening = true
            coroutines.launch {
                try {
                    prepareMediaGenDraft(environmentId, data, edit, scope.host as? MediaHostCalls)
                    navigator.navigate(GoatRoute.MediaStudio(environmentId))
                } finally {
                    opening = false
                }
            }
        }
    }
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        GoatPillButton(stringResource(R.string.a8_media_reuse), onClick = { open(false) }, enabled = !opening)
        if (data.status == MediaGenCardStatus.COMPLETED) {
            GoatPillButton(stringResource(R.string.a8_media_mode_edit), onClick = { open(true) }, enabled = !opening)
        }
    }
}
