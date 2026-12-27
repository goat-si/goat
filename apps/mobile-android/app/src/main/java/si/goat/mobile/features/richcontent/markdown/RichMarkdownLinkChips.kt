package si.goat.mobile.features.richcontent.markdown

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Forum
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.takeOrElse
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.artifacts.artifactIcon
import si.goat.mobile.features.artifacts.kindLabelResOrNull
import si.goat.mobile.features.richcontent.math.rememberInlineMathContent

/** Annotation over an inline source-control brand icon placeholder (item = forge kind, e.g. `"github"`). */
const val LINK_ICON_TAG = "rich-link-icon"
const val LINK_ICON_ID_PREFIX = "rich-link-icon:"

/** Annotation over an inline workspace file link chip (item = `"<pierreIcon>:<displayLabel>"`). */
const val FILE_LINK_CHIP_TAG = "rich-file-link-chip"
const val FILE_LINK_CHIP_ID_PREFIX = "rich-file-link-chip:"

data class FileLinkChipSpec(
    val icon: String,
    val label: String,
)

fun encodeFileLinkChipPayload(icon: String, label: String): String = "$icon:$label"

fun decodeFileLinkChipPayload(payload: String): FileLinkChipSpec {
    val sep = payload.indexOf(':')
    return if (sep <= 0) {
        FileLinkChipSpec(icon = "default", label = payload)
    } else {
        FileLinkChipSpec(icon = payload.substring(0, sep), label = payload.substring(sep + 1))
    }
}

/** Appends a leading inline source-control icon placeholder when [href] matches a known forge host. */
internal fun appendSourceControlLinkIcon(builder: AnnotatedString.Builder, href: String) {
    val icon = resolveSourceControlLinkIcon(href) ?: return
    builder.pushStringAnnotation(LINK_ICON_TAG, icon.kind)
    builder.appendInlineContent(LINK_ICON_ID_PREFIX + icon.kind, "\uFFFC")
    builder.pop()
}

/**
 * Appends an inline workspace file link chip with its Pierre file-type icon inside [LINK_TAG].
 * Keeps [authoredLabel] as Compose `alternateText` so copy/paste and accessibility text stay exact.
 */
internal fun appendFileLinkChip(
    builder: AnnotatedString.Builder,
    href: String,
    parsed: ParsedMarkdownFileLink,
    authoredLabel: String,
) {
    val icon = resolveMarkdownFileIcon(parsed.path)
    val displayLabel = formatFileLinkChipLabel(parsed, authoredLabel)
    val alternateText = authoredLabel.ifBlank { displayLabel }.ifBlank { href }
    val payload = encodeFileLinkChipPayload(icon, displayLabel)
    builder.pushStringAnnotation(LINK_TAG, href)
    builder.pushStringAnnotation(FILE_LINK_CHIP_TAG, payload)
    builder.appendInlineContent(FILE_LINK_CHIP_ID_PREFIX + payload, alternateText)
    builder.pop()
    builder.pop()
}

/** WCAG AA readable cyan-teal accent matching RN `contextChipPresentation("mention").accent` (`#0096af`). */
private fun fileChipAccentColor(colors: GoatColorTokens): Color =
    if (colors.isDark) Color(0xFF4DD0E1) else Color(0xFF006B7D)

/**
 * Builds the combined [InlineTextContent] map for a [MarkdownText] node:
 * inline math formulas, `goat-thread://` thread chips, source-control brand icons, and workspace file chips.
 */
