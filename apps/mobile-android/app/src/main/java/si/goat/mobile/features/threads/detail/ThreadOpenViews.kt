package si.goat.mobile.features.threads.detail

import android.content.Context
import android.view.accessibility.AccessibilityManager
import androidx.annotation.StringRes
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CloudOff
import androidx.compose.material.icons.rounded.HistoryToggleOff
import androidx.compose.material.icons.rounded.NetworkCheck
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import java.util.Locale
import kotlinx.coroutines.delay
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatEmptyState
import si.goat.mobile.designsystem.components.GoatErrorState
import si.goat.mobile.designsystem.components.rememberSystemReduceMotionEnabled
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.iconMuted

/** The notice above the composer, for the bar that draws it. Null where no thread is open. */
internal val LocalThreadOpenNotice = compositionLocalOf<ThreadOpenNotice?> { null }

internal class ThreadOpenNotice(val link: ThreadLinkPresentation, val hasMessages: Boolean, val onRetry: () -> Unit)

/** [template] with the computer's name. Without one it reads "the computer", with a capital where the sentence starts with it. */
@Composable
internal fun withMachine(@StringRes template: Int, machine: String?, vararg more: Any): String {
    if (machine != null) return stringResource(template, machine, *more)
    val text = stringResource(template, stringResource(R.string.b24o_the_computer), *more)
    return text.replaceFirstChar { if (it.isLowerCase()) it.titlecase(Locale.getDefault()) else it.toString() }
}

/** The header's second line while there is something to say about the connection, else null. */
@Composable
internal fun threadLinkSubtitle(link: ThreadLinkPresentation): String? = when (link.state) {
    ThreadLinkState.LOADING -> stringResource(R.string.b24o_subtitle_loading)
    ThreadLinkState.SYNCING -> stringResource(R.string.b24o_subtitle_syncing)
    ThreadLinkState.SLOW -> stringResource(R.string.b24o_subtitle_slow)
    ThreadLinkState.OFFLINE -> withMachine(R.string.b24o_subtitle_offline, link.machine)
    ThreadLinkState.RECONNECTING -> stringResource(R.string.b24o_subtitle_reconnecting)
    ThreadLinkState.QUIET, ThreadLinkState.STALE, ThreadLinkState.SIGN_IN, ThreadLinkState.FAILED -> null
}

