package si.goat.mobile.features.bots.work

import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.bots.chat.GoatBotApprovalOption
import si.goat.mobile.features.bots.chat.GoatBotApprovalRequest
import si.goat.mobile.features.bots.chat.GoatBotChatRow
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullUiState
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.checkGoatBotBiometric
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.settings.M4CBiometricAuthorizer
import si.goat.mobile.features.threads.ChatApprovalBinding
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import java.security.MessageDigest
import java.util.Locale
import java.util.UUID

internal enum class ChatApprovalWord { ACCEPT, DECLINE }

/** Wire rules of send_chat_approval (apps/web/src/requests/chatApproval.ts, host core/chat_approval.rs). */
internal object BotChatApprovalCodec {
    private val ACCEPT_WORDS = setOf("yes", "y", "yep", "approve", "approved", "승인", "허용", "응", "ㅇㅇ")
    private val DECLINE_WORDS = setOf("no", "n", "deny", "reject", "거절", "취소")
    private const val WINDOW_MS = 10 * 60 * 1000L
    private const val CHANGED = "contentChanged"
    private val CONTENT = listOf("requestId", "kind", "summary", "context", "itemId")

    fun classify(text: String): ChatApprovalWord? =
        when (text.trim().trimEnd('.', '!').trimEnd().lowercase(Locale.ROOT)) {
            in ACCEPT_WORDS -> ChatApprovalWord.ACCEPT
            in DECLINE_WORDS -> ChatApprovalWord.DECLINE
            else -> null
        }

    /**
     * The requests still open in a read_page answer. A reopened request keeps its first opening time (queueFold.ts);
     * [contentChanged] tells whether it came back with other content.
     */
    fun openRequests(rawPage: String): List<JSONObject> {
        val root = runCatching { JSONObject(rawPage) }.getOrNull() ?: return emptyList()
        val lines = root.optJSONArray("lines") ?: root.optJSONObject("page")?.optJSONArray("lines") ?: return emptyList()
        val open = LinkedHashMap<String, JSONObject>()
        for (i in 0 until lines.length()) {
            val line = lines.optJSONObject(i) ?: continue
            val id = line.text("requestId").ifEmpty { continue }
            when (line.text("type")) {
                "request.opened" -> {
                    val first = open[id]
                    val changed = first != null && (contentChanged(first) || CONTENT.any { first.text(it) != line.text(it) })
                    open[id] = JSONObject(line.toString()).put("at", first?.text("at") ?: line.text("at")).put(CHANGED, changed)
                }
                "request.resolved" -> open.remove(id)
            }
        }
        return open.values.toList()
    }

    /** The feed merges a reopened card with its first drawing, so the card can still show the old content. */
    fun contentChanged(opened: JSONObject): Boolean = opened.optBoolean(CHANGED, false)

    /** Null when the card is not a plain approval that chat may answer. */
    fun binding(opened: JSONObject): ChatApprovalBinding? {
        if (opened.text("kind") != "approval" || (opened.has("computerUseApp") && !opened.isNull("computerUseApp"))) return null
        val openedAt = LiveGoatCoreClientProjections.parseRfc3339Ms(opened.text("at")) ?: return null
        val expiresAt = opened.text("expiresAt")
        val expiresAtMs = if (expiresAt.isEmpty()) {
            openedAt + WINDOW_MS
        } else {
            LiveGoatCoreClientProjections.parseRfc3339Ms(expiresAt) ?: return null
        }
        val canonical = stringify(
            CONTENT.map { opened.text(it) } + expiresAt,
        )
        val digest = MessageDigest.getInstance("SHA-256").digest(canonical.toByteArray(Charsets.UTF_8))
        val hex = digest.joinToString("") { "%02x".format(Locale.ROOT, it) }
        return ChatApprovalBinding(opened.text("requestId"), "sha256:$hex", openedAt, expiresAtMs)
    }

    /** The compact array JSON.stringify writes. org.json escapes "/" as well, which would change the hash. */
    internal fun stringify(values: List<String>): String = values.joinToString(",", "[", "]") { value ->
        buildString {
            append('"')
            for (c in value) when {
                c == '"' -> append("\\\"")
                c == '\\' -> append("\\\\")
                c == '\n' -> append("\\n")
                c == '\r' -> append("\\r")
                c == '\t' -> append("\\t")
                c == '\b' -> append("\\b")
                c == '\u000C' -> append("\\f")
                c < ' ' -> append("\\u%04x".format(Locale.ROOT, c.code))
                else -> append(c)
            }
            append('"')
        }
    }