@Composable
internal fun rememberRichMarkdownInlineContent(
    annotated: AnnotatedString,
    style: TextStyle,
    colors: GoatColorTokens,
): Map<String, InlineTextContent> {
    val context = LocalContext.current
    val appContext = remember(context) { context.applicationContext ?: context }
    val formulas = remember(annotated) {
        annotated.getStringAnnotations(INLINE_MATH_TAG, 0, annotated.length).map { it.item }
    }
    val inlineMath = rememberInlineMathContent(formulas, style, style.color.takeOrElse { colors.foreground })
    val threadChipLabels = remember(annotated) {
        annotated.getStringAnnotations(THREAD_CHIP_TAG, 0, annotated.length).map { it.item }.distinct()
    }
    val linkIconKinds = remember(annotated) {
        annotated.getStringAnnotations(LINK_ICON_TAG, 0, annotated.length).map { it.item }.distinct()
    }
    val fileChipPayloads = remember(annotated) {
        annotated.getStringAnnotations(FILE_LINK_CHIP_TAG, 0, annotated.length).map { it.item }.distinct()
    }

    val chipMeasurer = if (threadChipLabels.isEmpty()) null else rememberTextMeasurer()
    val chipStyle = MaterialTheme.typography.labelMedium
    val density = LocalDensity.current

    return remember(inlineMath, threadChipLabels, linkIconKinds, fileChipPayloads, style.fontSize, colors, appContext, chipMeasurer, chipStyle, density) {
        if (threadChipLabels.isEmpty() && linkIconKinds.isEmpty() && fileChipPayloads.isEmpty()) {
            inlineMath
        } else {
            buildMap(inlineMath.size + threadChipLabels.size + linkIconKinds.size + fileChipPayloads.size) {
                putAll(inlineMath)
                val baseSp = if (style.fontSize.isSp) style.fontSize.value else 15f
                val iconSp = (baseSp * 0.90f).coerceIn(12f, 20f)

                for (label in threadChipLabels) {
                    val chip = decodeReferenceChip(label)
                    val kind = chip.artifactKind?.let(::kindLabelResOrNull)?.let(appContext::getString)
                    val name = if (chip.artifactKind != null && chip.label.isBlank()) appContext.getString(R.string.artifacts_default_title) else chip.label
                    val title = if (name.length > 28) name.take(27) + "\u2026" else name
                    val clipped = listOfNotNull(title, kind, chip.version?.let { "v$it" }).joinToString(" \u00b7 ")
                    // The room the chip takes, so the words after it follow directly. One wider than a line clips its label.
                    val labelPx = checkNotNull(chipMeasurer).measure(clipped, chipStyle, maxLines = 1).size.width
                    val chipWidth = with(density) { (labelPx.toDp() + REFERENCE_CHIP_FRAME).toSp().value }.coerceAtMost(baseSp * 22f).sp
                    put(
                        THREAD_CHIP_ID_PREFIX + label,
                        InlineTextContent(
                            placeholder = Placeholder(
                                width = chipWidth,
                                height = 1.45.em,
                                placeholderVerticalAlign = PlaceholderVerticalAlign.TextCenter,
                            ),
                        ) {
                            ThreadChipInlineView(clipped = clipped, icon = chip.artifactKind?.let { artifactIcon(it.ifEmpty { "markdown" }) } ?: Icons.Outlined.Forum, colors = colors)
                        },
                    )
                }

                for (kind in linkIconKinds) {
                    val icon = resolveSourceControlLinkIconByKind(kind) ?: continue
                    put(
                        LINK_ICON_ID_PREFIX + kind,
                        InlineTextContent(
                            placeholder = Placeholder(
                                width = (iconSp + 3.5f).sp,
                                height = iconSp.sp,
                                placeholderVerticalAlign = PlaceholderVerticalAlign.TextCenter,
                            ),
                        ) {
                            SourceControlLinkIconView(
                                icon = icon,
                                iconSizeSp = iconSp,
                                linkColor = colors.link,
                                appContext = appContext,
                            )
                        },
                    )
                }

                val fileAccent = fileChipAccentColor(colors)
                for (payload in fileChipPayloads) {
                    val spec = decodeFileLinkChipPayload(payload)
                    val clipped = if (spec.label.length > 32) spec.label.take(31) + "\u2026" else spec.label
                    val weightedEm = clipped.sumOf { ch -> if (isCjkOrHangulChar(ch)) 1.08 else 0.62 }.toFloat()
                    val widthEm = (weightedEm + 2.6f).coerceIn(4.2f, 24.0f).em
                    val assetPath = markdownFileIconAssetPath(spec.icon)
                    put(
                        FILE_LINK_CHIP_ID_PREFIX + payload,
                        InlineTextContent(
                            placeholder = Placeholder(
                                width = widthEm,
                                height = 1.45.em,
                                placeholderVerticalAlign = PlaceholderVerticalAlign.TextCenter,
                            ),
                        ) {
                            FileLinkChipInlineView(
                                assetPath = assetPath,
                                clippedLabel = clipped,
                                accentColor = fileAccent,
                                colors = colors,
                                appContext = appContext,
                            )
                        },
                    )
                }
            }
        }
    }
}

/** Everything in a reference chip but its label: the padding, the icon, the space after it, and the border with a rounding margin. */
private val REFERENCE_CHIP_FRAME = 12.dp + 12.dp + 4.dp + 2.dp

@Composable
private fun ThreadChipInlineView(
    clipped: String,
    icon: ImageVector,
    colors: GoatColorTokens,
) {
    Surface(
        shape = RoundedCornerShape(6.dp),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(12.dp),
            )
            Text(
                text = clipped,
                style = MaterialTheme.typography.labelMedium,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
private fun SourceControlLinkIconView(
    icon: MarkdownSourceControlIcon,
    iconSizeSp: Float,
    linkColor: Color,
    appContext: android.content.Context,
) {
    val bitmap = remember(icon.assetPath, appContext) {
        MarkdownLinkIconBitmapCache.getOrLoad(appContext, icon.assetPath)
    }
    val iconDp = with(LocalDensity.current) { iconSizeSp.sp.toDp() }
    Box(
        modifier = Modifier.fillMaxSize(),
        contentAlignment = Alignment.CenterStart,
    ) {
        if (bitmap != null) {
            Image(
                bitmap = bitmap,
                contentDescription = null,
                contentScale = ContentScale.Fit,
                colorFilter = if (icon.tints) ColorFilter.tint(linkColor) else null,
                modifier = Modifier.size(iconDp),
            )
        }
    }
}

@Composable
private fun FileLinkChipInlineView(
    assetPath: String,
    clippedLabel: String,
    accentColor: Color,
    colors: GoatColorTokens,
    appContext: android.content.Context,
) {
    val bitmap = remember(assetPath, appContext) {
        MarkdownLinkIconBitmapCache.getOrLoad(appContext, assetPath)
    }
    Surface(
        shape = RoundedCornerShape(6.dp),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            if (bitmap != null) {
                Image(
                    bitmap = bitmap,
                    contentDescription = null,
                    contentScale = ContentScale.Fit,
                    colorFilter = null,
                    modifier = Modifier.size(13.dp),
                )
            }
            Text(
                text = clippedLabel,
                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Medium),
                color = accentColor,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}
