package si.goat.mobile.features.richcontent.mermaid

import android.graphics.Bitmap
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AccountTree
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.SwapHoriz
import androidx.compose.material.icons.outlined.SwapVert
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import si.goat.mobile.R
import si.goat.mobile.features.media.viewer.ImageLightboxView
import si.goat.mobile.features.media.viewer.LightboxImageItem
import si.goat.mobile.features.media.viewer.LightboxImageSource
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.features.richcontent.code.CodeBlockFrame
import si.goat.mobile.features.richcontent.code.CodeBlockHeaderButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import java.io.ByteArrayOutputStream
import kotlin.math.min

private val ContentPadding = 12.dp
private val DirectionToggleIconSize = 16.dp

/** LRU render cache capacity matching RN `DIAGRAM_CACHE_LIMIT = 64` (`mermaidDiagrams.ts:23`). */
internal const val MAX_MERMAID_RENDER_CACHE_ENTRIES: Int = 64

internal sealed interface MermaidRenderState {
    data object Loading : MermaidRenderState
    data class Ready(
        val layout: MermaidLayout,
        val originalLayout: MermaidLayout = layout,
        val portraitVerticalLayout: MermaidLayout? = null,
        val canReflowPortraitVertical: Boolean = portraitVerticalLayout != null,
    ) : MermaidRenderState
    data class Error(val error: MermaidParseResult.Error) : MermaidRenderState
}

internal object MermaidRenderCache {
    private val lock = Any()
    private val entries = object : LinkedHashMap<String, MermaidRenderState>(
        MAX_MERMAID_RENDER_CACHE_ENTRIES,
        0.75f,
        true,
    ) {
        override fun removeEldestEntry(
            eldest: MutableMap.MutableEntry<String, MermaidRenderState>?,
        ): Boolean = size > MAX_MERMAID_RENDER_CACHE_ENTRIES
    }

    fun get(code: String): MermaidRenderState? = synchronized(lock) { entries[code] }

    fun put(code: String, state: MermaidRenderState) {
        if (state is MermaidRenderState.Loading) return
        synchronized(lock) { entries[code] = state }
    }

    fun clear() {
        synchronized(lock) { entries.clear() }
    }
}

internal suspend fun computeMermaidRenderState(
    code: String,
    dispatcher: CoroutineDispatcher = Dispatchers.Default,
): MermaidRenderState = withContext(dispatcher) {
    when (val parsed = MermaidParser.parse(code)) {
        is MermaidParseResult.Ready -> {
            val diagram = parsed.diagram
            val originalLayout = MermaidLayoutEngine.layout(diagram)
            val portraitVerticalLayout = if (MermaidOrientationPolicy.supportsPortraitVerticalReflow(diagram)) {
                MermaidLayoutEngine.layout(diagram, preferPortraitVertical = true)
            } else {
                null
            }
            MermaidRenderState.Ready(
                layout = originalLayout,
                originalLayout = originalLayout,
                portraitVerticalLayout = portraitVerticalLayout,
                canReflowPortraitVertical = portraitVerticalLayout != null,
            )
        }
        is MermaidParseResult.Error -> MermaidRenderState.Error(parsed)
    }
}

/**
 * Offline Mermaid diagram renderer porting RN `apps/mobile/src/native/MermaidCodeBlock.tsx`
 * using the iOS trunk offline parser/layout and Compose Canvas vector rendering.
 *
 * - Frame header label: `"Mermaid"`.
 * - Header buttons: subtle compact `Vertical / Original` toggle (only for originally horizontal
 *   flowcharts/state graphs while viewing the diagram), `"Show code"` / `"Show diagram"` (only
 *   when the diagram rendered), and `"Copy code"`.
 * - Responsive portrait reflow: on narrow inline viewports (`maxWidth < 520.dp`), horizontal
 *   flowcharts/state graphs (`LR -> TD`, `RL -> BT`, including compound subgraphs) automatically
 *   stack vertically for phone legibility while wide viewports (`>= 520.dp`) preserve the original
 *   horizontal layout.
 * - Loading state: shows the code fallback without error banner while parsing/laying out off the
 *   main thread on [Dispatchers.Default], matching RN's `Suspense` fallback.
 * - Error state: `"Unable to render diagram: {message}"` above selectable monospace source.
 * - Diagram scales to width keeping its aspect ratio; tapping renders a 3072px longest-side Bitmap
 *   on the code block background and opens [ImageLightboxView] in a full-screen [Dialog] with an
 *   optional fullscreen `Vertical / Original` toggle for originally horizontal graphs.
 */