    private fun JSONObject.text(name: String): String = if (isNull(name)) "" else optString(name, "")
}

/** SENT answered the card, REFUSED keeps the draft, FALLBACK sends the text as a normal message. */
internal enum class ChatApprovalAnswer { SENT, REFUSED, FALLBACK }

internal class BotTypedChatApprovalSender(
    private val rpc: LiveViewHostRpc,
    private val actions: ThreadExtendedActionsClient,
    private val hostEnvironmentId: String,
    private val authorizer: M4CBiometricAuthorizer?,
) {
    /** Approving by text passes the same biometric check as tapping the card. */
    suspend fun answer(
        rawThreadId: String,
        text: String,
        shown: GoatBotApprovalRequest,
        stillShown: () -> Boolean,
        onError: (String) -> Unit,
    ): ChatApprovalAnswer {
        val word = BotChatApprovalCodec.classify(text) ?: return ChatApprovalAnswer.FALLBACK
        val params = JSONObject().put("threadId", rawThreadId).put("before", MAX_SAFE_WIRE_INTEGER).put("limit", PAGE_LIMIT)
        val page = when (val read = rpc.performLiveViewRpc(hostEnvironmentId, LiveGoatCoreClient.METHOD_READ_PAGE, params, "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Success -> read.value
            is CoreValueResult.Failure -> return refuse(read.message, onError)
        }
        val open = BotChatApprovalCodec.openRequests(page)
        if (open.none { it.optString("requestId") == shown.requestId }) return refuse(cardChanged(), onError)
        // The composer said that Send answers the card, so a card chat cannot answer keeps the draft.
        val opened = open.singleOrNull() ?: return refuse(tapTheCard(), onError)
        if (BotChatApprovalCodec.contentChanged(opened)) return refuse(cardChanged(), onError)
        val current = LiveGoatCoreClientProjections.parseThreadPage(page).items
            .firstOrNull { it.approval?.approvalId == shown.requestId }?.approval
            ?.let(LiveGoatBotFullSupport::mapApprovalPayload)
        if (current == null || current.appName != shown.appName || current.detail != shown.detail || current.codeCell != shown.codeCell) return refuse(cardChanged(), onError)
        val binding = BotChatApprovalCodec.binding(opened) ?: return refuse(tapTheCard(), onError)
        if (word == ChatApprovalWord.ACCEPT) {
            if (shown.isTextCut || current.isTextCut) return refuse(tapTheCard(), onError)
            val option = shown.effectiveOptions.firstOrNull { it.id == "accept" } ?: GoatBotApprovalOption("accept", "Allow once", true)
            val gate = authorizer ?: return refuse(tapTheCard(), onError)
            if (!checkGoatBotBiometric(gate, shown, option, onError)) return ChatApprovalAnswer.REFUSED
        }
        if (!stillShown()) return refuse(cardChanged(), onError)
        return when (val result = actions.sendChatApproval(HostScopedThreadId.format(hostEnvironmentId, rawThreadId), text, binding)) {
            CoreActionResult.Accepted -> ChatApprovalAnswer.SENT
            is CoreActionResult.QueuedOffline -> refuse(result.message, onError)
            is CoreActionResult.Unavailable -> refuse(result.reason, onError)
            is CoreActionResult.Rejected ->
                if (result.reason == "invalid_params") ChatApprovalAnswer.FALLBACK else refuse(result.message, onError)
        }
    }

    private fun refuse(message: String, onError: (String) -> Unit): ChatApprovalAnswer {
        onError(message.ifBlank { cardChanged() })
        return ChatApprovalAnswer.REFUSED
    }

    private fun korean() = GoatTokens.isKoreanLocale(Locale.getDefault())
    private fun cardChanged() = if (korean()) "승인 카드가 바뀌었습니다. 카드를 눌러 확인하세요." else "Approval card changed; tap the card to review."
    private fun tapTheCard() = if (korean()) "카드를 눌러 답하세요." else "Tap the card to answer it."

    private companion object {
        const val MAX_SAFE_WIRE_INTEGER = 9_007_199_254_740_991L
        const val PAGE_LIMIT = 100
    }
}

/** The one open approval card in the chat; null when none or several are open. */
internal fun soleOpenApproval(state: GoatBotFullUiState): GoatBotApprovalRequest? {
    if (state.respondingApprovalId != null) return null
    return state.rows.mapNotNull { ((it as? GoatBotChatRow.Item)?.entry as? GoatBotEntry.Approval)?.request }
        .filter { it.requestId !in state.closedApprovalIds }
        .singleOrNull()
}

/** Composer side of typed approvals: names what the draft will do and routes Send. */
@Stable
internal class BotTypedApprovalComposer(
    private val sender: BotTypedChatApprovalSender?,
    private val viewModel: GoatBotFullViewModel,
    private val scope: CoroutineScope,
    private val shown: () -> GoatBotApprovalRequest?,
    private val rawThreadId: String?,
    private val cutNotice: String,
) {
    var busy by mutableStateOf(false)
        private set

    val isAsked: Boolean get() = shown() != null

    /** What [text] would do to the open card; null when it is a normal message. */
    fun word(text: String, hasExtras: Boolean): ChatApprovalWord? =
        if (sender == null || hasExtras || rawThreadId == null || shown() == null) null else BotChatApprovalCodec.classify(text)

    /** What to say about a "yes" to a request that is not shown as a whole. It is sent nowhere and stays in the message box. */
    fun refusal(text: String): String? = cutNotice.takeIf { shown()?.isTextCut == true && BotChatApprovalCodec.classify(text) == ChatApprovalWord.ACCEPT }

    fun send(text: String, hasExtras: Boolean, sendMessage: () -> Unit) {
        if (busy) return
        // Also when chat cannot reach the computer of the bot: the word must not go on as a message.
        refusal(text)?.let { return viewModel.showActionError(it) }
        val request = shown()
        if (word(text, hasExtras) == null || sender == null || request == null || rawThreadId == null) return sendMessage()
        busy = true
        scope.launch {
            try {
                val answer = sender.answer(rawThreadId, text, request, { shown()?.requestId == request.requestId }, viewModel::showActionError)
                if (viewModel.uiState.value.composerText != text) return@launch
                when (answer) {
                    ChatApprovalAnswer.SENT -> {
                        viewModel.dismissActionError()
                        viewModel.updateComposer("")
                    }
                    ChatApprovalAnswer.FALLBACK -> sendMessage()
                    ChatApprovalAnswer.REFUSED -> Unit
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failed: Exception) {
                viewModel.showActionError(failed.message ?: "Could not answer the request.")
            } finally {
                busy = false
            }
        }
    }
}

@Composable
internal fun rememberBotTypedApproval(
    state: GoatBotFullUiState,
    viewModel: GoatBotFullViewModel,
    authorizer: M4CBiometricAuthorizer?,
): BotTypedApprovalComposer {
    val host = LocalRichContentScope.current?.host
    val snapshot = state.snapshot
    val hostEnvironmentId = rememberBotWorkEntry(snapshot?.environmentId, snapshot?.botId)?.hostEnvironmentId
    val scope = rememberCoroutineScope()
    val request = remember(state.rows, state.closedApprovalIds, state.respondingApprovalId) { soleOpenApproval(state) }
    val shown by rememberUpdatedState(request)
    val cutNotice = stringResource(R.string.b34_approval_cut)
    return remember(host, hostEnvironmentId, snapshot?.activeThreadId, viewModel, authorizer, cutNotice) {
        val rpc = host as? LiveViewHostRpc
        val actions = host as? ThreadExtendedActionsClient
        val sender = if (rpc != null && actions != null && hostEnvironmentId != null) {
            BotTypedChatApprovalSender(rpc, actions, hostEnvironmentId, authorizer)
        } else {
            null
        }
        BotTypedApprovalComposer(sender, viewModel, scope, { shown }, snapshot?.activeThreadId, cutNotice)
    }
}

/** Says before Send that the draft answers the open card. */
@Composable
internal fun BotTypedApprovalHint(word: ChatApprovalWord?, refusal: String? = null) {
    if (word == null && refusal == null) return
    val ko = GoatTokens.isKoreanLocale(Locale.getDefault())
    Text(
        text = refusal ?: if (word == ChatApprovalWord.ACCEPT) {
            if (ko) "보내면 열린 요청을 한 번 승인합니다." else "Send approves the open request once."
        } else {
            if (ko) "보내면 열린 요청을 거절합니다." else "Send declines the open request."
        },
        style = MaterialTheme.typography.bodySmall,
        color = GoatTheme.colors.foregroundMuted,
        modifier = Modifier.padding(horizontal = 12.dp).semantics { liveRegion = LiveRegionMode.Polite },
    )
}
