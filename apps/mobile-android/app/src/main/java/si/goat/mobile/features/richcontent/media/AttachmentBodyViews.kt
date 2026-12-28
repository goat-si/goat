package si.goat.mobile.features.richcontent.media

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.DisableSelection
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.features.media.viewer.LightboxMath
import si.goat.mobile.features.richcontent.code.SyntaxHighlighter
import si.goat.mobile.features.richcontent.code.resolveHighlightLanguage
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import kotlin.math.max
import kotlin.math.roundToInt

private val DELIMITED_CELL_WIDTH = 192.dp

/**
 * RN `FileModeSwitch` (`features/files/FileModeSwitch.tsx` + `SegmentedControl.tsx` +
 * `ThreadFile--markdown-readme.png`): full-pill recessed track with a raised inner pill on the
 * active segment (`PHIL-01`), keeping Android's 48dp touch floor.
 */
@Composable
internal fun AttachmentModeSwitch(
    rendered: Boolean,
    onChange: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    // Recessed outer track -> raised active pill in both Light (#EAECF0 -> #FDFDFE) and Dark (#24262C -> #2B2E35).
    val trackColor = if (colors.isDark) colors.card else colors.groupedCard
    Surface(
        shape = CircleShape,
        color = trackColor,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 8.dp),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .selectableGroup(),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            ModeSwitchTab(
                label = stringResource(R.string.notes_preview),
                isSelected = rendered,
                onClick = { onChange(true) },
                modifier = Modifier.weight(1f),
            )
            ModeSwitchTab(
                label = stringResource(R.string.files_mode_source),
                isSelected = !rendered,
                onClick = { onChange(false) },
                modifier = Modifier.weight(1f),
            )
        }
    }
}

@Composable
private fun ModeSwitchTab(
    label: String,
    isSelected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val activeFill = if (colors.isDark) colors.groupedCard else colors.card
    Box(
        contentAlignment = Alignment.Center,
        modifier = modifier
            .heightIn(min = GoatLayout.MinTouchTarget)
            .clip(CircleShape)
            .selectable(
                selected = isSelected,
                role = Role.Tab,
                onClick = onClick,
            )
            .padding(3.dp),
    ) {
        Box(
            contentAlignment = Alignment.Center,
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 42.dp)
                .clip(CircleShape)
                .background(if (isSelected) activeFill else Color.Transparent, CircleShape)
                .then(
                    if (isSelected) {
                        Modifier.border(GoatLayout.HairlineWidth, colors.border, CircleShape)
                    } else {
                        Modifier
                    },
                )
                .padding(horizontal = 12.dp, vertical = 6.dp),
        ) {
            Text(
                text = label,
                style = GoatType.Segment.copy(
                    fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium,
                ),
                color = if (isSelected) colors.foreground else colors.foregroundMuted,
                maxLines = 1,
            )
        }
    }
}

/** RN `FilePreviewNotice` (`features/files/FilePreviewFeedback.tsx`). */
@Composable
internal fun AttachmentPreviewNotice(
    message: String,
    title: String? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        color = colors.warningSurface,
        border = BorderStroke(GoatTokens.BorderWidth, colors.warningBorder),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            if (!title.isNullOrBlank()) {
                Text(
                    text = title.uppercase(),
                    style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Bold),
                    color = colors.warning,
                )
            }
            Text(
                text = message,
                style = MaterialTheme.typography.bodySmall,
                color = colors.warning,
            )
        }
    }
}

/** RN `FilePreviewLoading` (`features/files/FilePreviewFeedback.tsx`). */
@Composable
internal fun AttachmentLoadingState(
    message: String,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
    ) {
        CircularProgressIndicator(
            color = colors.foreground,
            strokeWidth = 2.dp,
            modifier = Modifier.size(28.dp),
        )
        Text(
            text = message,
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foregroundMuted,
            textAlign = TextAlign.Center,
        )
    }
}

/** Centered state card matching RN `EmptyState` inside `AttachmentDocumentBody.tsx`. */
@Composable
internal fun AttachmentMessageState(
    title: String,
    detail: String,
    actionLabel: String? = null,
    actionEnabled: Boolean = true,
    onAction: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .padding(24.dp),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = RoundedCornerShape(GoatRadius.InboxCard),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(24.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleLarge,
                    color = colors.foreground,
                )
                Text(
                    text = detail,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
                if (actionLabel != null && onAction != null) {
                    GoatPrimaryButton(
                        text = actionLabel,
                        onClick = onAction,
                        enabled = actionEnabled,
                        modifier = Modifier.padding(top = 6.dp),
                    )
                }
            }
        }
    }
}

