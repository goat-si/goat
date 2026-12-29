package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Chat
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.ffi.RustSideChatState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadSideChats
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.find.plainFindText
import si.goat.mobile.navigation.GoatThreadRef

@Composable
internal fun rememberSideChats(coreClient: GoatCoreClient?, ref: GoatThreadRef): ThreadSideChats {
    val flow = remember(coreClient, ref) {
        (coreClient as? ThreadExtendedActionsClient)?.sideChats(coreClient.threadKey(ref.environmentId, ref.threadId)) ?: flowOf(ThreadSideChats())
    }
    return flow.collectAsStateWithLifecycle(ThreadSideChats()).value
}

/** Starts another side chat, also when the thread has one, and opens it. Null where the thread's machine cannot start one. */
@Composable
internal fun rememberNewSideChat(coreClient: GoatCoreClient?, ref: GoatThreadRef, onOpen: (String) -> Unit, onProblem: (String) -> Unit): (() -> Unit)? {
    val client = coreClient as? ThreadExtendedActionsClient ?: return null
    val canStart by remember(coreClient, ref) {
        (coreClient as? ThreadsListClient)?.threadsListMetadata?.map { canStartSideChat(resolveThreadChromeMetadata(ref, it)) }?.distinctUntilChanged() ?: flowOf(true)
    }.collectAsStateWithLifecycle(true)
    if (!canStart) return null
    val scope = rememberCoroutineScope()
    val isStarting = remember(ref) { AtomicBoolean(false) }
    return {
        if (isStarting.compareAndSet(false, true)) scope.launch {
            try {
                openSideChatAndNavigate(client, coreClient.threadKey(ref.environmentId, ref.threadId), prompt = null, onOpen, onProblem, startsNew = true)
            } finally {
                isStarting.set(false)
            }
        }
    }
}

internal fun canStartSideChat(meta: ThreadListItemMetadata?): Boolean = meta?.isRemoteMachine != true || meta.remoteThreadCommandsSupported

@Composable
private fun ThreadSideChats.label(): String =
    if (chats.size == 1) stringResource(R.string.b34_side_chat) else stringResource(R.string.side_chats_count, chats.size)

/** Null when there is nothing to say. */
@Composable
internal fun RustSideChatState.word(): String? = when (this) {
    RustSideChatState.NEEDS_YOU -> stringResource(R.string.launched_status_needs_you)
    RustSideChatState.WORKING -> stringResource(R.string.thread_row_working)
    RustSideChatState.FAILED -> stringResource(R.string.launched_status_failed)
    RustSideChatState.NEW_ANSWER -> stringResource(R.string.side_chats_new_answer)
    RustSideChatState.IDLE -> null
}

@Composable
internal fun RustSideChatState.color(): Color = when (this) {
    RustSideChatState.FAILED -> GoatTheme.colors.danger
    RustSideChatState.NEEDS_YOU, RustSideChatState.NEW_ANSWER -> GoatTheme.colors.foreground
    RustSideChatState.WORKING, RustSideChatState.IDLE -> GoatTheme.colors.foregroundMuted
}

/**
 * The side chats on the status line, with a tap of their own. Alone it is the whole line. Beside other work it is the symbol with the count
 * and a dot when there is something to see.
 */
@Composable
internal fun ThreadSideChatsSegment(sideChats: ThreadSideChats, isAlone: Boolean, onOpen: () -> Unit, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val name = sideChats.label()
    val word = sideChats.state.word()
    val opens = stringResource(
        if (sideChats.chats.size == 1 && sideChats.archivedChats.isEmpty()) {
            R.string.w11f_mount_open_side_chat
        } else {
            R.string.side_chats_title
        },
    )
    val style = GoatTheme.textAppearance.text(PendingNoteStyle.copy(fontWeight = FontWeight.SemiBold))
    Row(
        modifier = modifier.sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
            .clickable(role = Role.Button, onClickLabel = opens, onClick = onOpen)
            .semantics(mergeDescendants = true) { contentDescription = listOfNotNull(name, word).joinToString(" · ") }
            .padding(start = if (isAlone) 12.dp else 8.dp, end = if (isAlone) 10.dp else 8.dp).testTag("thread_side_chats"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = if (isAlone) Arrangement.spacedBy(8.dp) else Arrangement.spacedBy(4.dp, Alignment.CenterHorizontally),
    ) {
        Box {
            ThreadBannerIcon(Icons.AutoMirrored.Outlined.Chat, if (sideChats.state == RustSideChatState.IDLE) colors.foregroundMuted else colors.foreground)
            if (!isAlone && sideChats.state != RustSideChatState.IDLE) {
                val dot = if (sideChats.state == RustSideChatState.FAILED) colors.danger else colors.foreground
                Box(Modifier.align(Alignment.TopEnd).offset(x = 3.dp, y = (-2).dp).size(6.dp).background(dot, CircleShape).testTag("thread_side_chats_dot"))
            }
        }
        if (isAlone) {
            val stateColor = sideChats.state.color()
            val text = buildAnnotatedString {
                append(name)
                if (word != null) {
                    withStyle(SpanStyle(color = colors.foregroundMuted)) { append(" · ") }
                    withStyle(SpanStyle(color = stateColor)) { append(word) }
                }
            }
            Text(text, style = style, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
            Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundTertiary, modifier = Modifier.size(16.dp))
        } else if (sideChats.chats.size > 1) {
            Text(sideChats.chats.size.toString(), style = style, color = colors.foreground, maxLines = 1)
        }
    }
}

/** The start of the last answer as one text, without Markdown. */
internal fun ThreadSummary.answerLine(): String = plainFindText(lastMessagePreview).lineSequence().map(String::trim).filter(String::isNotEmpty).joinToString(" ")
