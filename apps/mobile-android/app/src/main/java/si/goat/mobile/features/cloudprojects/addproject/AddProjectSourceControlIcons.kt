package si.goat.mobile.features.cloudprojects.addproject

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme

/**
 * Vector artwork and renderer for source control host marks.
 * RN truth:
 * - apps/mobile/src/features/projects/SourceControlIcon.tsx:9-76
 * - packages/goat2-client/src/forge-definitions/{github,gitlab,bitbucket,forgejo,gitcafe,azure-devops,cursor-origin}/icon.ts
 */
data class SourceControlIconStop(
    val offset: Float,
    val color: Color,
)

data class SourceControlIconGradient(
    val id: String,
    val startX: Float,
    val startY: Float,
    val endX: Float,
    val endY: Float,
    val stops: List<SourceControlIconStop>,
)

sealed interface SourceControlIconPaint {
    data object CurrentColor : SourceControlIconPaint
    data class Fixed(val color: Color) : SourceControlIconPaint
    data class GradientRef(val id: String) : SourceControlIconPaint
}

data class SourceControlIconPath(
    val pathData: String,
    val fill: SourceControlIconPaint? = null,
    val evenOdd: Boolean = false,
    val fillAlpha: Float = 1f,
    val stroke: Color? = null,
    val strokeWidth: Float = 0f,
)

data class SourceControlIconArtwork(
    val minX: Float,
    val minY: Float,
    val width: Float,
    val height: Float,
    val paths: List<SourceControlIconPath>,
    val gradients: List<SourceControlIconGradient> = emptyList(),
)

private fun brandColor(hex: String): Color {
    val clean = hex.removePrefix("#")
    val r = clean.substring(0, 2).toInt(16)
    val g = clean.substring(2, 4).toInt(16)
    val b = clean.substring(4, 6).toInt(16)
    return Color(red = r / 255f, green = g / 255f, blue = b / 255f)
}

private val GITHUB_ICON = SourceControlIconArtwork(
    minX = 0f,
    minY = 0f,
    width = 16f,
    height = 16f,
    paths = listOf(
        SourceControlIconPath(
            pathData = "M8 0C3.58 0 0 3.58 0 8C0 11.54 2.29 14.53 5.47 15.59C5.87 15.66 6.02 15.42 6.02 15.21C6.02 15.02 6.01 14.39 6.01 13.72C4 14.09 3.48 13.23 3.32 12.78C3.23 12.55 2.84 11.84 2.5 11.65C2.22 11.5 1.82 11.13 2.49 11.12C3.12 11.11 3.57 11.7 3.72 11.94C4.44 13.15 5.59 12.81 6.05 12.6C6.12 12.08 6.33 11.73 6.56 11.53C4.78 11.33 2.92 10.64 2.92 7.58C2.92 6.71 3.23 5.99 3.74 5.43C3.66 5.23 3.38 4.41 3.82 3.31C3.82 3.31 4.49 3.1 6.02 4.13C6.66 3.95 7.34 3.86 8.02 3.86C8.7 3.86 9.38 3.95 10.02 4.13C11.55 3.09 12.22 3.31 12.22 3.31C12.66 4.41 12.38 5.23 12.3 5.43C12.81 5.99 13.12 6.7 13.12 7.58C13.12 10.65 11.25 11.33 9.47 11.53C9.76 11.78 10.01 12.26 10.01 13.01C10.01 14.08 10 14.94 10 15.21C10 15.42 10.15 15.67 10.55 15.59C13.71 14.53 16 11.53 16 8C16 3.58 12.42 0 8 0Z",
            fill = SourceControlIconPaint.CurrentColor,
            evenOdd = true,
        ),
    ),
)