/**
 * Line-numbered, syntax-highlighted monospace source viewer with word-wrap toggle on flat screen
 * canvas (`SourceFileSurface.tsx`, `ThreadFile--typescript-source.png`).
 */
@Composable
internal fun AttachmentSourceCodeBody(
    text: String,
    wordWrap: Boolean,
    modifier: Modifier = Modifier,
    fileName: String? = null,
) {
    val colors = GoatTheme.colors
    val language = remember(fileName) { fileName?.let { resolveHighlightLanguage(path = it) } }
    val highlightedLines = remember(text, language, colors.isDark) {
        SyntaxHighlighter.highlightLines(
            code = text,
            language = language,
            isDark = colors.isDark,
            enabled = language != null && language != "text",
        )
    }
    val digits = remember(highlightedLines.size) { max(2, highlightedLines.size.toString().length) }
    val gutterWidth = (digits * 9 + 18).dp
    val horizontalScrollState = rememberScrollState()

    val listModifier = if (wordWrap) {
        modifier
            .fillMaxSize()
            .background(colors.screen)
    } else {
        modifier
            .fillMaxSize()
            .background(colors.screen)
            .horizontalScroll(horizontalScrollState)
    }

    GoatSelectionContainer(modifier = listModifier) {
        LazyColumn(
            modifier = if (wordWrap) Modifier.fillMaxSize() else Modifier.widthIn(min = 360.dp),
            contentPadding = PaddingValues(vertical = 10.dp, horizontal = 8.dp),
        ) {
            itemsIndexed(
                items = highlightedLines,
                key = { index, _ -> index },
            ) { index, line ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(vertical = 2.dp),
                    verticalAlignment = Alignment.Top,
                ) {
                    DisableSelection {
                        Text(
                            text = (index + 1).toString(),
                            style = GoatTokens.MonoStyle,
                            color = colors.foregroundTertiary,
                            textAlign = TextAlign.End,
                            maxLines = 1,
                            modifier = Modifier
                                .width(gutterWidth)
                                .padding(end = 12.dp),
                        )
                    }
                    Text(
                        text = line,
                        style = GoatTokens.MonoStyle,
                        color = colors.foreground,
                        softWrap = wordWrap,
                        maxLines = if (wordWrap) Int.MAX_VALUE else 1,
                        modifier = if (wordWrap) Modifier.weight(1f) else Modifier.padding(end = 16.dp),
                    )
                }
            }
        }
    }
}

