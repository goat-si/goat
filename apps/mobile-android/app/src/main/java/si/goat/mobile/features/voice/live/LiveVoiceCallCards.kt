package si.goat.mobile.features.voice.live

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Mic
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** What the app's call adds to a bare session: where it runs, since when, and the ways out to a thread. */
@Stable
class LiveVoiceCallDetails(
    val target: LiveVoiceCallTarget,
    val startedAtMs: Long?,
    val clockMs: () -> Long,
    /** Opens a thread of the same computer and folds the call. */
    val onOpenThread: ((threadId: String) -> Unit)?,
    /** Goes to the composer of a card's thread, or of the call's own conversation. */
    val onTypeElsewhere: (threadId: String?) -> Unit,
    val typed: LiveVoiceTypedDraft,
    /** The conversation on screen, when the call runs in another one. */
    val viewedTitle: String?,
    val onMoveHere: () -> Unit,
)

/** m:ss, or h:mm:ss after an hour (RN `LiveDock.tsx` formatLiveElapsed). */
internal fun formatLiveVoiceElapsed(ms: Long): String {
    val total = (ms / 1_000L).coerceAtLeast(0L)
    val seconds = (total % 60).toString().padStart(2, '0')
    val hours = total / 3_600
    val minutes = total % 3_600 / 60
    return if (hours > 0) "$hours:${minutes.toString().padStart(2, '0')}:$seconds" else "$minutes:$seconds"
}

/** The length of the call, one tick a second. Only this text recomposes. */
@Composable
internal fun LiveVoiceElapsed(startedAtMs: Long, clockMs: () -> Long, modifier: Modifier = Modifier) {
    var now by remember(startedAtMs) { mutableLongStateOf(clockMs()) }
    LaunchedEffect(startedAtMs) {
        while (true) {
            now = clockMs()
            delay(1_000L - (now - startedAtMs).coerceAtLeast(0L) % 1_000L)
        }
    }
    Text(
        text = formatLiveVoiceElapsed(now - startedAtMs),
        style = LiveVoiceV2OverlayTokens.SubtitleStyle,
        color = GoatTheme.colors.foregroundMuted,
        maxLines = 1,
        softWrap = false,
        modifier = modifier,
    )
}

@Composable
private fun CallCard(content: @Composable ColumnScope.() -> Unit) {
    val colors = GoatTheme.colors
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(GoatRadius.ExpandedCard),
        color = colors.card,
        border = BorderStroke(GoatLayout.BorderWidth, colors.border),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(GoatLayout.CardPadding),
            verticalArrangement = Arrangement.spacedBy(GoatLayout.SectionSpacing),
        ) { content() }
    }
}