private val GITLAB_ICON = SourceControlIconArtwork(
    minX = 0f,
    minY = 0f,
    width = 32f,
    height = 32f,
    paths = listOf(
        SourceControlIconPath(
            pathData = "m31.46 12.78-.04-.12-4.35-11.35A1.14 1.14 0 0 0 25.94.6c-.24 0-.47.1-.66.24-.19.15-.33.36-.39.6l-2.94 9h-11.9l-2.94-9A1.14 1.14 0 0 0 6.07.58a1.15 1.15 0 0 0-1.14.72L.58 12.68l-.05.11a8.1 8.1 0 0 0 2.68 9.34l.02.01.04.03 6.63 4.97 3.28 2.48 2 1.52a1.35 1.35 0 0 0 1.62 0l2-1.52 3.28-2.48 6.67-5h.02a8.09 8.09 0 0 0 2.7-9.36Z",
            fill = SourceControlIconPaint.Fixed(brandColor("#E24329")),
        ),
        SourceControlIconPath(
            pathData = "m31.46 12.78-.04-.12a14.75 14.75 0 0 0-5.86 2.64l-9.55 7.24 6.09 4.6 6.67-5h.02a8.09 8.09 0 0 0 2.67-9.36Z",
            fill = SourceControlIconPaint.Fixed(brandColor("#FC6D26")),
        ),
        SourceControlIconPath(
            pathData = "m9.9 27.14 3.28 2.48 2 1.52a1.35 1.35 0 0 0 1.62 0l2-1.52 3.28-2.48-6.1-4.6-6.07 4.6Z",
            fill = SourceControlIconPaint.Fixed(brandColor("#FCA326")),
        ),
        SourceControlIconPath(
            pathData = "M6.44 15.3a14.71 14.71 0 0 0-5.86-2.63l-.05.12a8.1 8.1 0 0 0 2.68 9.34l.02.01.04.03 6.63 4.97 6.1-4.6-9.56-7.24Z",
            fill = SourceControlIconPaint.Fixed(brandColor("#FC6D26")),
        ),
    ),
)

private val BITBUCKET_ICON = SourceControlIconArtwork(
    minX = 8.4f,
    minY = 14.39f,
    width = 2481.29f,
    height = 2231.21f,
    gradients = listOf(
        SourceControlIconGradient(
            id = "a",
            startX = 2552.14f,
            startY = 968.93f,
            endX = 1320.00f,
            endY = 1930.53f,
            stops = listOf(
                SourceControlIconStop(0.18f, brandColor("#0052CC")),
                SourceControlIconStop(1f, brandColor("#2684FF")),
            ),
        ),
    ),
    paths = listOf(
        SourceControlIconPath(
            pathData = "M88.92,14.4C45.02,13.83,8.97,48.96,8.41,92.86c-0.06,4.61,0.28,9.22,1.02,13.77l337.48,2048.72 c8.68,51.75,53.26,89.8,105.74,90.24h1619.03c39.38,0.5,73.19-27.9,79.49-66.78l337.49-2071.78c7.03-43.34-22.41-84.17-65.75-91.2 c-4.55-0.74-9.15-1.08-13.76-1.02L88.92,14.4z M1509.99,1495.09H993.24l-139.92-731h781.89L1509.99,1495.09z",
            fill = SourceControlIconPaint.Fixed(brandColor("#2684FF")),
        ),
        SourceControlIconPath(
            pathData = "M2379.27,763.06h-745.5l-125.12,730.42H992.31l-609.67,723.67c19.32,16.71,43.96,26,69.5,26.21h1618.13 c39.35,0.51,73.14-27.88,79.44-66.72L2379.27,763.06z",
            fill = SourceControlIconPaint.GradientRef("a"),
        ),
    ),
)

private val FORGEJO_ICON = SourceControlIconArtwork(
    minX = -6f,
    minY = -6f,
    width = 212f,
    height = 212f,
    paths = listOf(
        SourceControlIconPath("M58 168 v-98 a50 50 0 0 1 50-50 h20", stroke = brandColor("#FF6600"), strokeWidth = 25f),
        SourceControlIconPath("M58 168 v-30 a50 50 0 0 1 50-50 h20", stroke = brandColor("#D40000"), strokeWidth = 25f),
        SourceControlIconPath("M124 20 a18 18 0 1 0 36 0 a18 18 0 1 0 -36 0z", stroke = brandColor("#FF6600"), strokeWidth = 15f),
        SourceControlIconPath("M124 88 a18 18 0 1 0 36 0 a18 18 0 1 0 -36 0z", stroke = brandColor("#D40000"), strokeWidth = 15f),
        SourceControlIconPath("M40 180 a18 18 0 1 0 36 0 a18 18 0 1 0 -36 0z", stroke = brandColor("#D40000"), strokeWidth = 15f),
    ),
)

private val GITCAFE_ICON = SourceControlIconArtwork(
    minX = 0f,
    minY = 0f,
    width = 64f,
    height = 64f,
    paths = listOf(
        SourceControlIconPath("M4.8 4.8h54.4v54.4H4.8z", fill = SourceControlIconPaint.Fixed(brandColor("#A78BFA"))),
    ),
)

