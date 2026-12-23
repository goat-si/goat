package si.goat.mobile.features.pairing.flow

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt
import kotlinx.coroutines.delay
import si.goat.mobile.designsystem.components.rememberSystemReduceMotionEnabled
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.face.BotFaceCues
import si.goat.mobile.features.bots.face.BotFacePlace
import si.goat.mobile.features.bots.face.BotFaceState
import si.goat.mobile.features.bots.tab.BotDrawnFace
import si.goat.mobile.features.pairing.pairing.PenPairingView

private val FaceSize = 96.dp

/** The space above the first part of the page (PairingRouteScreen). */
private val PageTop = 8.dp

/** With [PageTop], more than the 15 percent of its size that the face jumps above its box. */
private val RoomForJumps = 8.dp
private val FaceTitleGap = 12.dp

/** The space between the parts of the page (PairingRouteScreen). */
private val PageGap = 26.dp

private const val ASLEEP_MS = 800L
private const val JOY_MS = 4_000L
private const val LOOK_MS = 3_600_000L

/**
 * Whether the face fits. The ways to connect (sign in, scan, paste) stay on screen without scrolling, or the face is left
 * out. Decided once for a screen and text size, from the page at rest: pairing and the keyboard do not take the face away.
 */
@Stable
internal class FirstConnectionRoom(private val heroHeight: Int, private val bottomInset: Int) {
    var pageHeight by mutableIntStateOf(0)
    private var controlsEnd by mutableIntStateOf(0)
    private var fits: Boolean? = null

    fun controlsEnd(controls: LayoutCoordinates) {
        // Its place in the page, however far the page is scrolled.
        val page = generateSequence(controls.parentLayoutCoordinates) { it.parentLayoutCoordinates }.drop(1).first()
        controlsEnd = page.localPositionOf(controls, Offset.Zero).y.roundToInt() + controls.size.height
    }

    fun hasFace(isFirstConnection: Boolean): Boolean {
        if (!isFirstConnection) return false
        fits?.let { return it }
        if (pageHeight == 0 || controlsEnd == 0) return false
        return (controlsEnd + heroHeight <= pageHeight - bottomInset).also { fits = it }
    }
}

@Composable
internal fun rememberFirstConnectionRoom(): FirstConnectionRoom {
    val density = LocalDensity.current
    val screen = LocalConfiguration.current
    val bottomInset = WindowInsets.navigationBars.getBottom(density)
    return remember(density, screen.screenHeightDp, screen.screenWidthDp, bottomInset) {
        val hero = with(density) { (PageTop + RoomForJumps + FaceSize + FaceTitleGap + PageGap).toPx() + PairingText.title.lineHeight.toPx() }
        FirstConnectionRoom(hero.roundToInt(), bottomInset)
    }
}

/** The face above the title of the page. */
@Composable
internal fun FirstConnectionHero(state: PairingRouteUiState, isUsingPage: Boolean) {
    Column(Modifier.fillMaxWidth().padding(top = RoomForJumps), horizontalAlignment = Alignment.CenterHorizontally) {
        FirstConnectionFace(state, isUsingPage, Modifier.testTag("first-connection-face"))
        Text(
            state.copy.title,
            Modifier.padding(top = FaceTitleGap).semantics { heading() },
            style = PairingText.title,
            color = GoatTheme.colors.foreground,
            textAlign = TextAlign.Center,
        )
    }
}

/** The phone talks to the computer now. While both show the code, the person compares it and the face looks on. */
internal val PairingRouteUiState.isReachingComputer: Boolean
    get() = isSubmitting || penView is PenPairingView.Dialling || penView == PenPairingView.Requesting || penView is PenPairingView.Checking

/** Pairing has begun, so nobody finds the face asleep, however early the first step comes. */
internal val PairingRouteUiState.hasBegunPairing: Boolean get() = isSubmitting || penView != null

/** While both show the code, the face is awake and looks at the field for it (section 3.6). */
internal fun PairingRouteUiState.greeting(isAwake: Boolean, hasCelebrated: Boolean): BotFaceState = when {
    isReachingComputer -> BotFaceState.CONNECTING
    penView is PenPairingView.Paired && !hasCelebrated -> BotFaceState.FINISHED
    !isAwake && !hasBegunPairing -> BotFaceState.SLEEPING
    else -> BotFaceState.IDLE
}

/**
 * GOAT greets the person who connects a first computer (docs/design/2026-12-23-bot-face-3d-prd.md section 3.6). It wakes
 * up once, looks down at what the person uses, waits while the phone connects, and hops and spins when that worked.
 */
@Composable
private fun FirstConnectionFace(state: PairingRouteUiState, isUsingPage: Boolean, modifier: Modifier) {
    val reduceMotion = rememberSystemReduceMotionEnabled()
    var isAwake by rememberSaveable { mutableStateOf(reduceMotion) }
    LaunchedEffect(state.hasBegunPairing) {
        if (!isAwake && !state.hasBegunPairing) delay(ASLEEP_MS)
        isAwake = true
    }
    val isPaired = state.penView is PenPairingView.Paired
    var hasCelebrated by rememberSaveable(isPaired) { mutableStateOf(false) }
    LaunchedEffect(isPaired) {
        if (!isPaired || hasCelebrated) return@LaunchedEffect
        delay(JOY_MS)
        hasCelebrated = true
    }
    val shown = state.greeting(isAwake, hasCelebrated)
    val cues = remember { BotFaceCues() }
    val looksDown = isUsingPage || state.penView is PenPairingView.Code
    LaunchedEffect(looksDown, shown) {
        // A hold of 0 ends the look. The connecting and the happy face look at the person again.
        if (shown != BotFaceState.SLEEPING) cues.lookAt(0f, -1f, if (looksDown && shown == BotFaceState.IDLE) LOOK_MS else 0L)
    }
    BotDrawnFace("goat", accent = null, FaceSize, seed = "goat", shown, BotFacePlace.HERO, modifier, cues = cues)
}