@Composable
private fun CallCardTitle(title: String, target: LiveVoiceCallTarget) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(
            text = title,
            style = LiveVoiceV2OverlayTokens.TitleStyle,
            color = colors.foreground,
            modifier = Modifier.semantics { heading() },
        )
        val place = listOfNotNull(target.title.takeIf(String::isNotBlank), target.computer).joinToString(" \u00B7 ")
        if (place.isNotEmpty()) {
            Text(
                text = place,
                style = LiveVoiceV2OverlayTokens.SubtitleStyle,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/** Shown before the first call to a computer. Nothing is recorded or sent until the person starts the call here. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun LiveVoicePrivacyCard(target: LiveVoiceCallTarget, onStart: () -> Unit, onClose: () -> Unit) {
    CallCard {
        CallCardTitle(stringResource(R.string.b22_voice_privacy_title), target)
        Text(
            text = stringResource(if (target.threadId == null) R.string.b22_voice_privacy_bot else R.string.b22_voice_privacy_thread),
            style = LiveVoiceV2OverlayTokens.CaptionBodyStyle,
            color = GoatTheme.colors.foreground,
            // The buttons keep their place in a short window.
            modifier = Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()),
        )
        FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
            OverlayPillButton(stringResource(R.string.b22_voice_not_now), icon = null, prominent = false, onClick = onClose)
            OverlayPillButton(stringResource(R.string.b22_voice_start_call), Icons.Rounded.Mic, prominent = true, onClick = onStart)
        }
    }
}

/** The finished call: how long it was and what was said, until the person closes it or calls again. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun LiveVoiceSummaryCard(
    call: LiveVoiceEndedCall,
    onCallAgain: () -> Unit,
    onClose: () -> Unit,
    onOpenThread: ((threadId: String) -> Unit)?,
) {
    CallCard {
        Column(Modifier.semantics { liveRegion = LiveRegionMode.Polite }) {
            CallCardTitle(stringResource(R.string.b22_voice_call_ended, formatLiveVoiceElapsed(call.durationMs)), call.target)
        }
        if (call.snapshot.captions.isEmpty() && call.snapshot.workCards.isEmpty()) {
            Text(
                text = stringResource(R.string.b22_voice_nothing_said),
                style = LiveVoiceV2OverlayTokens.CaptionBodyStyle,
                color = GoatTheme.colors.foregroundMuted,
            )
        } else {
            LiveVoiceTranscript(call.snapshot, Modifier.weight(1f, fill = false), onOpenThread)
        }
        FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
            OverlayPillButton(stringResource(R.string.b22_voice_close), icon = null, prominent = false, onClick = onClose)
            OverlayPillButton(stringResource(R.string.b22_voice_call_again), Icons.Rounded.Mic, prominent = true, onClick = onCallAgain)
        }
    }
}

/** The call runs in another conversation than the one on screen. Moving it is the person's choice. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun LiveVoiceMoveRow(viewedTitle: String, onMoveHere: () -> Unit) {
    FlowRow(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(
            text = stringResource(R.string.b22_voice_viewing, viewedTitle),
            style = LiveVoiceV2OverlayTokens.ErrorBodyStyle,
            color = GoatTheme.colors.foregroundMuted,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.align(Alignment.CenterVertically),
        )
        OverlayPillButton(stringResource(R.string.b22_voice_move_here), icon = null, prominent = false, onClick = onMoveHere)
    }
}

private const val NOTICE_VISIBLE_MS = 8_000L

/** Says why the live voice button did not start a call. */
@Composable
internal fun LiveVoiceNoticeBar(notice: LiveVoiceNotice, onDismiss: () -> Unit, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    LaunchedEffect(notice) {
        delay(NOTICE_VISIBLE_MS)
        onDismiss()
    }
    Box(
        modifier = modifier.fillMaxSize().safeDrawingPadding().padding(top = GoatLayout.HeaderHeight, start = 16.dp, end = 16.dp),
        contentAlignment = Alignment.TopCenter,
    ) {
        Surface(
            modifier = Modifier.widthIn(max = 420.dp),
            shape = RoundedCornerShape(GoatRadius.Card),
            color = colors.card,
            border = BorderStroke(GoatLayout.BorderWidth, colors.border),
            shadowElevation = 4.dp,
        ) {
            Row(Modifier.padding(start = 14.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    text = stringResource(
                        when (notice) {
                            LiveVoiceNotice.DICTATION_HAS_MICROPHONE -> R.string.b22_voice_dictation_has_mic
                        },
                    ),
                    style = LiveVoiceV2OverlayTokens.ErrorBodyStyle,
                    color = colors.foreground,
                    modifier = Modifier
                        .weight(1f, fill = false)
                        .padding(vertical = 10.dp)
                        .semantics { liveRegion = LiveRegionMode.Polite },
                )
                IconButton(onClick = onDismiss, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Icon(
                        Icons.Rounded.Close, stringResource(R.string.b22_voice_close),
                        tint = colors.foregroundMuted, modifier = Modifier.size(18.dp),
                    )
                }
            }
        }
    }
}
