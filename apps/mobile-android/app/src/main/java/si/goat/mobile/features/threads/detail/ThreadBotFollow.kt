package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.BotRunStatus
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.navigation.GoatThreadRef

internal enum class ThreadFollowAction { FOLLOW, STOP }

/**
 * Bots that can be asked to follow [ref]: they live on the same computer, are reachable, and have a chat to write to.
 * A bot never follows its own chat. The main bot comes first.
 */
internal fun threadFollowBots(workspace: WorkspaceSnapshot, ref: GoatThreadRef): List<BotSummary> {
    if (ref.environmentId.isBlank()) return emptyList()
    return workspace.bots
        .filter { bot ->
            val session = bot.sessionThreadId?.let { HostScopedThreadId.parse(it).threadId.trim() }.orEmpty()
            bot.rosterEnvironmentId == ref.environmentId &&
                bot.status != BotRunStatus.OFFLINE &&
                session.isNotEmpty() && session != ref.threadId
        }
        .sortedByDescending { it.isMain }
}

/**
 * "Ask a bot to follow" and "Stop following". GOAT 2 has no follow command, so the request is a message in the bot's
 * own chat, the same text iOS sends (ThreadChromeDestinations+Navigator.swift).
 */
@Stable
internal class ThreadBotFollowController(
    private val coreClient: GoatCoreClient,
    private val ref: GoatThreadRef,
    private val scope: CoroutineScope,
    private val onFeedback: (String) -> Unit,
    private val onSent: (String) -> Unit = onFeedback,
) {
    var choosing by mutableStateOf<ThreadFollowAction?>(null)
        private set

    private var sending = false

    fun request(action: ThreadFollowAction) {
        val bots = threadFollowBots(coreClient.workspace.value, ref)
        when (bots.size) {
            0 -> onFeedback(ThreadBotFollowCopy.noBot())
            1 -> send(action, bots.single())
            else -> choosing = action
        }
    }

    fun dismissChooser() {
        choosing = null
    }

    fun send(action: ThreadFollowAction, bot: BotSummary) {
        choosing = null
        val session = bot.sessionThreadId?.let { HostScopedThreadId.parse(it).threadId } ?: return
        if (sending) return
        sending = true
        scope.launch {
            try {
                val target = coreClient.threadKey(ref.environmentId, session)
                when (val result = coreClient.sendMessage(target, ThreadBotFollowCopy.message(action, ref.threadId))) {
                    CoreActionResult.Accepted -> onSent(ThreadBotFollowCopy.sent(action, bot.name))
                    else -> ComposerCopy.formatActionError(result)?.let(onFeedback)
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                onFeedback(ThreadBotFollowCopy.failed(action))
            } finally {
                sending = false
            }
        }
    }
}

internal object ThreadBotFollowCopy {
    /** Read by the bot, so it stays in English like the iOS message. */
    fun message(action: ThreadFollowAction, rawThreadId: String): String {
        val link = "[Thread](goat-thread://v1/$rawThreadId)"
        return when (action) {
            ThreadFollowAction.FOLLOW -> "Please follow this thread and update me on important changes: $link"
            ThreadFollowAction.STOP -> "Stop following this thread: $link"
        }
    }

    fun followTitle(ko: Boolean = ComposerCopy.isKorean()): String = if (ko) "봇에게 팔로우 요청…" else "Ask a bot to follow…"
    fun stopTitle(ko: Boolean = ComposerCopy.isKorean()): String = if (ko) "팔로우 중지" else "Stop following"
    fun chooserTitle(ko: Boolean = ComposerCopy.isKorean()): String = if (ko) "봇 선택" else "Choose a bot"

    fun noBot(ko: Boolean = ComposerCopy.isKorean()): String =
        if (ko) "이 컴퓨터에서 사용할 수 있는 봇이 없습니다." else "No bots are available on this computer."

    fun sent(action: ThreadFollowAction, bot: String, ko: Boolean = ComposerCopy.isKorean()): String = when (action) {
        ThreadFollowAction.FOLLOW -> if (ko) "$bot 봇에게 팔로우를 요청했습니다." else "Asked $bot to follow."
        ThreadFollowAction.STOP -> if (ko) "$bot 봇에게 팔로우 중지를 요청했습니다." else "Asked $bot to stop following."
    }

    fun failed(action: ThreadFollowAction, ko: Boolean = ComposerCopy.isKorean()): String = when (action) {
        ThreadFollowAction.FOLLOW -> if (ko) "팔로우를 요청하지 못했습니다." else "Could not ask the bot to follow."
        ThreadFollowAction.STOP -> if (ko) "팔로우 중지를 요청하지 못했습니다." else "Could not ask the bot to stop following."
    }
}

@Composable
internal fun ThreadBotFollowChooser(controller: ThreadBotFollowController, bots: List<BotSummary>) {
    val action = controller.choosing ?: return
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = controller::dismissChooser,
        containerColor = colors.card,
        tonalElevation = 0.dp,
        titleContentColor = colors.foreground,
        textContentColor = colors.foregroundMuted,
        title = { Text(ThreadBotFollowCopy.chooserTitle()) },
        text = {
            Column(
                modifier = Modifier.heightIn(max = 360.dp).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                bots.forEach { bot ->
                    GoatPillButton(text = bot.name, fullWidth = true, onClick = { controller.send(action, bot) })
                }
            }
        },
        confirmButton = {},
        dismissButton = {
            TextButton(onClick = controller::dismissChooser) {
                Text(ComposerCopy.cancelLabel(), color = colors.foreground)
            }
        },
    )
}
