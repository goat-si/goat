package si.goat.mobile.features.pairing.flow

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import si.goat.mobile.R
import si.goat.mobile.core.push.PhoneAlertQuestion
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.rememberSystemReduceMotionEnabled
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.face.BotFaceCues
import si.goat.mobile.features.bots.face.BotFacePlace
import si.goat.mobile.features.bots.face.BotFaceState
import si.goat.mobile.features.bots.tab.BotDrawnFace
import si.goat.mobile.features.demo.LocalDemoModeEntry
import si.goat.mobile.features.pairing.pairing.AccountSessionSnapshot
import si.goat.mobile.features.pairing.pairing.AccountSessionStatus
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.features.threads.openWebPage

/** The space above the first part of the page (PairingRouteScreen). */
private val PageTop = 8.dp

/** The space between the parts of the page (PairingRouteScreen). */
private val PageGap = 26.dp

/** The two sizes of the greeting, the larger one first. Both are hero sizes, so the face moves and answers touch. */
internal enum class GreetingSize(
    val face: Dp,
    /** With [PageTop], more than the 15 percent of its size that the face jumps above its box. */
    val roomForJumps: Dp,
    val titleGap: Dp,
    /** From the title to the next part of the page, at most [PageGap]. */
    val nextGap: Dp,
    /**
     * What stays visible below the scan card, so the page clearly goes on. It is part of the paste button for the smaller
     * face and all of it for the larger one. With these, common phones are 5 dp or more from the next size, whatever their
     * system bars.
     */
    val visibleBelowCard: Dp,
) {
    LARGE(face = 96.dp, roomForJumps = 8.dp, titleGap = 12.dp, nextGap = PageGap, visibleBelowCard = 52.dp),
    COMPACT(face = 72.dp, roomForJumps = 4.dp, titleGap = 4.dp, nextGap = 12.dp, visibleBelowCard = 24.dp),
}

/** Above this the page is for reading, and the face is left out. */
private const val MAX_FONT_SCALE = 1.3f

private const val ASLEEP_MS = 800L
private const val JOY_MS = 4_000L
private const val LOOK_MS = 3_600_000L

/** Where the parts of the page are that decide how large the face can be. */
@Stable
internal class FirstConnectionRoom {
    var page: LayoutCoordinates? = null

    /** The scrolled content of the page. */
    var content: LayoutCoordinates? = null
    var scanCard: LayoutCoordinates? = null

    /** Null without a face. */
    var greeting by mutableStateOf<GreetingSize?>(null)
        private set

    /** What [greeting] was chosen for. */
    var space: Space? = null
        private set

    /** The card of an incoming link took its room when [greeting] was chosen. */
    var hadLink = false
        private set

    data class Space(val widthDp: Int, val heightDp: Int, val bottomInset: Int, val density: Float, val fontScale: Float)

    /** [isScanning] says that the camera is in the scan card, which makes it taller than at rest. */
    fun decide(space: Space, isScanning: Boolean, hasLink: Boolean) {
        val page = page?.takeIf { it.isAttached } ?: return
        val content = content?.takeIf { it.isAttached } ?: return
        val card = scanCard?.takeIf { it.isAttached } ?: return
        val density = Density(space.density, space.fontScale)
        val cardHeight = if (isScanning) minOf(card.size.height, with(density) { ScanCardMinHeight.roundToPx() }) else card.size.height
        // Its place in the page without a face, however far the page is scrolled.
        val cardEnd = content.localPositionOf(card, Offset.Zero).y + cardHeight - (greeting?.height(density) ?: 0f)
        val fold = page.size.height - space.bottomInset
        greeting = GreetingSize.entries.firstOrNull {
            space.fontScale <= MAX_FONT_SCALE && cardEnd + it.height(density) + with(density) { it.visibleBelowCard.toPx() } <= fold
        }
        this.space = space
        hadLink = hasLink
    }

    private fun GreetingSize.height(density: Density): Float =
        with(density) { (roomForJumps + face + titleGap + nextGap).toPx() + PairingText.title.lineHeight.toPx() }
}

/**
 * The sign in buttons and the whole scan card stay on screen without scrolling, or the face is smaller, or it is left out.
 * Decided once for a screen, its bars and a text size, so pairing, the camera and the keyboard do not change it. A screen
 * that changes during pairing is decided for when the page is at rest again. A page that opens with a link is decided for
 * with its card, and again without it. A link that comes later changes nothing. A new screen starts at the top of the page
 * ([scroll]), so the face is whole, unless the person [isTyping].
 */
