package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ThreadFeedItem
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.features.threads.resolveLiveThreadRuntime
import si.goat.mobile.features.usage.ProviderSlashCommandParser

private const val COMPACT_COMMAND = "/compact"

/** Claude asks this itself when an old session resumes (packages/goat2-client/src/shared/claudeCompaction.ts). */
private const val RESUME_QUESTION_START = "This session is "
private const val NEVER_COMPACT_ANSWER = "Don't ask again"

/** A draft like "/status" or "/compact": the app or the provider handles it, and it is no message to the agent. */
internal fun isCommandDraft(text: String): Boolean = text.trimStart().startsWith("/")

/** When a message to a thread nobody used for a while compacts its history first (RN `contextWindow.ts:258-370`). */
internal object ThreadCompactBeforeSend {
    const val MIN_TOKENS = 200_000L
    /** The provider's cached copy of the history is gone by then, so sending all of it again is slow and expensive. */
    const val STALE_AFTER_MS = 70 * 60_000L

    /** The person's "compact idle threads" setting for one provider: the provider's own choice wins over the general one. */
    fun compactsOnReturn(settings: JSONObject?, providerInstanceId: String?): Boolean {
        val own = providerInstanceId?.let { settings?.optJSONObject("providerInstances")?.optJSONObject(it) }
            ?.optJSONObject("config")?.optString("idleCompaction").orEmpty()
        val general = settings?.optString("idleCompaction").orEmpty().ifEmpty { settings?.opt("compactIdleThreads") as? String ?: "" }
        return own.takeUnless { it.isEmpty() || it == "default" }.orEmpty().ifEmpty { general } != "off"
    }

    fun tokens(reading: ThreadContextUsageReading?, driver: String?, canCompact: Boolean, isIdle: Boolean, nowMs: Long): Long? {
        val used = reading?.usage?.usedTokens ?: return null
        val readAt = reading.atMs ?: return null
        return used.takeIf { driver == "claudeAgent" && canCompact && isIdle && it >= MIN_TOKENS && nowMs - readAt >= STALE_AFTER_MS }
    }
}

/** What the next message does with a long, old history, and the switch that keeps all of it. */
@Stable
internal class ThreadCompactBeforeSendState(private val coreClient: GoatCoreClient, private val threadKey: String, private val scope: CoroutineScope) {
    var tokens by mutableStateOf<Long?>(null)
        internal set
    var keepsHistory by mutableStateOf(false)
    private var sending = false

    /** Compacts, then lets [send] queue the message behind that. False when the message is sent as is. */
    fun compactThenSend(viewModel: ThreadViewModel, send: () -> Unit): Boolean {
        val state = viewModel.uiState.value
        if (tokens == null || keepsHistory) return false
        if (state.draftText.isBlank() && state.attachments.isEmpty()) return false
        if (isCommandDraft(state.draftText)) return false
        if (sending) return true
        sending = true
        scope.launch {
            try {
                val result = coreClient.sendMessageWithOptions(threadKey, COMPACT_COMMAND, state.composerSelection, emptyList())
                if (result == CoreActionResult.Accepted) { tokens = null; send() } else actionResultFeedback(result)?.let(viewModel::showFeedback)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                viewModel.showFeedback("Could not send message (${error::class.simpleName ?: "SendError"}). Draft preserved.")
            } finally {
                sending = false
            }
        }
        return true
    }
}

/** "Never" is an answer to keep. */
internal fun declinedCompaction(items: List<ThreadFeedItem>): Boolean =
    items.any { it.ask?.selectedAnswer == NEVER_COMPACT_ANSWER && it.ask.question.startsWith(RESUME_QUESTION_START) }

@Composable
internal fun rememberCompactBeforeSend(
    coreClient: GoatCoreClient, threadKey: String, scope: CoroutineScope, selection: ComposerSelection, declined: Boolean, isIdle: Boolean,
): ThreadCompactBeforeSendState {
    val compact = remember(coreClient, threadKey) { ThreadCompactBeforeSendState(coreClient, threadKey, scope) }
    val source = remember(coreClient, threadKey) { ThreadContextUsageSource(coreClient, threadKey) }
    LaunchedEffect(source, isIdle) { if (isIdle) source.loadStored() }
    val reading by remember(source) { source.observeReading() }.collectAsStateWithLifecycle(initialValue = null)
    val catalogVersion by ProviderSlashCommandParser.version.collectAsStateWithLifecycle()
    var nowMs by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(isIdle) { while (isIdle) { nowMs = System.currentTimeMillis(); delay(60_000) } }
    LaunchedEffect(reading, catalogVersion, nowMs, isIdle, declined, selection.providerInstanceId, selection.modelId) {
        val environmentId = HostScopedThreadId.parse(threadKey).environmentId
        val catalog = ProviderSlashCommandParser.resolveFor(environmentId, selection.providerInstanceId, selection.modelId)
        val frames = resolveLiveThreadRuntime(coreClient)?.frames
        val settings = frames?.hostSettingsFor(environmentId)
        val current = frames?.threadModels?.current(threadKey)?.providerInstanceId
        // A message to another provider starts a conversation of its own there.
        val changesProvider = current != null && selection.providerInstanceId != null && current != selection.providerInstanceId
        compact.tokens = ThreadCompactBeforeSend.tokens(
            reading, catalog.driver, isIdle = isIdle && !declined && !changesProvider, nowMs = nowMs,
            canCompact = catalog.slashCommands.any { it.name == "compact" } &&
                ThreadCompactBeforeSend.compactsOnReturn(settings, selection.providerInstanceId),
        )
    }
    return compact
}

@Composable
internal fun ThreadCompactBeforeSendNotice(state: ThreadCompactBeforeSendState) {
    val tokens = state.tokens ?: return
    ThreadNoticeCard(Modifier.testTag("thread_compact_before_send")) {
        val amount = formatCompactStatusTokens(tokens)
        NoticeText(stringResource(if (state.keepsHistory) R.string.b22t_keeps_history else R.string.b22t_compact_before_send, amount))
        GoatPillButton(
            stringResource(if (state.keepsHistory) R.string.b22t_compact_first else R.string.b22t_keep_history),
            onClick = { state.keepsHistory = !state.keepsHistory },
        )
    }
}
