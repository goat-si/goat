package si.goat.mobile.features.bots.tab

import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import si.goat.mobile.features.bots.BotAvatarChoice
import si.goat.mobile.features.bots.readableBotAccent
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.features.bots.botAvatarChoice
import si.goat.mobile.features.bots.botAvatarColor
import si.goat.mobile.features.bots.face.BotFaceInput
import si.goat.mobile.features.bots.face.BotFacePlace
import si.goat.mobile.features.media.studio.CachedDecodedMedia
import si.goat.mobile.features.media.studio.UnifiedMediaCache
import si.goat.mobile.features.media.studio.botAvatarBitmapCacheKey
import si.goat.mobile.features.media.studio.decodeBoundedMediaBitmap
import si.goat.mobile.features.media.studio.defaultMediaIoDispatcher
import si.goat.mobile.features.media.studio.safeBitmapByteCount
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * RN features/goat-bot/MobileBotRosterNativeView.tsx:128-181 + Build 5 parity:
 * - Checks in-memory LruCache and disk cache (`UnifiedMediaCache`) for instant cold-start render.
 * - Persists downloaded avatar bytes to disk cache so offline cold starts keep custom photos.
 * - Replaces the permanent `"!"` error latch with a retryable load and graceful face/shape fallback.
 */
@Composable
internal fun BotRosterAvatar(
    bot: BotRosterEntry,
    size: Dp,
    needsYou: Boolean,
    working: Boolean,
    client: GoatBotRosterClient? = null,
    environmentId: String? = null,
    place: BotFacePlace = BotFacePlace.LIST,
) {
    val context = LocalContext.current
    val targetPx = with(LocalDensity.current) { size.roundToPx().coerceIn(64, 256) }
    val diskCacheKey = remember(environmentId, bot.avatarImageUrl) {
        val url = bot.avatarImageUrl?.takeIf { it.isNotBlank() }
        if (environmentId != null && url != null) {
            UnifiedMediaCache.initCacheDir(context.applicationContext.cacheDir)
            "bot-avatar-disk:$environmentId:$url"
        } else {
            null
        }
    }
    val avatarCacheKey = remember(client, environmentId, bot.avatarImageUrl, targetPx) {
        val url = bot.avatarImageUrl?.takeIf { it.isNotBlank() }
        if (client != null && environmentId != null && url != null) {
            UnifiedMediaCache.initCacheDir(context.applicationContext.cacheDir)
            "${System.identityHashCode(client)}:${botAvatarBitmapCacheKey(environmentId, url, targetPx)}"
        } else {
            null
        }
    }
    val cachedOnMount = remember(avatarCacheKey) {
        (avatarCacheKey?.let { UnifiedMediaCache.getMemory(it) } as? CachedDecodedMedia.Raster)?.imageBitmap
    }
    var retryAttempt by remember(avatarCacheKey) { mutableIntStateOf(0) }

    val photo by produceState<ImageBitmap?>(
        initialValue = cachedOnMount,
        key1 = avatarCacheKey,
        key2 = retryAttempt,
    ) {
        // The state outlives a change of picture, so the one before must go first: the bot may have none now.
        value = cachedOnMount
        if (cachedOnMount != null) return@produceState
        val url = bot.avatarImageUrl?.takeIf { it.isNotBlank() } ?: return@produceState
        val env = environmentId ?: return@produceState
        val key = avatarCacheKey ?: return@produceState

        // 1. Try disk cache first for immediate offline cold-start fallback.
        val fromDisk = withContext(defaultMediaIoDispatcher()) {
            diskCacheKey?.let { dKey ->
                runCatching {
                    val file = UnifiedMediaCache.getDisk(dKey)?.file ?: return@runCatching null
                    val bytes = file.readBytes()
                    if (bytes.isEmpty()) null else decodeAvatarBitmap(bytes, targetPx)
                }.getOrNull()
            }
        }
        if (fromDisk != null) {
            UnifiedMediaCache.putMemory(
                key,
                CachedDecodedMedia.Raster(
                    bitmap = null,
                    imageBitmap = fromDisk.image,
                    byteCount = fromDisk.byteCount,
                    mimeType = "image/png",
                ),
            )
            value = fromDisk.image
            return@produceState
        }

        // 2. Fetch over Pen HTTP (with bounded automatic retry on transient failure instead of latching "!").
        val activeClient = client ?: return@produceState
        val fetched = withContext(defaultMediaIoDispatcher()) {
            try {
                val bytes = activeClient.botAvatarImage(env, url)
                val img = decodeAvatarBitmap(bytes, targetPx) ?: return@withContext null
                diskCacheKey?.let { dKey ->
                    runCatching { UnifiedMediaCache.putDiskBytes(dKey, bytes, mimeType = "image/png", name = "avatar") }
                }
                UnifiedMediaCache.putMemory(
                    key,
                    CachedDecodedMedia.Raster(
                        bitmap = null,
                        imageBitmap = img.image,
                        byteCount = img.byteCount,
                        mimeType = "image/png",
                    ),
                )
                img.image
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                null
            }
        }
        if (fetched != null) {
            value = fetched
        } else if (retryAttempt < MAX_AVATAR_RETRIES) {
            delay(AVATAR_RETRY_BACKOFF_MS * (retryAttempt + 1))
            retryAttempt += 1
        }
    }

    if (photo != null) {
        Box(Modifier.size(size), contentAlignment = Alignment.Center) {
            Image(
                bitmap = photo!!,
                contentDescription = null,
                modifier = Modifier
                    .size(size)
                    .clip(
                        when (bot.avatarCrop) {
                            "square" -> RoundedCornerShape(maxOf(2.dp, size * .08f))
                            "rounded" -> RoundedCornerShape(maxOf(4.dp, size * .24f))
                            else -> CircleShape
                        },
                    )
                    .testTag("bot-avatar-image"),
                contentScale = ContentScale.Crop,
            )
            if (needsYou) {
                val dot = if (size.value >= 66) 12.dp else 10.dp
                Box(
                    Modifier
                        .align(Alignment.TopEnd)
                        .offset(x = 2.dp, y = (-2).dp)
                        .size(dot)
                        .clip(CircleShape)
                        .background(GoatTheme.colors.screen),
                    contentAlignment = Alignment.Center,
                ) {
                    Box(Modifier.size(dot - 4.dp).clip(CircleShape).background(GoatTheme.colors.attention))
                }
            }
        }
        return
    }

    // Graceful bot shape / initial fallback (never permanent "!" latch).
    val colors = GoatTheme.colors
    val accent = botAvatarColor(bot)?.let { readableBotAccent(Color(it), colors) }
    when (val avatar = botAvatarChoice(bot)) {
        is BotAvatarChoice.Shape -> BotDrawnFace(
            avatar.value, accent, size, seed = bot.id,
            // It only stands in for the bot's photo, so it does not start to move.
            place = if (bot.avatarImageUrl.isNullOrBlank()) place else BotFacePlace.STILL,
            input = (bot.face ?: BotFaceInput()).with(needsYou, working),
        )
        is BotAvatarChoice.Picture -> Box(Modifier.size(size), contentAlignment = Alignment.Center) {
            Box(
                Modifier
                    .size(size)
                    .clip(CircleShape)
                    .background(accent ?: colors.groupedCard),
                contentAlignment = Alignment.Center,
            ) {
                val glyphs = avatar.value.codePointCount(0, avatar.value.length).coerceAtLeast(1)
                Text(
                    avatar.value,
                    color = accent?.let { if (it.luminance() >= .179f) Color.Black else Color.White } ?: colors.foreground,
                    fontSize = (size.value * minOf(.5f, .72f / glyphs)).sp,
                    maxLines = 1,
                )
            }
            if (needsYou) {
                val dot = if (size.value >= 66) 12.dp else 10.dp
                Box(
                    Modifier
                        .align(Alignment.TopEnd)
                        .offset(x = 2.dp, y = (-2).dp)
                        .size(dot)
                        .clip(CircleShape)
                        .background(colors.screen),
                    contentAlignment = Alignment.Center,
                ) {
                    Box(Modifier.size(dot - 4.dp).clip(CircleShape).background(colors.attention))
                }
            }
        }
    }
}

private fun decodeAvatarBitmap(
    bytes: ByteArray,
    targetPx: Int,
): si.goat.mobile.features.media.studio.CachedMediaBitmap? =
    decodeBoundedMediaBitmap(bytes, targetWidthPx = targetPx)
        ?: BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.let { bmp ->
            si.goat.mobile.features.media.studio.CachedMediaBitmap(
                image = bmp.asImageBitmap(),
                byteCount = safeBitmapByteCount(bmp),
            )
        }

private const val MAX_AVATAR_RETRIES = 2
private const val AVATAR_RETRY_BACKOFF_MS = 2_000L