private val AZURE_DEVOPS_ICON = SourceControlIconArtwork(
    minX = 0f,
    minY = 0f,
    width = 512f,
    height = 512f,
    gradients = listOf(
        SourceControlIconGradient(
            id = "a",
            startX = 58.027f,
            startY = 157.332f,
            endX = 58.027f,
            endY = 413.332f,
            stops = listOf(
                SourceControlIconStop(0f, brandColor("#163697")),
                SourceControlIconStop(0.518f, brandColor("#2764E7")),
                SourceControlIconStop(0.879f, brandColor("#367AF2")),
            ),
        ),
        SourceControlIconGradient(
            id = "c",
            startX = 389.98f,
            startY = 456.065f,
            endX = 107.314f,
            endY = 320.065f,
            stops = listOf(
                SourceControlIconStop(0f, brandColor("#163697")),
                SourceControlIconStop(0.626f, brandColor("#2764E7")),
                SourceControlIconStop(0.926f, brandColor("#367AF2")),
            ),
        ),
        SourceControlIconGradient(
            id = "e",
            startX = 442.24f,
            startY = 459.231f,
            endX = 442.24f,
            endY = 94.62f,
            stops = listOf(
                SourceControlIconStop(0.043f, brandColor("#2052CB")),
                SourceControlIconStop(0.489f, brandColor("#367AF2")),
                SourceControlIconStop(0.943f, brandColor("#16BBDA")),
            ),
        ),
        SourceControlIconGradient(
            id = "h",
            startX = 99.399f,
            startY = 234.74f,
            endX = 352.75f,
            endY = 15.324f,
            stops = listOf(
                SourceControlIconStop(0.005f, brandColor("#367AF2")),
                SourceControlIconStop(0.507f, brandColor("#0FAFFF")),
                SourceControlIconStop(1f, brandColor("#26CFE8")),
            ),
        ),
    ),
    paths = listOf(
        SourceControlIconPath(
            pathData = "M116.1 73.4c-5.8 5.8-13.7 13.8-13.7 22.6v216.4c0 8.9-3.3 17.3-9 23.4s-13.3 9.2-21.1 8.5l-42.7-3.1c-7.9-.5-15-3.9-20.3-9.3-5.7-5.7-9.3-13.7-9.3-22.6V202.7c0-8.9 3.6-16.9 9.4-22.6l2-1.9z",
            fill = SourceControlIconPaint.GradientRef("a"),
        ),
        SourceControlIconPath(
            pathData = "m500.5 366-128 106.7c-5.5 4.6-12.7 7.4-20.5 7.4q-2.4 0-4.8-.3l-112.5-16.9v27.8c0 11.7-9.6 21.3-21.3 21.3-7.3 0-13.5-3.6-17.5-9.1l-36.2-51.4-5.4-7.6-36.6-51.9-7-10c-2.6-3.5-3.9-7.8-3.9-12.3 0-6 2.5-11.6 6.8-15.7 3.8-3.7 9.1-5.8 14.5-5.8.4 0 1 .1 1.5.1l105.2 7.5L384 366.5l93.7 6.7c.7.1 1.6.1 2.3.1 7.8 0 14.9-2.7 20.5-7.3",
            fill = SourceControlIconPaint.GradientRef("c"),
        ),
        SourceControlIconPath(
            pathData = "M512 170.7v170.7c0 9.9-4.5 18.8-11.5 24.6l-128 106.7c7-5.9 11.5-14.7 11.5-24.6V175.3c0-16.7 13-30.7 29.8-31.9l63.9-4.6c.7-.1 1.6-.1 2.3-.1 7.8 0 14.9 2.8 20.5 7.4 7 5.8 11.5 14.6 11.5 24.6",
            fill = SourceControlIconPaint.GradientRef("e"),
        ),
        SourceControlIconPath(
            pathData = "M384 125.5c0 11.2-8.6 20.5-19.8 21.3-.5 0-1.1.1-1.6.1l-127.9 9.2-132.3 9.1-72.7 5.5c-6.9.4-13.2 3.1-18.2 7.4L116.1 73.4c4.7-4.7 10.9-8 17.8-9.1l100.8-15.1V21.3C234.7 9.6 244.3 0 256 0c5.8 0 11.1 2.3 14.9 6.1l33.4 32.6 16.9 16.5 40.3 39.3 16.1 15.8c4.1 3.9 6.4 9.4 6.4 15.2",
            fill = SourceControlIconPaint.GradientRef("h"),
        ),
    ),
)

