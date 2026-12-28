package si.goat.mobile.features.media.studio

import androidx.activity.compose.LocalActivityResultRegistryOwner
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Brush
import androidx.compose.material.icons.outlined.Photo
import androidx.compose.material.icons.outlined.PhotoLibrary
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.util.Locale
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.media.MediaCapabilitiesResponse
import si.goat.mobile.core.media.MediaStudioMode
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * Always-present Media prompt capsule ported 1:1 from
 * `apps/mobile/src/features/media-gen/MobileMediaPromptCapsule.tsx`.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun MediaPromptCapsule(
    draft: MediaStudioDraft,
    capabilities: MediaCapabilitiesResponse?,
    canConnectKey: Boolean,
    loadThumbnail: suspend (String) -> ImageBitmap?,
    onUpdateDraft: ((MediaStudioDraft) -> MediaStudioDraft) -> Unit,
    onGenerate: () -> MediaGenerateOutcome,
    onAddReferenceBytes: suspend (bytes: ByteArray, mimeType: String, localPreviewUri: String) -> Boolean,
    onConnectKey: () -> Unit,
    onPickFromLibrary: () -> Unit,
    onOpenOption: (MediaOptionKind) -> Unit,
    onOpenMaskEditor: (() -> Unit)? = null,
    onClearMask: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
    /** Only new images from text: no reference pictures and no edit or video mode. */
    imagesOnly: Boolean = false,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val locale = LocalConfiguration.current.locales[0] ?: Locale.getDefault()
    val scope = rememberCoroutineScope()
    var hint by remember { mutableStateOf<MediaText?>(null) }
    var addMenuExpanded by remember { mutableStateOf(false) }

    val configuredModels = remember(capabilities, draft.mode) {
        filterConfiguredMediaModels(capabilities, mediaStudioOperation(draft.mode))
    }
    val model = remember(capabilities, draft) { resolveMediaStudioModel(capabilities, draft) }
    val canGenerate = (model != null && model.configured && draft.prompt.trim().isNotEmpty())
    val availableRatios = remember(model) { mediaStudioRatios(model, MEDIA_STUDIO_RATIOS) }
    val ratio = draft.aspectRatio?.takeIf { it in availableRatios } ?: availableRatios.firstOrNull()
    val modeLabel = stringResource(draft.mode.labelRes())

    val hasRegistryOwner = LocalActivityResultRegistryOwner.current != null
    val photoPickerLauncher = if (hasRegistryOwner) {
        rememberLauncherForActivityResult(
            contract = ActivityResultContracts.PickMultipleVisualMedia(MEDIA_STUDIO_MAX_COUNT),
        ) { uris ->
            if (uris.isEmpty()) return@rememberLauncherForActivityResult
            scope.launch {
                for (uri in uris) {
                    when (val loaded = readPickedImageFromUri(context, uri)) {
                        is PickedImageReadResult.Success -> {
                            val ok = onAddReferenceBytes(loaded.bytes, loaded.mimeType, uri.toString())
                            if (!ok) hint = MediaText.Res(R.string.a8_media_could_not_add_image)
                        }
                        is PickedImageReadResult.TooLarge -> hint = loaded.message
                        is PickedImageReadResult.UnsupportedType -> hint = loaded.message
                        is PickedImageReadResult.Unreadable -> hint = loaded.message
                    }
                }
            }
        }
    } else {
        null
    }

    fun triggerGenerate() {
        hint = null
        when (val result = onGenerate()) {
            is MediaGenerateOutcome.Ok -> Unit
            is MediaGenerateOutcome.Rejected -> {
                hint = when (result.code) {
                    "empty_prompt" -> null
                    "needs_source" -> MediaText.Res(R.string.a8_media_pick_image)
                    "no_model" -> MediaText.Res(R.string.a8_media_no_enabled_models)
                    "too_many_references" -> MediaText.Res(R.string.a8_media_too_many_refs)
                    else -> MediaText.Res(R.string.a8_media_generation_failed)
                }
            }
        }
    }

    Box(
        modifier = modifier
            .fillMaxWidth()
            .navigationBarsPadding()
            .imePadding()
            .padding(start = 12.dp, end = 12.dp, top = 8.dp, bottom = 8.dp),
    ) {
        Surface(
            shape = RoundedCornerShape(20.dp),
            color = if (colors.isDark) colors.card else colors.screen,
            border = BorderStroke(1.dp, colors.border),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(8.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (draft.references.isNotEmpty()) {
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        draft.references.forEachIndexed { index, reference ->
                            ReferenceChip(
                                reference = reference,
                                loadThumbnail = loadThumbnail,
                                onRemove = {
                                    onUpdateDraft { prev ->
                                        val nextRefs = prev.references.filterIndexed { i, _ -> i != index }
                                        val clearMask = index == 0 || nextRefs.isEmpty()
                                        prev.copy(
                                            references = nextRefs,
                                            maskPath = if (clearMask) null else prev.maskPath,
                                        )
                                    }
                                },
                            )
                        }
                    }
                }

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    if (!imagesOnly) Box {
                        val addImageA11y = stringResource(R.string.a8_media_add_image)
                        Box(
                            modifier = Modifier
                                .size(40.dp)
                                .clip(CircleShape)
                                .clickable(role = Role.Button) { addMenuExpanded = true }
                                .semantics { contentDescription = addImageA11y },
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.Add,
                                contentDescription = null,
                                tint = colors.foreground,
                                modifier = Modifier.size(20.dp),
                            )
                        }
                        DropdownMenu(
                            expanded = addMenuExpanded,
                            onDismissRequest = { addMenuExpanded = false },
                            containerColor = colors.card,
                        ) {
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.a8_media_library), color = colors.foreground) },
                                leadingIcon = {
                                    Icon(Icons.Outlined.PhotoLibrary, contentDescription = null, tint = colors.foreground)
                                },
                                onClick = {
                                    addMenuExpanded = false
                                    onPickFromLibrary()
                                },
                            )
                            if (photoPickerLauncher != null) {
                                DropdownMenuItem(
                                    text = { Text(stringResource(R.string.a8_media_photos), color = colors.foreground) },
                                    leadingIcon = {
                                        Icon(Icons.Outlined.Photo, contentDescription = null, tint = colors.foreground)
                                    },
                                    onClick = {
                                        addMenuExpanded = false
                                        runCatching {
                                            photoPickerLauncher.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
                                        }.onFailure { hint = MediaText.Res(R.string.a8_composer_err_could_not_open_photo_library) }
                                    },
                                )
                            }
                        }
                    }

                    val promptA11y = stringResource(R.string.a8_media_prompt)
                    val describePlaceholder = stringResource(R.string.a8_media_describe_placeholder)
                    BasicTextField(
                        value = draft.prompt,
                        onValueChange = { next ->
                            hint = null
                            onUpdateDraft { prev -> prev.copy(prompt = next) }
                        },
                        textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground),
                        cursorBrush = SolidColor(colors.focus),
                        maxLines = 4,
                        modifier = Modifier
                            .weight(1f)
                            .widthIn(min = 120.dp)
                            .heightIn(min = 40.dp)
                            .semantics { contentDescription = promptA11y },
                        decorationBox = { inner ->
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 4.dp, vertical = 8.dp),
                                contentAlignment = Alignment.CenterStart,
                            ) {
                                if (draft.prompt.isEmpty()) {
                                    Text(
                                        text = describePlaceholder,
                                        style = MaterialTheme.typography.bodyLarge,
                                        color = colors.foregroundTertiary,
                                    )
                                }
                                inner()
                            }
                        },
                    )
                }

                hint?.let { message ->
                    Text(
                        text = message.resolve(),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 8.dp),
                    )
                }

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Row(
                        modifier = Modifier
                            .weight(1f)
                            .horizontalScroll(rememberScrollState()),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        if (!imagesOnly) CapsuleOptionPill(
                            label = modeLabel,
                            onClick = { onOpenOption(MediaOptionKind.MODE) },
                        )
                        when {
                            configuredModels.isEmpty() -> {
                                if (canConnectKey) {
                                    CapsuleOptionPill(
                                        label = stringResource(R.string.a8_media_connect_key),
                                        onClick = onConnectKey,
                                    )
                                }
                            }
                            model == null || !model.configured -> {
                                CapsuleOptionPill(
                                    label = stringResource(R.string.a8_media_choose_model),
                                    onClick = { onOpenOption(MediaOptionKind.MODEL) },
                                )
                            }
                            else -> {
                                CapsuleOptionPill(
                                    label = model.displayName,
                                    onClick = { onOpenOption(MediaOptionKind.MODEL) },
                                )
                                if (ratio != null) {
                                    CapsuleOptionPill(
                                        label = ratio,
                                        ratioGlyph = ratio,
                                        onClick = { onOpenOption(MediaOptionKind.RATIO) },
                                    )
                                }
                                if (model.resolutions.isNotEmpty()) {
                                    val activeRes = draft.resolution?.takeIf { it in model.resolutions }
                                        ?: model.resolutions.first()
                                    CapsuleOptionPill(
                                        label = activeRes,
                                        onClick = { onOpenOption(MediaOptionKind.RESOLUTION) },
                                    )
                                }
                                if (draft.mode == MediaStudioMode.VIDEO) {
                                    if (model.durationsSeconds.isNotEmpty()) {
                                        val activeDur = draft.durationSeconds?.takeIf { it in model.durationsSeconds }
                                            ?: model.durationsSeconds.first()
                                        CapsuleOptionPill(
                                            label = stringResource(R.string.a8_media_seconds, activeDur),
                                            onClick = { onOpenOption(MediaOptionKind.DURATION) },
                                        )
                                    }
                                } else {
                                    CapsuleOptionPill(
                                        label = stringResource(R.string.a8_media_count_times, draft.count),
                                        onClick = { onOpenOption(MediaOptionKind.COUNT) },
                                    )
                                }
                                if (canEditMediaMask(draft, model) && onOpenMaskEditor != null) {
                                    MaskOptionPill(
                                        hasMask = !draft.maskPath.isNullOrBlank(),
                                        locale = locale,
                                        onOpenMaskEditor = onOpenMaskEditor,
                                        onClearMask = onClearMask,
                                    )
                                }
                            }
                        }
                    }

                    val generateA11y = stringResource(R.string.a8_media_generate)
                    Box(
                        modifier = Modifier
                            .size(40.dp)
                            .clip(CircleShape)
                            .background(colors.primary.copy(alpha = if (canGenerate) 1f else 0.45f))
                            .clickable(enabled = canGenerate, role = Role.Button, onClick = ::triggerGenerate)
                            .semantics {
                                contentDescription = generateA11y
                                if (!canGenerate) disabled()
                            },
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.ArrowUpward,
                            contentDescription = null,
                            tint = colors.onPrimary,
                            modifier = Modifier.size(20.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun MaskOptionPill(
    hasMask: Boolean,
    locale: Locale,
    onOpenMaskEditor: () -> Unit,
    onClearMask: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    val label = MediaMaskStrings.maskPillLabel(hasMask, locale)
    val contentTint = if (hasMask) colors.onPrimary else colors.foreground
    Surface(
        shape = CircleShape,
        color = if (hasMask) colors.primary else if (colors.isDark) colors.groupedCard else colors.card,
        border = BorderStroke(1.dp, if (hasMask) colors.primary else colors.border),
        modifier = Modifier.clip(CircleShape),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Row(
                modifier = Modifier
                    .heightIn(min = 36.dp)
                    .clickable(role = Role.Button, onClick = onOpenMaskEditor)
                    .semantics(mergeDescendants = true) { contentDescription = label }
                    .padding(
                        start = 10.dp,
                        end = if (hasMask && onClearMask != null) 6.dp else 10.dp,
                        top = 6.dp,
                        bottom = 6.dp,
                    ),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Brush,
                    contentDescription = null,
                    tint = contentTint,
                    modifier = Modifier.size(14.dp),
                )
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelMedium,
                    color = contentTint,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (hasMask && onClearMask != null) {
                val clearDesc = MediaMaskStrings.clearMaskA11y(locale)
                Box(
                    modifier = Modifier
                        .size(36.dp)
                        .clip(CircleShape)
                        .clickable(role = Role.Button, onClick = onClearMask)
                        .semantics { contentDescription = clearDesc },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Close,
                        contentDescription = null,
                        tint = contentTint,
                        modifier = Modifier.size(14.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun CapsuleOptionPill(
    label: String,
    onClick: () -> Unit,
    ratioGlyph: String? = null,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = CircleShape,
        color = if (colors.isDark) colors.groupedCard else colors.card,
        border = BorderStroke(1.dp, colors.border),
        modifier = Modifier
            .clip(CircleShape)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) { contentDescription = label },
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            if (ratioGlyph != null) {
                MediaRatioGlyph(ratioGlyph, sizeDp = 14f)
            }
            Text(
                text = label,
                style = MaterialTheme.typography.labelMedium,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
private fun ReferenceChip(
    reference: MediaStudioReference,
    loadThumbnail: suspend (String) -> ImageBitmap?,
    onRemove: () -> Unit,
) {
    val colors = GoatTheme.colors
    var bitmap by remember(reference.previewUrl) { mutableStateOf<ImageBitmap?>(null) }
    LaunchedEffect(reference.previewUrl) {
        val preview = reference.previewUrl
        if (!preview.isNullOrBlank()) {
            bitmap = loadThumbnail(preview)
        }
    }
    Row(
        modifier = Modifier
            .clip(RoundedCornerShape(8.dp))
            .background(colors.groupedCard)
            .border(1.dp, colors.border, RoundedCornerShape(8.dp))
            .padding(4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        val loaded = bitmap
        if (loaded != null) {
            Image(
                bitmap = loaded,
                contentDescription = null,
                contentScale = ContentScale.Crop,
                modifier = Modifier
                    .size(32.dp)
                    .clip(RoundedCornerShape(6.dp)),
            )
        } else {
            Box(
                modifier = Modifier.size(32.dp),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.Photo,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
        val removeImageA11y = stringResource(R.string.a8_media_remove_image)
        Box(
            modifier = Modifier
                .size(24.dp)
                .clip(CircleShape)
                .clickable(role = Role.Button, onClick = onRemove)
                .semantics { contentDescription = removeImageA11y },
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = Icons.Rounded.Close,
                contentDescription = null,
                tint = colors.foreground,
                modifier = Modifier.size(14.dp),
            )
        }
    }
}
