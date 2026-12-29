package si.goat.mobile.features.bots.tab

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.runtime.Composable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.components.GoatMenuItem
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.RosterSections

/** What a long press and TalkBack offer for one bot of the list. The core decides who can be pinned. */
internal data class BotPinOffer(val pins: Boolean, /** How many bots are pinned when there is no room for this one. */ val fullAt: Int? = null)

/**
 * Null for the main bot, which always stays on top. [places] is the whole tab, also during a search: what a search shows does not say
 * which bots are pinned or whether there is room.
 */
internal fun botPinOffer(bot: BotRosterEntry, places: RosterSections): BotPinOffer? = when {
    bot.isMain || bot.hidden -> null
    places.pinned.any { it.id == bot.id } -> BotPinOffer(pins = false)
    else -> BotPinOffer(pins = true, fullAt = if (places.canPinMore) null else places.pinned.size)
}

/** The pin switch on a bot's own page. The long press of the list cannot be seen, this can. */
internal data class BotPinSwitch(val isPinned: Boolean, val fullAt: Int?, val onChange: (Boolean) -> Unit) {
    val canChange: Boolean get() = isPinned || fullAt == null
}

/** The switch of the bot whose chat is open. Null hides it. */
internal val LocalBotPinSwitch = compositionLocalOf<BotPinSwitch?> { null }

@Composable
internal fun pinsFullText(count: Int): String = pluralStringResource(R.plurals.bot_pins_full, count, count)

/**
 * One bot that opens with a tap and offers its pin with a long press, in the same menu as the other lists. TalkBack gets the pin as an
 * action of the bot. There is no swipe: rows of this app swipe to the left only, and a swipe to the right starts at the edge where the
 * system goes back.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun BotPinMenu(
    offer: BotPinOffer?,
    enabled: Boolean,
    onOpen: (() -> Unit)?,
    onPinChange: () -> Unit,
    modifier: Modifier = Modifier,
    content: @Composable (Modifier) -> Unit,
) {
    var expanded by remember { mutableStateOf(false) }
    val label = offer?.let { stringResource(if (it.pins) R.string.bot_roster_pin else R.string.bot_roster_unpin) }
    val canChange = offer != null && offer.fullAt == null
    val haptics = LocalHapticFeedback.current
    // This Compose version does not vibrate on a long press by itself.
    val openMenu = { haptics.performHapticFeedback(HapticFeedbackType.LongPress); expanded = true }
    Box(modifier, propagateMinConstraints = true) {
        content(
            when {
                !enabled -> Modifier
                offer == null -> if (onOpen != null) Modifier.clickable(role = Role.Button, onClick = onOpen) else Modifier
                onOpen != null -> Modifier.combinedClickable(
                    role = Role.Button, onLongClickLabel = label.takeIf { canChange }, onLongClick = openMenu, onClick = onOpen,
                )
                else -> Modifier.longPress(openMenu)
            }.then(
                if (enabled && canChange && label != null) {
                    Modifier.semantics { customActions = listOf(CustomAccessibilityAction(label) { onPinChange(); true }) }
                } else {
                    Modifier
                },
            ),
        )
        if (offer != null && label != null) {
            GoatMenu(
                expanded = expanded,
                onDismissRequest = { expanded = false },
                items = botPinMenuItems(offer, onPinChange),
            )
        }
    }
}

@Composable
internal fun botPinMenuItems(offer: BotPinOffer, onPinChange: () -> Unit): List<GoatMenuItem> = listOf(
    GoatMenuAction(
        id = "pin", title = stringResource(if (offer.pins) R.string.bot_roster_pin else R.string.bot_roster_unpin), onClick = onPinChange,
        icon = Icons.Outlined.PushPin, subtitle = offer.fullAt?.let { pinsFullText(it) }, enabled = offer.fullAt == null,
    ),
)

/** A bot that cannot be opened now can still be pinned. */
@Composable
private fun Modifier.longPress(onLongPress: () -> Unit): Modifier {
    val action by rememberUpdatedState(onLongPress)
    return pointerInput(Unit) { detectTapGestures(onLongPress = { action() }) }
}