private val CURSOR_ORIGIN_ICON = SourceControlIconArtwork(
    minX = 0f,
    minY = 0f,
    width = 466.73f,
    height = 532.09f,
    paths = listOf(
        SourceControlIconPath(
            pathData = "M457.43,125.94L244.42,2.96c-6.84-3.95-15.28-3.95-22.12,0L9.3,125.94c-5.75,3.32-9.3,9.46-9.3,16.11v247.99c0,6.65,3.55,12.79,9.3,16.11l213.01,122.98c6.84,3.95,15.28,3.95,22.12,0l213.01-122.98c5.75-3.32,9.3-9.46,9.3-16.11v-247.99c0-6.65-3.55-12.79-9.3-16.11h-.01ZM444.05,151.99l-205.63,356.16c-1.39,2.4-5.06,1.42-5.06-1.36v-233.21c0-4.66-2.49-8.97-6.53-11.31L24.87,145.67c-2.4-1.39-1.42-5.06,1.36-5.06h411.26c5.84,0,9.49,6.33,6.57,11.39h-.01Z",
            fill = SourceControlIconPaint.CurrentColor,
        ),
    ),
)

fun sourceControlIconArtwork(kind: String): SourceControlIconArtwork? = when (kind) {
    "github" -> GITHUB_ICON
    "gitlab" -> GITLAB_ICON
    "bitbucket" -> BITBUCKET_ICON
    "forgejo" -> FORGEJO_ICON
    "gitcafe" -> GITCAFE_ICON
    "azure-devops" -> AZURE_DEVOPS_ICON
    "cursor-origin" -> CURSOR_ORIGIN_ICON
    else -> null
}

/**
 * Draws a host's mark from its vector artwork; `CurrentColor` follows [tint].
 * RN truth: apps/mobile/src/features/projects/SourceControlIcon.tsx:9-76.
 */
@Composable
fun SourceControlIcon(
    kind: String,
    modifier: Modifier = Modifier,
    size: Dp = 24.dp,
    tint: Color = GoatTheme.colors.foreground,
) {
    val artwork = sourceControlIconArtwork(kind) ?: return
    val parsedPaths = remember(artwork) {
        artwork.paths.map { spec ->
            val path = Path()
            runCatching {
                PathParser().parsePathString(spec.pathData).toPath(path)
            }
            path.fillType = if (spec.evenOdd) PathFillType.EvenOdd else PathFillType.NonZero
            spec to path
        }
    }
    val gradientsById = remember(artwork) {
        artwork.gradients.associateBy { it.id }
    }
    Canvas(modifier = modifier.size(size)) {
        val scale = minOf(this.size.width / artwork.width, this.size.height / artwork.height)
        val dx = (this.size.width - artwork.width * scale) / 2f - artwork.minX * scale
        val dy = (this.size.height - artwork.height * scale) / 2f - artwork.minY * scale
        withTransform({
            translate(left = dx, top = dy)
            scale(scaleX = scale, scaleY = scale, pivot = Offset.Zero)
        }) {
            parsedPaths.forEach { (spec, path) ->
                when (val paint = spec.fill) {
                    SourceControlIconPaint.CurrentColor -> drawPath(
                        path = path,
                        brush = SolidColor(tint),
                        alpha = spec.fillAlpha,
                    )
                    is SourceControlIconPaint.Fixed -> drawPath(
                        path = path,
                        brush = SolidColor(paint.color),
                        alpha = spec.fillAlpha,
                    )
                    is SourceControlIconPaint.GradientRef -> {
                        val gradient = gradientsById[paint.id]
                        if (gradient != null) {
                            val brush = Brush.linearGradient(
                                colorStops = gradient.stops.map { it.offset to it.color }.toTypedArray(),
                                start = Offset(gradient.startX, gradient.startY),
                                end = Offset(gradient.endX, gradient.endY),
                            )
                            drawPath(path = path, brush = brush, alpha = spec.fillAlpha)
                        }
                    }
                    null -> Unit
                }
                if (spec.stroke != null && spec.strokeWidth > 0f) {
                    drawPath(
                        path = path,
                        color = spec.stroke,
                        style = Stroke(width = spec.strokeWidth),
                    )
                }
            }
        }
    }
}