@Composable
fun MermaidCodeBlock(
    code: String,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val configuration = LocalConfiguration.current
    val haptic = LocalHapticFeedback.current
    val theme = remember(colors) { MermaidThemePalette.from(colors) }
    val isKorean = remember(configuration) {
        configuration.locales.takeIf { !it.isEmpty }?.get(0)?.language == "ko"
    }

    val cachedState = remember(code) { MermaidRenderCache.get(code) }
    var renderState by remember(code) {
        mutableStateOf(cachedState ?: MermaidRenderState.Loading)
    }
    LaunchedEffect(code) {
        if (cachedState == null) {
            val computed = computeMermaidRenderState(code, Dispatchers.Default)
            MermaidRenderCache.put(code, computed)
            renderState = computed
        }
    }

    val readyState = renderState as? MermaidRenderState.Ready
    val error = (renderState as? MermaidRenderState.Error)?.error
    val errorMessage = error?.formatMessage(context.resources)

    var showCode by remember(code) { mutableStateOf(false) }
    var orientationOverride by remember(code) { mutableStateOf(MermaidOrientationOverride.AUTO) }
    var expandedBitmap by remember(code) { mutableStateOf<Bitmap?>(null) }
    var expandedUseVertical by remember(code) { mutableStateOf(false) }
    val mermaidLabel = stringResource(R.string.artifacts_kind_mermaid)
    val mermaidDiagramTitle = stringResource(R.string.mermaid_diagram_title)
    val openFullscreenHint = stringResource(R.string.mermaid_open_fullscreen_hint)

    val canReflowOrientation =
        readyState?.canReflowPortraitVertical == true && readyState.portraitVerticalLayout != null

    BoxWithConstraints(modifier = modifier.fillMaxWidth()) {
        val viewportWidthDp = maxWidth.value
        val useVertical = MermaidOrientationPolicy.shouldUsePortraitVertical(
            canReflow = canReflowOrientation,
            viewportWidthDp = viewportWidthDp,
            override = orientationOverride,
        )
        val layout = readyState?.let { ready ->
            MermaidOrientationPolicy.resolveLayout(
                originalLayout = ready.originalLayout,
                portraitVerticalLayout = ready.portraitVerticalLayout,
                viewportWidthDp = viewportWidthDp,
                override = orientationOverride,
            )
        }

        CodeBlockFrame(
            label = mermaidLabel,
            modifier = Modifier.fillMaxWidth(),
            actions = {
                if (canReflowOrientation && !showCode) {
                    MermaidDirectionToggleButton(
                        useVertical = useVertical,
                        isKorean = isKorean,
                        tint = colors.foregroundMuted,
                        onClick = {
                            haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                            orientationOverride = MermaidOrientationPolicy.nextToggleOverride(
                                currentlyVertical = useVertical,
                                viewportWidthDp = viewportWidthDp,
                            )
                        },
                    )
                }
                if (layout != null) {
                    CodeBlockHeaderButton(
                        icon = if (showCode) Icons.Outlined.AccountTree else Icons.Outlined.Code,
                        label = stringResource(
                            if (showCode) R.string.mermaid_show_diagram else R.string.mermaid_show_code,
                        ),
                        onClick = { showCode = !showCode },
                    )
                }
                CodeBlockHeaderButton(
                    icon = Icons.Outlined.ContentCopy,
                    label = stringResource(R.string.rich_code_copy),
                    onClick = {
                        RichContentSharing.copyText(context, code, label = mermaidLabel)
                        haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    },
                )
            },
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(ContentPadding),
            ) {
                if (errorMessage != null) {
                    Text(
                        text = stringResource(R.string.mermaid_render_error, errorMessage),
                        style = MaterialTheme.typography.labelSmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(bottom = 8.dp),
                    )
                }

                if (layout != null && !showCode) {
                    val aspectRatio = (layout.width / layout.height).coerceIn(0.15f, 5f)
                    Box(
                        modifier = Modifier.fillMaxWidth(),
                        contentAlignment = Alignment.Center,
                    ) {
                        Canvas(
                            modifier = Modifier
                                .widthIn(max = layout.width.dp)
                                .fillMaxWidth()
                                .aspectRatio(aspectRatio)
                                .clickable(
                                    role = Role.Button,
                                    onClickLabel = openFullscreenHint,
                                    onClick = {
                                        haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                                        expandedUseVertical = useVertical
                                        expandedBitmap = renderMermaidToBitmap(
                                            layout = layout,
                                            theme = theme,
                                            longestSidePx = MERMAID_EXPORT_LONGEST_SIDE_PX,
                                        )
                                    },
                                )
                                .semantics {
                                    contentDescription = mermaidDiagramTitle
                                    role = Role.Button
                                },
                        ) {
                            val scale = min(size.width / layout.width, size.height / layout.height)
                            val offsetX = (size.width - layout.width * scale) / 2f
                            val offsetY = (size.height - layout.height * scale) / 2f
                            drawIntoCanvas { canvas ->
                                val native = canvas.nativeCanvas
                                native.save()
                                native.translate(offsetX, offsetY)
                                native.scale(scale, scale)
                                drawMermaidLayout(native, layout, theme)
                                native.restore()
                            }
                        }
                    }
                } else {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                    ) {
                        SelectionContainer {
                            Text(
                                text = code,
                                style = GoatTokens.MonoStyle.copy(color = colors.foreground),
                                softWrap = false,
                            )
                        }
                    }
                }
            }
        }
    }

    val activeBitmap = expandedBitmap
    if (activeBitmap != null) {
        val orientationSuffix = if (expandedUseVertical) "v" else "o"
        val lightboxItem = remember(activeBitmap, mermaidDiagramTitle, orientationSuffix) {
            LightboxImageItem(
                id = "mermaid-${code.hashCode()}-$orientationSuffix",
                title = mermaidDiagramTitle,
                contentDescription = mermaidDiagramTitle,
                mimeType = "image/png",
                source = LightboxImageSource.BitmapSource(activeBitmap.asImageBitmap()),
            )
        }
        Dialog(
            onDismissRequest = { expandedBitmap = null },
            properties = DialogProperties(
                usePlatformDefaultWidth = false,
                decorFitsSystemWindows = false,
            ),
        ) {
            ImageLightboxView(
                images = listOf(lightboxItem),
                onDismiss = { expandedBitmap = null },
                onShare = {
                    val stream = ByteArrayOutputStream()
                    if (activeBitmap.compress(Bitmap.CompressFormat.PNG, 100, stream)) {
                        RichContentSharing.shareBytes(
                            context = context,
                            fileName = "Mermaid diagram.png",
                            mimeType = "image/png",
                            bytes = stream.toByteArray(),
                        )
                    }
                },
                headerActions = if (canReflowOrientation && readyState?.portraitVerticalLayout != null) {
                    {
                        MermaidDirectionToggleButton(
                            useVertical = expandedUseVertical,
                            isKorean = isKorean,
                            tint = GoatTokens.DarkPrimaryInk,
                            onClick = {
                                haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                                val nextVertical = !expandedUseVertical
                                val nextLayout = if (nextVertical) {
                                    readyState.portraitVerticalLayout
                                } else {
                                    readyState.originalLayout
                                }
                                expandedUseVertical = nextVertical
                                expandedBitmap = renderMermaidToBitmap(
                                    layout = nextLayout,
                                    theme = theme,
                                    longestSidePx = MERMAID_EXPORT_LONGEST_SIDE_PX,
                                )
                            },
                        )
                    }
                } else {
                    null
                },
            )
        }
    }
}

/**
 * Compact monochrome `Vertical / Original` toggle matching Recessed Precision (`INV-01`, `INV-03`,
 * `INV-07`, `PHIL-02`, `PHIL-03`) with a full 48dp Android touch target.
 */
@Composable
private fun MermaidDirectionToggleButton(
    useVertical: Boolean,
    isKorean: Boolean,
    tint: Color,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val copy = MermaidOrientationPolicy.toggleCopy(useVertical = useVertical, isKorean = isKorean)
    val icon = if (useVertical) Icons.Outlined.SwapVert else Icons.Outlined.SwapHoriz
    Row(
        modifier = modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clip(RoundedCornerShape(8.dp))
            .clickable(
                role = Role.Button,
                onClickLabel = copy.toggleActionDescription,
                onClick = onClick,
            )
            .padding(horizontal = 8.dp)
            .semantics {
                contentDescription = copy.toggleActionDescription
                stateDescription = copy.stateDescription
                role = Role.Button
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(DirectionToggleIconSize),
        )
        Text(
            text = copy.activeLabel,
            style = MaterialTheme.typography.labelMedium,
            color = tint,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}