/** "3 min ago". It counts on while it shows. */
@Composable
private fun savedAge(savedAtMs: Long): String {
    var nowMs by remember(savedAtMs) { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(savedAtMs) {
        while (true) {
            delay(MINUTE_MS)
            nowMs = System.currentTimeMillis()
        }
    }
    val minutes = ((nowMs - savedAtMs).coerceAtLeast(0L) / MINUTE_MS).toInt()
    return when {
        minutes < 1 -> stringResource(R.string.b24o_age_now)
        minutes < 60 -> stringResource(R.string.b24o_age_minutes, minutes)
        minutes < 24 * 60 -> stringResource(R.string.b24o_age_hours, minutes / 60)
        else -> stringResource(R.string.b24o_age_days, minutes / (24 * 60))
    }
}

@Composable
private fun noticeText(link: ThreadLinkPresentation): String? {
    val age = link.savedAtMs?.let { savedAge(it) }
    return when (link.state) {
        ThreadLinkState.SLOW -> stringResource(R.string.b24o_row_slow)
        ThreadLinkState.STALE -> if (age == null) stringResource(R.string.b24o_row_stale_undated) else stringResource(R.string.b24o_row_stale, age)
        ThreadLinkState.OFFLINE ->
            if (age == null) withMachine(R.string.b24o_row_offline_undated, link.machine) else withMachine(R.string.b24o_row_offline, link.machine, age)
        ThreadLinkState.RECONNECTING -> withMachine(R.string.b24o_row_reconnecting, link.machine)
        ThreadLinkState.SIGN_IN -> withMachine(R.string.b24o_failed_sign_in, link.machine)
        ThreadLinkState.QUIET, ThreadLinkState.LOADING, ThreadLinkState.SYNCING, ThreadLinkState.FAILED -> null
    }
}

private fun noticeIcon(state: ThreadLinkState): ImageVector = when (state) {
    ThreadLinkState.SLOW -> Icons.Rounded.NetworkCheck
    ThreadLinkState.STALE -> Icons.Rounded.HistoryToggleOff
    ThreadLinkState.SIGN_IN -> Icons.Rounded.WarningAmber
    else -> Icons.Rounded.WifiOff
}

/** One quiet row above the composer: messages stay readable, and this says what they are missing. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ThreadOpenNoticeRow(notice: ThreadOpenNotice, modifier: Modifier = Modifier) {
    val text = if (notice.hasMessages) noticeText(notice.link) else null
    // What fades out still needs its words.
    var last by remember { mutableStateOf<Pair<String, ThreadLinkState>?>(null) }
    if (text != null) last = text to notice.link.state
    val isStill = rememberSystemReduceMotionEnabled()
    AnimatedVisibility(
        visible = text != null,
        enter = if (isStill) EnterTransition.None else fadeIn(tween(FADE_MS)),
        exit = if (isStill) ExitTransition.None else fadeOut(tween(FADE_MS)),
    ) {
        val (shown, state) = last ?: return@AnimatedVisibility
        val colors = GoatTheme.colors
        FlowRow(
            modifier = modifier.fillMaxWidth().padding(horizontal = 6.dp).testTag("thread_open_notice"),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalArrangement = Arrangement.Center,
        ) {
            Row(
                modifier = Modifier.weight(1f, fill = false).widthIn(min = 160.dp).padding(vertical = 4.dp).align(Alignment.CenterVertically),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(noticeIcon(state), null, tint = if (state == ThreadLinkState.SIGN_IN) colors.danger else colors.foregroundMuted, modifier = Modifier.size(14.dp))
                Text(shown, style = GoatType.Caption, color = colors.foregroundMuted)
            }
            if (state == ThreadLinkState.STALE || state == ThreadLinkState.SLOW) {
                val label = stringResource(R.string.b24o_say_retry)
                TextButton(
                    onClick = notice.onRetry,
                    modifier = Modifier.heightIn(min = TOUCH_TARGET).widthIn(min = TOUCH_TARGET).align(Alignment.CenterVertically)
                        .semantics { contentDescription = label }.testTag("thread_open_retry"),
                ) {
                    Text(stringResource(R.string.b24o_retry), style = GoatType.Caption, color = colors.foreground, modifier = Modifier.clearAndSetSemantics {})
                }
            }
        }
    }
}

/**
 * The first load with nothing saved: an empty canvas for a moment, then two plain exchanges, a message and its reply, in the
 * place of the newest ones. It does not move. After four seconds one line says why it takes long.
 */
@Composable
internal fun ThreadOpenSkeleton(isSlow: Boolean, modifier: Modifier = Modifier) {
    var isVisible by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        delay(ThreadOpenTiming.SKELETON_MS)
        isVisible = true
    }
    val label = stringResource(R.string.b24o_say_loading)
    val isStill = rememberSystemReduceMotionEnabled()
    Box(modifier.fillMaxSize(), contentAlignment = Alignment.BottomCenter) {
        AnimatedVisibility(isVisible, enter = if (isStill) EnterTransition.None else fadeIn(tween(FADE_MS)), exit = ExitTransition.None) {
            Column(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 20.dp).testTag("thread_open_skeleton"),
                verticalArrangement = Arrangement.spacedBy(28.dp),
            ) {
                Column(Modifier.clearAndSetSemantics { contentDescription = label }, verticalArrangement = Arrangement.spacedBy(28.dp)) {
                    SkeletonExchange(bubbleWidth = 0.62f, bars = listOf(1f, 0.92f, 0.56f))
                    SkeletonExchange(bubbleWidth = 0.44f, bars = listOf(0.96f, 1f, 0.38f))
                }
                if (isSlow) {
                    Text(
                        stringResource(R.string.b24o_skeleton_slow), style = GoatType.Caption.copy(textAlign = TextAlign.Center),
                        color = GoatTheme.colors.foregroundMuted, modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        }
    }
}

@Composable
private fun SkeletonExchange(bubbleWidth: Float, bars: List<Float>) {
    Column(verticalArrangement = Arrangement.spacedBy(18.dp)) {
        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) { SkeletonShape(bubbleWidth, height = 44.dp, radius = 18.dp) }
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) { bars.forEach { SkeletonShape(it, height = 12.dp, radius = 6.dp) } }
    }
}

