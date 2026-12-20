package si.goat.mobile.features.media.studio

import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.outlined.Photo
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import kotlin.math.max
import kotlin.math.roundToInt
import si.goat.mobile.R
import si.goat.mobile.core.media.MediaKind
import si.goat.mobile.core.media.MediaLibraryItem
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * Tile, pending job card, skeleton grid, and empty views for Media (`MobileMediaTile.tsx` &
 * `MobileMediaStudioScreen.tsx`).
 */
@Composable
internal fun MediaMasonryTile(
    item: MediaLibraryItem,
    loadBitmap: suspend (String) -> ImageBitmap?,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val aspect = remember(item.aspectRatio, item.width, item.height) {
        mediaAspect(item.aspectRatio, item.width, item.height)
    }
    val thumbPath = if (item.kind == MediaKind.IMAGE) item.thumbUrl ?: item.url else null
    var bitmap by remember(item.id, thumbPath) { mutableStateOf<ImageBitmap?>(null) }

    LaunchedEffect(item.id, thumbPath) {
        if (!thumbPath.isNullOrBlank()) {
            bitmap = loadBitmap(thumbPath)
        }
    }

    val fallbackTitle = stringResource(R.string.a8_media_title)

    Box(
        modifier = Modifier
            .fillMaxWidth()
            .aspectRatio(aspect)
            .clip(RoundedCornerShape(12.dp))
            .background(colors.groupedCard)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { contentDescription = item.prompt.ifBlank { fallbackTitle } },
    ) {
        val loaded = bitmap
        if (loaded != null && thumbPath != null) {
            Image(
                bitmap = loaded,
                contentDescription = null,
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize(),
            )
        }
        if (item.kind == MediaKind.VIDEO) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(colors.groupedCard.copy(alpha = 0.92f)),
                contentAlignment = Alignment.Center,
            ) {
                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.PlayArrow,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(30.dp),
                    )
                    item.durationMs?.let { duration ->
                        Surface(shape = CircleShape, color = colors.card) {
                            Text(
                                text = stringResource(R.string.a8_media_seconds, (duration / 1000.0).roundToInt()),
                                style = MaterialTheme.typography.labelSmall,
                                color = colors.foreground,
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                            )
                        }
                    }
                }
            }
        }
        if (item.saved) {
            Box(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .padding(8.dp)
                    .clip(CircleShape)
                    .background(colors.card)
                    .padding(4.dp),
            ) {
                Icon(
                    imageVector = Icons.Filled.Star,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(14.dp),
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun MediaLibraryEmptyView(
    isFiltered: Boolean,
    onShowAll: () -> Unit,
    onSelectStarter: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val iconSurface = if (colors.isDark) colors.groupedCard else colors.screen
    val chipSurface = if (colors.isDark) colors.groupedCard else colors.card
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 48.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Box(
            modifier = Modifier
                .size(48.dp)
                .clip(RoundedCornerShape(14.dp))
                .background(iconSurface)
                .border(1.dp, colors.border, RoundedCornerShape(14.dp)),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = Icons.Outlined.Photo,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(24.dp),
            )
        }
        Text(
            text = stringResource(if (isFiltered) R.string.a8_media_empty_filtered_title else R.string.a8_media_empty_title),
            style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
            color = colors.foreground,
        )
        Text(
            text = stringResource(
                if (isFiltered) R.string.a8_media_empty_filtered_message else R.string.a8_media_empty_message,
            ),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
            textAlign = TextAlign.Center,
        )
        Spacer(Modifier.height(4.dp))
        if (isFiltered) {
            Surface(
                shape = CircleShape,
                color = chipSurface,
                border = BorderStroke(1.dp, colors.border),
                modifier = Modifier
                    .clip(CircleShape)
                    .clickable(role = Role.Button, onClick = onShowAll),
            ) {
                Text(
                    text = stringResource(R.string.a8_media_show_all),
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foreground,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
                )
            }
        } else {
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                listOf(
                    stringResource(R.string.a8_media_starter_landscape),
                    stringResource(R.string.a8_media_starter_sculpture),
                    stringResource(R.string.a8_media_starter_night_city),
                ).forEach { prompt ->
                    Surface(
                        shape = CircleShape,
                        color = chipSurface,
                        border = BorderStroke(1.dp, colors.border),
                        modifier = Modifier
                            .clip(CircleShape)
                            .clickable(role = Role.Button) { onSelectStarter(prompt) },
                    ) {
                        Text(
                            text = prompt,
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.foreground,
                            modifier = Modifier.padding(horizontal = 14.dp, vertical = 9.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun PendingJobTile(
    job: MediaPendingJob,
    nowMs: Long? = null,
    onCancel: () -> Unit,
    onRetry: () -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val running = job.status == MediaPendingStatus.RUNNING
    val aspect = remember(job.aspectRatio) { mediaAspect(job.aspectRatio) }
    val shimmerAlphaState = if (running) rememberShimmerAlphaState() else null
    val shimmerColor = colors.card

    Box(
        modifier = modifier
            .aspectRatio(aspect)
            .clip(RoundedCornerShape(12.dp))
            .background(colors.groupedCard)
            .border(1.dp, colors.border, RoundedCornerShape(12.dp)),
    ) {
        if (shimmerAlphaState != null) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .drawBehind {
                        drawRect(color = shimmerColor, alpha = shimmerAlphaState.value)
                    },
            )
        }
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(12.dp),
            verticalArrangement = Arrangement.SpaceBetween,
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = stringResource(
                        if (running) R.string.a8_media_generating else R.string.a8_media_generation_failed,
                    ),
                    style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                )
                if (running) {
                    val cancelLabel = stringResource(R.string.a8_media_cancel)
                    Box(
                        modifier = Modifier
                            .size(28.dp)
                            .clip(CircleShape)
                            .background(colors.card)
                            .clickable(role = Role.Button, onClick = onCancel)
                            .semantics { contentDescription = cancelLabel },
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.Filled.Close,
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(14.dp),
                        )
                    }
                }
            }
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (running) {
                    PendingElapsedLabel(startedAtMs = job.startedAtMs, overrideNowMs = nowMs)
                    Text(
                        text = job.prompt,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                } else {
                    val resolvedError = when (val err = job.error) {
                        is MediaText.Raw -> sanitizeMobileMediaError(
                            err.text,
                            MediaText.Res(R.string.a8_media_generation_failed),
                        ).resolve()
                        is MediaText.Res -> err.resolve()
                        null -> stringResource(R.string.a8_media_generation_failed)
                    }
                    Text(
                        text = resolvedError,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        PendingActionChip(stringResource(R.string.a8_media_retry), onRetry)
                        PendingActionChip(stringResource(R.string.a8_media_dismiss), onDismiss)
                    }
                }
            }
        }
    }
}

@Composable
private fun PendingElapsedLabel(startedAtMs: Long, overrideNowMs: Long?) {
    val colors = GoatTheme.colors
    val lifecycleOwner = LocalLifecycleOwner.current
    var liveNowMs by remember(startedAtMs) { mutableLongStateOf(overrideNowMs ?: System.currentTimeMillis()) }
    LaunchedEffect(startedAtMs, overrideNowMs, lifecycleOwner) {
        if (overrideNowMs != null) {
            liveNowMs = overrideNowMs
            return@LaunchedEffect
        }
        lifecycleOwner.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                liveNowMs = System.currentTimeMillis()
                delay(1_000L)
            }
        }
    }
    val elapsedSeconds = max(0L, ((overrideNowMs ?: liveNowMs) - startedAtMs) / 1000L)
    Text(
        text = stringResource(R.string.a8_media_seconds, elapsedSeconds.toInt()),
        style = MaterialTheme.typography.titleMedium,
        color = colors.foreground,
    )
}

