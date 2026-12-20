package si.goat.mobile.ui.features.bots

import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import si.goat.mobile.R
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.core.GoatBotRosterClient
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.draw.clip
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.core.BotAvatarChoice
import si.goat.mobile.core.BotRosterEntry
import si.goat.mobile.core.botAvatarChoice
import si.goat.mobile.core.botAvatarColor
import si.goat.mobile.ui.theme.GoatTheme

/** RN features/goat-bot/MobileBotRosterNativeView.tsx:128-181. */
@Composable
internal fun BotRosterAvatar(bot: BotRosterEntry, size: Dp, needsYou: Boolean, working: Boolean,
    client: GoatBotRosterClient? = null, environmentId: String? = null) {
    val loaded by produceState<Result<android.graphics.Bitmap>?>(null, client, environmentId, bot.avatarImageUrl) {
        value = null
        val url = bot.avatarImageUrl
        if (client != null && environmentId != null && url != null) {
            value = withContext(Dispatchers.IO) {
                try {
                    val bytes = client.botAvatarImage(environmentId, url)
                    Result.success(requireNotNull(BitmapFactory.decodeByteArray(bytes, 0, bytes.size)))
                } catch (cancelled: CancellationException) { throw cancelled }
                catch (error: Exception) { Result.failure(error) }
            }
        }
    }
    val photo = loaded?.getOrNull()
    if (loaded?.isFailure == true) {
        val description = stringResource(R.string.bot_profile_image_unavailable)
        Box(Modifier.size(size).clip(CircleShape).background(GoatTheme.colors.groupedCard)
            .semantics { contentDescription = description }, contentAlignment = Alignment.Center) {
            Text("!", color = GoatTheme.colors.foreground)
        }
        return
    }
    if (photo != null) {
        Box(Modifier.size(size), contentAlignment = Alignment.Center) {
            Image(bitmap = requireNotNull(photo).asImageBitmap(), contentDescription = null,
                modifier = Modifier.size(size).clip(when (bot.avatarCrop) { "square" -> RoundedCornerShape(maxOf(2.dp, size * .08f)); "rounded" -> RoundedCornerShape(maxOf(4.dp, size * .24f)); else -> CircleShape }).testTag("bot-avatar-image"), contentScale = ContentScale.Crop)
            if (needsYou) {
                val dot = if (size.value >= 66) 12.dp else 10.dp
                Box(Modifier.align(Alignment.TopEnd).offset(x = 2.dp, y = (-2).dp).size(dot).clip(CircleShape).background(GoatTheme.colors.screen), contentAlignment = Alignment.Center) {
                    Box(Modifier.size(dot - 4.dp).clip(CircleShape).background(GoatTheme.colors.attention))
                }
            }
        }
        return
    }
    val colors = GoatTheme.colors
    val accent = botAvatarColor(bot)?.let { Color(it) }
    when (val avatar = botAvatarChoice(bot)) {
        is BotAvatarChoice.Shape -> BotAvatar(botAvatarArt(avatar.value, accent ?: colors.foreground, colors.screen, needsYou, working), size, needsYou)
        is BotAvatarChoice.Picture -> Box(Modifier.size(size), contentAlignment = Alignment.Center) {
            Box(Modifier.size(size).clip(CircleShape).background(accent ?: colors.groupedCard), contentAlignment = Alignment.Center) {
                val glyphs = avatar.value.codePointCount(0, avatar.value.length).coerceAtLeast(1)
                Text(avatar.value, color = accent?.let { if (it.luminance() >= .179f) Color.Black else Color.White } ?: colors.foreground, fontSize = (size.value * minOf(.5f, .72f / glyphs)).sp, maxLines = 1)
            }
            if (needsYou) {
                val dot = if (size.value >= 66) 12.dp else 10.dp
                Box(Modifier.align(Alignment.TopEnd).offset(x = 2.dp, y = (-2).dp).size(dot).clip(CircleShape).background(colors.screen), contentAlignment = Alignment.Center) {
                    Box(Modifier.size(dot - 4.dp).clip(CircleShape).background(colors.attention))
                }
            }
        }
    }
}