@Composable
private fun SkeletonShape(width: Float, height: Dp, radius: Dp) =
    Box(Modifier.fillMaxWidth(width).height(height).background(GoatTheme.colors.groupedCard, RoundedCornerShape(radius)))

/** No message to show, and why. The technical reason stays behind Copy details. */
@Composable
internal fun ThreadLoadFailure(
    presentation: ThreadContentPresentation.Unavailable,
    onRetry: (() -> Unit)?,
    onCopyDetails: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val machine = presentation.link.machine
    val title = stringResource(R.string.b24o_failed_title)
    val reason = when (presentation.problem) {
        ThreadLoadProblem.NO_ANSWER, ThreadLoadProblem.CONNECTION_LOST -> withMachine(R.string.b24o_failed_slow, machine)
        ThreadLoadProblem.NOTHING_SAVED -> withMachine(R.string.b24o_failed_nothing_saved, machine)
        ThreadLoadProblem.SIGN_IN -> withMachine(R.string.b24o_failed_sign_in, machine)
        ThreadLoadProblem.DELETED -> stringResource(R.string.b24o_failed_deleted)
        ThreadLoadProblem.HOST_ERROR -> withMachine(R.string.b24o_failed_host, machine)
    }
    val isOffline = presentation.problem == ThreadLoadProblem.NOTHING_SAVED
    val icon = if (isOffline) Icons.Rounded.CloudOff else Icons.Rounded.WarningAmber
    val focus = remember { FocusRequester() }
    val context = LocalContext.current
    // Only a screen reader is moved here. Somebody who types keeps the keyboard.
    LaunchedEffect(presentation.problem) { if (context.isTouchExploring()) runCatching { focus.requestFocus() } }
    Box(modifier.fillMaxSize().testTag("thread_load_failure"), contentAlignment = Alignment.Center) {
        val focused = Modifier.verticalScroll(rememberScrollState()).focusRequester(focus).focusable()
        if (onRetry == null) {
            GoatEmptyState(icon = icon, title = title, subtitle = reason, modifier = focused)
        } else {
            val detail = presentation.detail?.takeIf { it.isNotBlank() }
            GoatErrorState(
                title = title, message = reason, onRetry = onRetry, modifier = focused, icon = icon,
                iconTint = if (presentation.problem == ThreadLoadProblem.SIGN_IN) GoatTheme.colors.danger else GoatTheme.colors.iconMuted,
                retryLabel = stringResource(R.string.b24o_retry), retryDescription = stringResource(R.string.b24o_say_retry),
                secondaryLabel = detail?.let { stringResource(R.string.b24o_copy_details) },
                onSecondary = detail?.let { { onCopyDetails(it) } },
            )
        }
    }
}

private fun Context.isTouchExploring(): Boolean =
    (getSystemService(Context.ACCESSIBILITY_SERVICE) as? AccessibilityManager)?.let { it.isEnabled && it.isTouchExplorationEnabled } == true

/** Tells TalkBack about each change once. It draws nothing, and leaves nothing to stop at while reading the screen. */
@Composable
internal fun ThreadLinkAnnouncements(link: ThreadLinkPresentation) {
    val view = LocalView.current
    val announcer = remember { ThreadLinkAnnouncer() }
    val words = mapOf(
        ThreadLinkAnnouncer.Announcement.LOADING to stringResource(R.string.b24o_say_loading),
        ThreadLinkAnnouncer.Announcement.SLOW to stringResource(R.string.b24o_say_slow),
        ThreadLinkAnnouncer.Announcement.STALE to stringResource(R.string.b24o_say_stale),
        ThreadLinkAnnouncer.Announcement.OFFLINE to withMachine(R.string.b24o_say_offline, link.machine),
        ThreadLinkAnnouncer.Announcement.UPDATED to stringResource(R.string.b24o_say_updated),
    )
    LaunchedEffect(link.state, link.isCurrent) {
        // A load that ends before its skeleton shows is not worth a word.
        if (link.state == ThreadLinkState.LOADING) delay(ThreadOpenTiming.SKELETON_MS)
        announcer.next(link.state, link.isCurrent)?.let { words[it] }?.let { @Suppress("DEPRECATION") view.announceForAccessibility(it) }
    }
}

private const val MINUTE_MS = 60_000L
private const val FADE_MS = 150
private val TOUCH_TARGET = 48.dp