@Composable
private fun PendingActionChip(label: String, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = colors.card,
        border = BorderStroke(1.dp, colors.border),
        modifier = Modifier
            .clip(RoundedCornerShape(8.dp))
            .clickable(role = Role.Button, onClick = onClick),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            color = colors.foreground,
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
        )
    }
}

@Composable
internal fun StudioSkeletonGrid() {
    val colors = GoatTheme.colors
    val shimmerAlphaState = rememberShimmerAlphaState()
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            SkeletonBox(192, colors.groupedCard, colors.card, shimmerAlphaState)
            SkeletonBox(144, colors.groupedCard, colors.card, shimmerAlphaState)
        }
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            SkeletonBox(144, colors.groupedCard, colors.card, shimmerAlphaState)
            SkeletonBox(192, colors.groupedCard, colors.card, shimmerAlphaState)
        }
    }
}

@Composable
private fun SkeletonBox(
    heightDp: Int,
    base: Color,
    shimmerColor: Color,
    shimmerAlphaState: State<Float>,
) {
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .height(heightDp.dp)
            .clip(RoundedCornerShape(12.dp))
            .background(base)
            .drawBehind {
                drawRect(color = shimmerColor, alpha = shimmerAlphaState.value)
            },
    )
}

/** Returns animated shimmer alpha as a [State] so callers read it strictly in draw phase (`drawBehind`). */
@Composable
private fun rememberShimmerAlphaState(): State<Float> {
    val transition = rememberInfiniteTransition(label = "media-shimmer")
    return transition.animateFloat(
        initialValue = MediaStudioMotion.SHIMMER_MIN_OPACITY,
        targetValue = MediaStudioMotion.SHIMMER_MAX_OPACITY,
        animationSpec = infiniteRepeatable(
            animation = tween(durationMillis = MediaStudioMotion.SHIMMER_HALF_CYCLE_MS),
            repeatMode = RepeatMode.Reverse,
        ),
        label = "shimmer-alpha",
    )
}