/** RN `DelimitedFilePreview` (`features/files/DelimitedFilePreview.tsx`). */
@Composable
internal fun AttachmentDelimitedTableBody(
    table: DelimitedTable,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val horizontalScrollState = rememberScrollState()

    Column(modifier = modifier.fillMaxSize().background(colors.card)) {
        if (table.truncated) {
            AttachmentPreviewNotice(
                message = stringResource(R.string.files_table_truncated_notice),
            )
        }
        GoatSelectionContainer(
            modifier = Modifier
                .fillMaxSize()
                .horizontalScroll(horizontalScrollState),
        ) {
            LazyColumn(modifier = Modifier.fillMaxSize()) {
                itemsIndexed(
                    items = table.rows,
                    key = { index, _ -> index },
                ) { rowIndex, row ->
                    val isHeader = rowIndex == 0
                    Row(
                        modifier = Modifier.background(
                            if (isHeader) colors.groupedCard else colors.card,
                        ),
                    ) {
                        row.forEach { cell ->
                            Box(
                                modifier = Modifier
                                    .width(DELIMITED_CELL_WIDTH)
                                    .border(
                                        width = 0.5.dp,
                                        color = colors.border,
                                    )
                                    .padding(horizontal = 12.dp, vertical = 8.dp),
                            ) {
                                Text(
                                    text = cell,
                                    style = MaterialTheme.typography.bodyMedium.copy(
                                        fontWeight = if (isHeader) FontWeight.SemiBold else FontWeight.Normal,
                                    ),
                                    color = colors.foreground,
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

/** Zoomable inline image body for image attachments (pinch 1x..4x, double-tap 1x<->2.5x, pan). */
@Composable
internal fun AttachmentZoomableImageBody(
    payload: HostMediaPayload,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var decoded by remember(payload) { mutableStateOf<DecodedMedia?>(null) }

    LaunchedEffect(payload) {
        decoded = loadAndDecodeMedia(
            fallbackName = payload.name,
            fallbackMimeType = payload.mimeType,
            load = { HostCallResult.Success(payload) },
        )
    }

    when (val media = decoded) {
        null -> AttachmentLoadingState(message = stringResource(R.string.media_loading_image), modifier = modifier)

        is DecodedMedia.Failed -> AttachmentMessageState(
            title = stringResource(R.string.files_unavailable_title),
            detail = media.message ?: stringResource(R.string.media_image_unavailable),
            actionLabel = stringResource(R.string.action_try_again),
            onAction = onRetry,
            modifier = modifier,
        )

        is DecodedMedia.Svg -> {
            Box(
                modifier = modifier
                    .fillMaxSize()
                    .background(colors.screen)
                    .padding(16.dp),
                contentAlignment = Alignment.Center,
            ) {
                LockedDownSvgView(
                    svgXml = media.xml,
                    contentDescriptionText = payload.name,
                    modifier = Modifier.fillMaxSize(),
                )
            }
        }

        is DecodedMedia.Raster -> {
            var scale by remember(media) { mutableFloatStateOf(LightboxMath.MIN_ZOOM) }
            var offsetX by remember(media) { mutableFloatStateOf(0f) }
            var offsetY by remember(media) { mutableFloatStateOf(0f) }
            var viewportSize by remember { mutableStateOf(IntSize.Zero) }
            val imageW = media.bitmap.width.toFloat()
            val imageH = media.bitmap.height.toFloat()

            val zoomLabel = if (LightboxMath.isZoomed(scale)) {
                stringResource(R.string.media_zoomed_percent, (scale * 100).roundToInt())
            } else {
                stringResource(R.string.media_default_zoom)
            }
            val zoomActionLabel = stringResource(
                if (LightboxMath.isZoomed(scale)) R.string.media_reset_zoom else R.string.media_zoom_in,
            )

            Box(
                contentAlignment = Alignment.Center,
                modifier = modifier
                    .fillMaxSize()
                    .background(colors.screen)
                    .onSizeChanged { viewportSize = it }
                    .semantics {
                        contentDescription = payload.name
                        stateDescription = zoomLabel
                        customActions = listOf(
                            CustomAccessibilityAction(
                                label = zoomActionLabel,
                            ) {
                                scale = LightboxMath.toggleDoubleTapZoom(scale)
                                offsetX = 0f
                                offsetY = 0f
                                true
                            },
                        )
                    }
                    .pointerInput(media) {
                        detectTapGestures(
                            onDoubleTap = {
                                scale = LightboxMath.toggleDoubleTapZoom(scale)
                                offsetX = 0f
                                offsetY = 0f
                            },
                        )
                    }
                    .pointerInput(media) {
                        awaitEachGesture {
                            awaitFirstDown(requireUnconsumed = false)
                            do {
                                val event = awaitPointerEvent()
                                val pressedCount = event.changes.count { it.pressed }
                                if (pressedCount == 0) break
                                val zoomChange = event.calculateZoom()
                                val panChange = event.calculatePan()
                                if (pressedCount >= 2 || LightboxMath.isZoomed(scale)) {
                                    val nextScale = LightboxMath.clampZoom(scale * zoomChange)
                                    val (cx, cy) = LightboxMath.clampPanOffset(
                                        offsetX = offsetX + panChange.x,
                                        offsetY = offsetY + panChange.y,
                                        scale = nextScale,
                                        viewportWidth = viewportSize.width.toFloat(),
                                        viewportHeight = viewportSize.height.toFloat(),
                                        imageWidth = imageW,
                                        imageHeight = imageH,
                                    )
                                    scale = nextScale
                                    offsetX = cx
                                    offsetY = cy
                                    event.changes.forEach { if (it.positionChanged()) it.consume() }
                                }
                            } while (event.changes.any { it.pressed })
                        }
                    },
            ) {
                Image(
                    bitmap = media.imageBitmap,
                    contentDescription = null,
                    contentScale = ContentScale.Fit,
                    modifier = Modifier
                        .fillMaxSize()
                        .graphicsLayer {
                            scaleX = scale
                            scaleY = scale
                            translationX = offsetX
                            translationY = offsetY
                        },
                )
            }
        }
    }
}