@Composable
internal fun rememberFirstConnectionRoom(
    isFirstConnection: Boolean,
    isAtRest: Boolean,
    isScanning: Boolean,
    hasLink: Boolean,
    scroll: ScrollState,
    isTyping: Boolean,
): FirstConnectionRoom {
    val room = remember { FirstConnectionRoom() }
    val density = LocalDensity.current
    val screen = LocalConfiguration.current
    val space = FirstConnectionRoom.Space(
        screen.screenWidthDp, screen.screenHeightDp, WindowInsets.navigationBars.getBottom(density), density.density, density.fontScale,
    )
    val scans by rememberUpdatedState(isScanning)
    val types by rememberUpdatedState(isTyping)
    LaunchedEffect(isFirstConnection, isAtRest, space, hasLink) {
        val isDecided = room.space == space && (hasLink || !room.hadLink)
        if (!isFirstConnection || !isAtRest || isDecided) return@LaunchedEffect
        val isNewScreen = room.space != null && room.space != space
        // The page has its new places after this frame.
        withFrameNanos { }
        room.decide(space, scans, hasLink)
        if (isNewScreen && !types) scroll.scrollTo(0)
    }
    return room
}

/** The face above the title of the page. */
@Composable
internal fun FirstConnectionHero(state: PairingRouteUiState, isUsingPage: Boolean, size: GreetingSize) {
    // The page puts the same space after each part. A smaller greeting takes the rest of it back.
    val closer = Modifier.layout { measurable, constraints ->
        val hero = measurable.measure(constraints)
        layout(hero.width, hero.height - (PageGap - size.nextGap).roundToPx()) { hero.place(0, 0) }
    }
    Column(closer.fillMaxWidth().padding(top = size.roomForJumps), horizontalAlignment = Alignment.CenterHorizontally) {
        FirstConnectionFace(state, isUsingPage, size.face, Modifier.testTag("first-connection-face"))
        Text(
            appCopy()(state.copy.title),
            Modifier.padding(top = size.titleGap).semantics { heading() },
            style = PairingText.title,
            color = GoatTheme.colors.foreground,
            textAlign = TextAlign.Center,
        )
    }
}

/** The page with only the apps for computers. The general download page also links an APK, which an app from Google Play must not. */
private const val GOAT_DOWNLOAD_URL = "https://trygoat.ai/download/desktop/"

/**
 * For someone who has no computer to connect yet: where to get GOAT for one, and the demo when the app has one. It stays below the
 * ways to connect and goes away while the phone pairs or signs in, because leaving the page would end that.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun FirstConnectionOptions(state: PairingRouteUiState, account: AccountSessionSnapshot = AccountSessionSnapshot()) {
    val explore = LocalDemoModeEntry.current
    val context = LocalContext.current
    val browser = LocalUriHandler.current
    val isAccountBusy = account.busyMachineId != null || account.status == AccountSessionStatus.SIGNING_IN || account.status == AccountSessionStatus.AWAITING_APPROVAL
    if (state.isFirstConnection != true || !state.isAtRest || isAccountBusy) return
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(6.dp)) {
        // Side by side where both fit on one line.
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            GoatSecondaryButton(stringResource(R.string.b33_get_goat), { openWebPage(context, browser, GOAT_DOWNLOAD_URL) }, Modifier.testTag("get-goat"))
            if (explore != null) GoatSecondaryButton(stringResource(R.string.demo_explore), explore, Modifier.testTag("explore-demo"))
        }
        if (explore != null) Text(
            stringResource(R.string.demo_explore_detail), style = PairingText.xs, color = GoatTheme.colors.foregroundMuted,
            textAlign = TextAlign.Center,
        )
    }
}

/** The phone talks to the computer now. While both show the code, the person compares it and the face looks on. */
internal val PairingRouteUiState.isReachingComputer: Boolean
    get() = isSubmitting || penView is PenPairingView.Dialling || penView == PenPairingView.Requesting || penView is PenPairingView.Checking

/** Pairing has begun, so nobody finds the face asleep, however early the first step comes. */
internal val PairingRouteUiState.hasBegunPairing: Boolean get() = isSubmitting || penView != null

/** No card about a pairing or an error is above the ways to connect, and the card of a link has its height. */
internal val PairingRouteUiState.isAtRest: Boolean
    get() = !isSubmitting && displayedPenView == null && penError == null && incomingPenLink?.inspecting != true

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
private fun FirstConnectionFace(state: PairingRouteUiState, isUsingPage: Boolean, size: Dp, modifier: Modifier) {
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
    // The first notification question pauses the app. It waits for the end of the joy, and the connection that brings it can
    // come a moment before the pairing ends.
    val holdsQuestion = !reduceMotion && (state.isSubmitting || state.penPairingActive || (isPaired && !hasCelebrated))
    DisposableEffect(holdsQuestion) {
        if (holdsQuestion) PhoneAlertQuestion.hold()
        onDispose { if (holdsQuestion) PhoneAlertQuestion.release() }
    }
    val shown = state.greeting(isAwake, hasCelebrated)
    val cues = remember { BotFaceCues() }
    val looksDown = isUsingPage || state.penView is PenPairingView.Code
    LaunchedEffect(looksDown, shown) {
        // A hold of 0 ends the look. The connecting and the happy face look at the person again.
        if (shown != BotFaceState.SLEEPING) cues.lookAt(0f, -1f, if (looksDown && shown == BotFaceState.IDLE) LOOK_MS else 0L)
    }
    BotDrawnFace("goat", accent = null, size, seed = "goat", shown, BotFacePlace.HERO, modifier, cues = cues)
}
