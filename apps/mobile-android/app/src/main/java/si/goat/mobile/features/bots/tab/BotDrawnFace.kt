package si.goat.mobile.features.bots.tab

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.Dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.face.BotFace
import si.goat.mobile.features.bots.face.BotFaceCues
import si.goat.mobile.features.bots.face.BotFaceInput
import si.goat.mobile.features.bots.face.BotFaceLibrary
import si.goat.mobile.features.bots.face.BotFaceLook
import si.goat.mobile.features.bots.face.BotFacePaint
import si.goat.mobile.features.bots.face.BotFacePlace
import si.goat.mobile.features.bots.face.BotFaceShell
import si.goat.mobile.features.bots.face.BotFaceState
import si.goat.mobile.features.bots.face.ThreadFaceFacts
import si.goat.mobile.features.bots.face.rememberBotFaceState

/**
 * GOAT's face or one of the 16 shapes in the state [input] asks for. Without [accent] it has the app's own colours.
 * [seed] is the bot id, so two bots do not move together.
 */
@Composable
internal fun BotDrawnFace(
    shape: String,
    accent: Color?,
    size: Dp,
    seed: String,
    place: BotFacePlace,
    modifier: Modifier = Modifier,
    input: BotFaceInput = BotFaceInput(),
    cues: BotFaceCues? = null,
) = BotDrawnFace(
    shape, accent, size, seed, rememberBotFaceState(input), if (input.away) BotFacePlace.STILL else place,
    modifier, input.workingSinceMs, cues, input.failedAtMs,
)

/** A face in a state the screen chooses. */
@Composable
internal fun BotDrawnFace(
    shape: String,
    accent: Color?,
    size: Dp,
    seed: String,
    state: BotFaceState,
    place: BotFacePlace,
    modifier: Modifier = Modifier,
    sinceMs: Long? = null,
    cues: BotFaceCues? = null,
    failedAtMs: Long? = null,
) {
    val colors = GoatTheme.colors
    val needsYou = state == BotFaceState.WAITING
    if (!BotFaceLibrary.isLinked) {
        val art = botAvatarArt(shape, accent ?: colors.foreground, colors.screen, needsYou, state == BotFaceState.WORKING)
        BotAvatar(art, size, needsYou, modifier)
        return
    }
    val look = remember(shape, accent, colors) { BotFaceLook(shape, accent, colors.foreground, colors.screen, colors.isDark) }
    BotFace(look, seed, state, size, place, modifier, sinceMs, cues, failedAtMs) { head ->
        if (!needsYou) return@BotFace
        val unit = this.size.width / BotFacePaint.BOX
        needsYouDot(size, colors.attention, colors.screen, Offset((head.right - BotFacePaint.BOX_START) * unit, (head.top - BotFacePaint.BOX_START) * unit))
    }
}

/** What the roster row says about the bot wins over a card that is a moment behind it. */
internal fun BotFaceInput.with(needsYou: Boolean, working: Boolean): BotFaceInput {
    val asks = if (needsYou) copy(waitingCount = waitingCount.coerceAtLeast(1)) else this
    val hasRun = shell?.runStatus != null || (tasks?.active ?: 0) > 0
    if (!working || hasRun) return asks
    return asks.copy(shell = (shell ?: BotFaceShell(ThreadFaceFacts.RUNNING)).copy(runStatus = ThreadFaceFacts.RUNNING))
}
