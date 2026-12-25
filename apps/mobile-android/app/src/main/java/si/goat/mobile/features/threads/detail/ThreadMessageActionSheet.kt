package si.goat.mobile.features.threads.detail

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.widget.Toast
import androidx.annotation.StringRes
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.CallSplit
import androidx.compose.material.icons.automirrored.outlined.VolumeUp
import androidx.compose.material.icons.outlined.AccountTree
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.Compress
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.Flag
import androidx.compose.material.icons.outlined.FormatQuote
import androidx.compose.material.icons.outlined.Link
import androidx.compose.material.icons.outlined.SelectAll
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material.icons.outlined.Stop
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.RPC_OUTCOME_UNKNOWN
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner
import si.goat.mobile.features.secrets.ComposerSecretReferences
import si.goat.mobile.features.threads.ReportAiOutputDialog
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadFeedItem

/** Sibling branch target for `switch_branch` (`W5-P1-5`). */
data class ThreadSiblingBranchOption(
    val targetRunId: String,
    val label: String,
    val isActive: Boolean = false,
)

/**
 * Actions of a user or assistant message of a thread, in the "..." menu under it (`W5-P1-5`), matching `GoatBotMessageActionKind` plus
 * branch rewind/switch and pre-compact fork RPCs.
 */
enum class ThreadMessageActionKind(@StringRes val label: Int) {
    COPY(R.string.action_copy),
    COPY_MARKDOWN(R.string.b33_copy_markdown),
    COPY_PROMPT_LINK(R.string.b23t_copy_prompt_link),
    SELECT_TEXT(R.string.b33_select_text),
    SHARE(R.string.action_share),
    QUOTE_REPLY(R.string.b33_quote_reply),
    READ_ALOUD(R.string.b24m_read_aloud),
    STOP_READING(R.string.b24m_read_aloud_stop),
    EDIT_AND_RESEND(R.string.b23_branch_edit),
    SWITCH_BRANCH(R.string.b23_branch_switch),
    FORK_FROM_HERE(R.string.b33_fork_here),
    FORK_NEW_WORKTREE(R.string.b22t_fork_new_worktree),
    PRE_COMPACT_FORK(R.string.b33_compact_fork),
    REPORT(R.string.b28_report_action),
}

internal data class ThreadMessageActionTarget(
    val key: String,
    val item: ThreadFeedItem,
    val isUser: Boolean,
    val rawMarkdown: String,
    val runId: String?,
    /** What "Edit & resend" starts from, when that is not what the message shows. */
    val editText: String = rawMarkdown,
)

/** What the person wrote: no instructions for the agent and no references to secrets, unless the message is nothing else. */
internal fun userMessageWords(body: String): String {
    val shown = ComposerSecretReferences.strip(ComposerContextDisplay.forDisplay(StandingInstructionsParser.split(body).text)).text
    return ComposerContextDisplay.forReading(shown.ifBlank { ComposerSecretReferences.readable(body) })
}

/** A user message without the parts that are meant for the agent. */
internal fun userMessageActionTarget(key: String, item: ThreadFeedItem, runId: String?) = ThreadMessageActionTarget(
    key = key, item = item, isUser = true, rawMarkdown = ComposerContextDisplay.forReading(item.body), runId = runId,
    editText = ComposerContextDisplay.forDraft(item.body),
)

object ThreadMessageActionsResolver {
    private const val MAX_QUOTE_CHARS = 400
    private val mdLinkRegex = Regex("""!?\[([^\]\n]*)\]\([^)\n]+\)""")
    private val mdBoldRegex = Regex("""\*\*([^*\n]+)\*\*|__([^_\n]+)__""")
    private val mdItalicRegex = Regex("""\*([^*\n]+)\*|_([^_\n]+)_""")
    private val mdInlineCodeRegex = Regex("""`([^`\n]+)`""")
    private val mdHeadingPrefixRegex = Regex("""(?m)^#{1,6}\s+""")
    private val mdQuotePrefixRegex = Regex("""(?m)^>\s?""")

    fun actionsForUserMessage(
        item: ThreadFeedItem,
        canOperate: Boolean,
        canEditAndResend: Boolean,
        canSwitchBranch: Boolean,
        canQuote: Boolean,
        isReadingAny: Boolean = false,
        hasPromptLink: Boolean = false,
    ): List<ThreadMessageActionKind> {
        val hasText = item.body.isNotBlank()
        return buildList {
            if (isReadingAny) add(ThreadMessageActionKind.STOP_READING)
            if (hasText) {
                add(ThreadMessageActionKind.COPY)
                add(ThreadMessageActionKind.COPY_MARKDOWN)
                if (hasPromptLink) add(ThreadMessageActionKind.COPY_PROMPT_LINK)
                add(ThreadMessageActionKind.SELECT_TEXT)
                add(ThreadMessageActionKind.SHARE)
                if (canQuote) add(ThreadMessageActionKind.QUOTE_REPLY)
            }
            if (canOperate && canEditAndResend && !item.runId.isNullOrBlank()) {
                add(ThreadMessageActionKind.EDIT_AND_RESEND)
            }
            if (canOperate && canSwitchBranch) {
                add(ThreadMessageActionKind.SWITCH_BRANCH)
            }
        }
    }

    fun actionsForAssistantMessage(
        item: ThreadFeedItem,
        responseText: String,
        canOperate: Boolean,
        canFork: Boolean,
        canPreCompactFork: Boolean,
        canSwitchBranch: Boolean,
        canQuote: Boolean,
        canForkNewWorktree: Boolean = false,
        canReadAloud: Boolean = false,
        /** Some message is being read, this one or another. Stopping comes first: it is what somebody opens the menu for. */
        isReadingAny: Boolean = false,
    ): List<ThreadMessageActionKind> {
        val hasText = responseText.isNotBlank()
        return buildList {
            if (isReadingAny) add(ThreadMessageActionKind.STOP_READING)
            if (hasText) {
                add(ThreadMessageActionKind.COPY)
                add(ThreadMessageActionKind.COPY_MARKDOWN)
                add(ThreadMessageActionKind.SELECT_TEXT)
                add(ThreadMessageActionKind.SHARE)
                if (!item.isStreaming && canQuote) add(ThreadMessageActionKind.QUOTE_REPLY)
                if (!item.isStreaming && canReadAloud) add(ThreadMessageActionKind.READ_ALOUD)
            }
            if (!item.isStreaming && canFork) {
                add(ThreadMessageActionKind.FORK_FROM_HERE)
                if (canForkNewWorktree) add(ThreadMessageActionKind.FORK_NEW_WORKTREE)
            }
            if (!item.isStreaming && canOperate && canPreCompactFork) {
                add(ThreadMessageActionKind.PRE_COMPACT_FORK)
            }
            if (!item.isStreaming && canOperate && canSwitchBranch) {
                add(ThreadMessageActionKind.SWITCH_BRANCH)
            }
            if (hasText) add(ThreadMessageActionKind.REPORT)
        }
    }

    /** Strips common Markdown formatting for plain-text Copy while preserving readable prose. */
    fun plainTextForCopy(markdown: String): String {
        var text = InlineMarkScanner.strip(markdown)
        text = mdLinkRegex.replace(text) { it.groupValues[1] }
        text = mdBoldRegex.replace(text) { it.groupValues[1].ifEmpty { it.groupValues[2] } }
        text = mdItalicRegex.replace(text) { it.groupValues[1].ifEmpty { it.groupValues[2] } }
        text = mdInlineCodeRegex.replace(text) { it.groupValues[1] }
        text = mdHeadingPrefixRegex.replace(text, "")
        text = mdQuotePrefixRegex.replace(text, "")
        return text.trim()
    }

    /** The beginning of a whole message, for its quote. Words that somebody selected are quoted as they are. */
    fun quoteExcerpt(text: String): String {
        val normalized = text.trim()
        return if (normalized.length > MAX_QUOTE_CHARS) normalized.take(MAX_QUOTE_CHARS).trimEnd() + "…" else normalized
    }

    fun mergeQuotedIntoDraft(existingDraft: String, quotedText: String): String {
        val normalized = quotedText.trim()
        if (normalized.isEmpty()) return existingDraft
        val quote = normalized.lines().joinToString("\n") { line -> if (line.isBlank()) ">" else "> $line" } + "\n\n"
        if (existingDraft.isBlank()) return quote
        if (existingDraft.startsWith(quote)) return existingDraft
        return quote + existingDraft
    }
}

internal fun shareThreadMessage(context: Context, text: String): Boolean = runCatching {
    val send = Intent(Intent.ACTION_SEND).apply {
        type = "text/plain"
        putExtra(Intent.EXTRA_TEXT, text)
    }
    val chooser = Intent.createChooser(send, null).apply {
        if (context !is Activity) addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
    context.startActivity(chooser)
    true
}.getOrDefault(false)

/** How a rewind or a branch switch ended. */
internal sealed interface ThreadBranchOutcome {
    data object Done : ThreadBranchOutcome

    /** [message] is the host's own words, when it sent any. [isStalePlan]: files changed after the plan was shown. */
    data class Failed(
        val message: String? = null,
        val isStalePlan: Boolean = false,
        /** Nobody knows whether the computer took the request. */
        val isUnanswered: Boolean = false,
    ) : ThreadBranchOutcome
}

/** Dispatches the 3 extended branch RPCs (`rewind_branch`, `switch_branch`, `pre_compact_fork`). */
internal class ThreadMessageBranchDispatcher(
    private val coreClient: GoatCoreClient,
    private val threadKey: String,
    private val scope: CoroutineScope,
    private val onOpenThread: ((String) -> Unit)?,
    private val onFeedback: (String) -> Unit,
) {
    private val extended: ThreadExtendedActionsClient? = coreClient as? ThreadExtendedActionsClient

    val isAvailable: Boolean
        get() = extended != null

    /** Rewinds to before [targetRunId] and sends [newText] on a new branch. With [restore] the files go back as well. */
    fun editAndResend(
        targetRunId: String,
        newText: String,
        restore: ThreadBranchRestore? = null,
        /** The same for every try of one edit, see [ThreadBranchRequests]. */
        clientRequestId: String = "crq-${UUID.randomUUID()}",
        onOutcome: (ThreadBranchOutcome) -> Unit = { report(it, "Could not rewind and resend.") },
    ) {
        val client = extended ?: return
        val cleanRun = targetRunId.trim()
        val cleanText = newText.trim()
        if (cleanRun.isEmpty() || cleanText.isEmpty()) return
        scope.launch {
            onOutcome(
                if (restore == null) outcomeOf { client.rewindThreadBranch(threadKey, cleanRun, cleanText, clientRequestId) }
                else rewindWithFiles(cleanRun, cleanText, restore, clientRequestId),
            )
        }
    }

    /**
     * The host answers a refused restore inside an accepted `rewind_branch`, and then it did not rewind either. A
     * [CoreActionResult] cannot say that, so this reads the answer itself.
     */
    private suspend fun rewindWithFiles(runId: String, text: String, restore: ThreadBranchRestore, clientRequestId: String): ThreadBranchOutcome {
        val params = JSONObject().put("targetRunId", runId).put("newText", text)
            .put("restoreCheckpointTurn", restore.checkpointTurn).put("expectedPlanHash", restore.planHash)
        return when (val answer = callBranchHost(coreClient, threadKey, "rewind_branch", params, clientRequestId)) {
            is CoreValueResult.Failure -> ThreadBranchOutcome.Failed(answer.message, isUnanswered = answer.isUnavailable || isUnanswered(answer.errorCode))
            is CoreValueResult.Success -> {
                val restored = (answer.value.optJSONObject("value") ?: answer.value).optJSONObject("checkpointRestore")
                val refusal = restored?.optJSONObject("refusal")
                // Files were asked for, so only an answer that says they went back is a success.
                if (restored?.optString("status") == "restored") ThreadBranchOutcome.Done
                else ThreadBranchOutcome.Failed(refusal?.optString("message"), refusal?.optString("reason") == "stalePlan")
            }
        }
    }

    fun switchBranch(
        targetRunId: String,
        onOutcome: (ThreadBranchOutcome) -> Unit = { report(it, "Could not switch branch.") },
    ) {
        val client = extended ?: return
        val cleanRun = targetRunId.trim()
        if (cleanRun.isEmpty()) return
        scope.launch { onOutcome(outcomeOf { client.switchThreadBranch(threadKey, cleanRun) }) }
    }

    private suspend fun outcomeOf(call: suspend () -> CoreActionResult): ThreadBranchOutcome = try {
        when (val result = call()) {
            CoreActionResult.Accepted -> ThreadBranchOutcome.Done
            is CoreActionResult.QueuedOffline -> ThreadBranchOutcome.Failed(result.message, isUnanswered = true)
            is CoreActionResult.Unavailable -> ThreadBranchOutcome.Failed(result.reason, isUnanswered = true)
            is CoreActionResult.Rejected -> ThreadBranchOutcome.Failed(result.message, isUnanswered = isUnanswered(result.reason))
        }
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        ThreadBranchOutcome.Failed(isUnanswered = true)
    }

    /** The codes for a request that left and got no answer, and for a computer behind a hub that was not reached. */
    private fun isUnanswered(code: String?): Boolean = code in setOf(RPC_OUTCOME_UNKNOWN, "unknown_outcome", "peer_unreachable", "remote_unreachable")

    private fun report(outcome: ThreadBranchOutcome, fallback: String) {
        if (outcome is ThreadBranchOutcome.Failed) onFeedback(outcome.message.orEmpty().ifBlank { fallback })
    }

    fun preCompactFork() {
        val client = extended ?: return
        scope.launch {
            try {
                val (res, createdId) = client.preCompactForkThread(threadKey)
                when (res) {
                    CoreActionResult.Accepted -> {
                        if (!createdId.isNullOrBlank()) {
                            onOpenThread?.invoke(createdId)
                        } else {
                            onFeedback("Forked compacted thread.")
                        }
                    }
                    is CoreActionResult.QueuedOffline -> onFeedback(res.message)
                    is CoreActionResult.Unavailable -> onFeedback(res.reason)
                    is CoreActionResult.Rejected -> onFeedback(res.message)
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                onFeedback("Could not compact and fork thread (${error::class.simpleName ?: "Error"}).")
            }
        }
    }
}

/** The open menu of the feed, and what was chosen in it. The feed keeps this, so a row that leaves the screen takes nothing along. */
@Stable
internal class ThreadMessageMenuState {
    /** The message whose menu is open. */
    var target by mutableStateOf<ThreadMessageActionTarget?>(null)
    var selectText by mutableStateOf<String?>(null)
    var isReporting by mutableStateOf(false)
    /** Choosing an action closes the menu and drops its target, so the versions are kept from the moment of the choice. */
    var switchOptions by mutableStateOf<List<ThreadSiblingBranchOption>>(emptyList())
    private val ownScreen = Any()

    /** Who reads aloud. The thread itself when it is known, because this state is new after the screen is built anew. */
    fun readingScreen(actions: ThreadFeedActions): Any = actions.controlCoordinator?.resolvedThreadKey ?: ownScreen
}

/** The menu of the message in the row [key], beside its button. Nothing is worked out for it before it opens. */
@Composable
internal fun ThreadMessageMenu(
    state: ThreadMessageMenuState,
    key: String,
    actions: ThreadFeedActions,
    onCopy: (String, String) -> Unit,
    reader: ThreadReadAloud = ThreadReadAloud.of(LocalContext.current),
) {
    val target = state.target?.takeIf { it.key == key } ?: return
    // The menu goes with its message, and does not open by itself when the message comes back.
    DisposableEffect(state, key) { onDispose { if (state.target?.key == key) state.target = null } }
    val context = LocalContext.current
    val branches = LocalThreadBranchControls.current
    val branchState by (branches?.state ?: NoBranchControls).collectAsStateWithLifecycle()
    val siblings = remember(target, actions) { actions.branchOptions?.invoke(target.runId) ?: actions.siblingBranches }
    val canSwitch = branchState.canUseControls && siblings.any { !it.isActive && it.targetRunId.isNotBlank() }
    val screen = state.readingScreen(actions)
    val reading by reader.state.collectAsStateWithLifecycle()
    val codeSummary = stringResource(R.string.b24m_read_aloud_code)
    val canEdit = branchState.canUseControls && branchState.editRunId(target.item.id) != null
    // The link opens a new task with the message as it was written, marks included. Only the names of its secrets stay out.
    val promptLink = remember(target) { if (target.isUser) ThreadPromptLink.linkForMessage(userMessageWords(target.item.body)) else null }
    val available = remember(target, actions, canSwitch, canEdit, branchState.messages, reading.readingKey) {
        if (target.isUser) {
            ThreadMessageActionsResolver.actionsForUserMessage(
                item = target.item.copy(runId = target.runId ?: target.item.runId),
                canOperate = actions.canOperateThread,
                canEditAndResend = canEdit,
                canSwitchBranch = canSwitch && target.item.id !in branchState.messages.steerMessageIds,
                canQuote = actions.onQuoteReply != null,
                isReadingAny = reading.readingKey != null,
                hasPromptLink = promptLink != null,
            )
        } else {
            ThreadMessageActionsResolver.actionsForAssistantMessage(
                item = target.item,
                responseText = target.rawMarkdown,
                canOperate = actions.canOperateThread,
                canFork = actions.onFork != null && !(target.runId ?: target.item.runId).isNullOrBlank(),
                canPreCompactFork = actions.onPreCompactFork != null,
                canSwitchBranch = canSwitch,
                canQuote = actions.onQuoteReply != null,
                canForkNewWorktree = actions.onForkNewWorktree != null && actions.canOperateThread,
                canReadAloud = reading.readingKey != target.key,
                isReadingAny = reading.readingKey != null,
            )
        }
    }
    val links = remember(target.rawMarkdown) { ThreadMessageLinks.of(target.rawMarkdown) }
    fun choose(kind: ThreadMessageActionKind) {
        val message = InlineMarkScanner.strip(target.rawMarkdown)
        val runId = (target.runId ?: target.item.runId)?.takeIf(String::isNotBlank)
        when (kind) {
            ThreadMessageActionKind.COPY -> onCopy(target.key, ThreadMessageActionsResolver.plainTextForCopy(message))
            ThreadMessageActionKind.COPY_MARKDOWN -> onCopy(target.key, message)
            ThreadMessageActionKind.COPY_PROMPT_LINK -> promptLink?.let { onCopy(target.key, it) }
            ThreadMessageActionKind.SELECT_TEXT -> state.selectText = message
            ThreadMessageActionKind.SHARE -> shareThreadMessage(context, message)
            ThreadMessageActionKind.QUOTE_REPLY -> actions.onQuoteReply?.invoke(ThreadMessageActionsResolver.quoteExcerpt(message))
            ThreadMessageActionKind.READ_ALOUD ->
                reader.read(screen, target.key, target.rawMarkdown, context.resources.configuration.locales[0], codeSummary)
            ThreadMessageActionKind.STOP_READING -> reader.stop()
            ThreadMessageActionKind.EDIT_AND_RESEND -> branches?.beginEdit(target.item.id, target.editText)
            ThreadMessageActionKind.SWITCH_BRANCH -> state.switchOptions = siblings
            ThreadMessageActionKind.FORK_FROM_HERE -> runId?.let { actions.onFork?.invoke(it) }
            ThreadMessageActionKind.FORK_NEW_WORKTREE -> runId?.let { actions.onForkNewWorktree?.invoke(it) }
            ThreadMessageActionKind.PRE_COMPACT_FORK -> actions.onPreCompactFork?.invoke()
            ThreadMessageActionKind.REPORT -> state.isReporting = true
        }
    }
    GoatMenu(
        expanded = available.isNotEmpty(),
        onDismissRequest = { state.target = null },
        items = available.map { kind -> GoatMenuAction(kind.name, stringResource(kind.label), { choose(kind) }, threadActionIcon(kind)) } +
            links.map { link ->
                GoatMenuAction(
                    id = link.target, title = stringResource(if (link.isPath) R.string.b22t_copy_path else R.string.b22t_copy_link),
                    onClick = { onCopy(target.key, link.target) }, icon = Icons.Outlined.Link, subtitle = link.target,
                )
            },
    )
}

/** What the menus of the feed open over it, and the end of a reading when the thread is left. */
@Composable
internal fun ThreadMessageMenuDialogs(
    state: ThreadMessageMenuState,
    actions: ThreadFeedActions,
    reader: ThreadReadAloud = ThreadReadAloud.of(LocalContext.current),
) {
    val context = LocalContext.current
    val branches = LocalThreadBranchControls.current
    val branchState by (branches?.state ?: NoBranchControls).collectAsStateWithLifecycle()
    val screen = state.readingScreen(actions)
    val reading by reader.state.collectAsStateWithLifecycle()
    val readFailed = stringResource(R.string.b24m_read_aloud_failed)
    // Turning the phone builds the screen anew, and the reading goes on.
    DisposableEffect(reader, screen) { onDispose { if ((context as? Activity)?.isChangingConfigurations != true) reader.leave(screen) } }
    LaunchedEffect(reading.failedKey) {
        if (reading.failedKey == null) return@LaunchedEffect
        Toast.makeText(context, readFailed, Toast.LENGTH_LONG).show()
        reader.failureShown()
    }

    state.selectText?.let { raw -> ThreadSelectTextSheet(text = raw, onDismiss = { state.selectText = null }) }

    if (state.isReporting) ReportAiOutputDialog(onDismiss = { state.isReporting = false })

    // A turn that starts closes the list for good, so it does not come back by itself when the turn ends.
    LaunchedEffect(branchState.canUseControls) { if (!branchState.canUseControls) state.switchOptions = emptyList() }
    if (state.switchOptions.isNotEmpty() && branchState.canUseControls) {
        ThreadSwitchBranchSheet(
            branches = state.switchOptions,
            onSelectRun = { runId ->
                state.switchOptions = emptyList()
                branches?.switchBranch(runId)
            },
            onDismiss = { state.switchOptions = emptyList() },
        )
    }
}

private val NoBranchControls = MutableStateFlow(ThreadBranchUiState())

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ThreadSelectTextSheet(
    text: String,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.screen,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(bottom = 24.dp),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 20.dp, end = 8.dp, bottom = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = stringResource(R.string.b33_select_text),
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                TextButton(
                    onClick = onDismiss,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(stringResource(R.string.action_done), style = MaterialTheme.typography.labelLarge, color = colors.foreground)
                }
            }
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            SelectionContainer(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 20.dp, vertical = 16.dp)
                    .semantics { contentDescription = "Message text" },
            ) {
                Text(text = text, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ThreadSwitchBranchSheet(
    branches: List<ThreadSiblingBranchOption>,
    onSelectRun: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.screen,
    ) {
        Column(modifier = Modifier.fillMaxWidth().padding(bottom = 20.dp)) {
            Text(
                text = stringResource(R.string.b23_branch_switch),
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.SemiBold,
                color = colors.foreground,
                modifier = Modifier
                    .padding(horizontal = 20.dp, vertical = 10.dp)
                    .semantics { heading() },
            )
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            branches.forEachIndexed { idx, branch ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .clickable(enabled = !branch.isActive, role = Role.Button) {
                            onSelectRun(branch.targetRunId)
                        }
                        .padding(horizontal = 20.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.AccountTree,
                        contentDescription = null,
                        tint = if (branch.isActive) colors.foreground else colors.foregroundMuted,
                        modifier = Modifier.size(18.dp),
                    )
                    Text(
                        text = if (branch.isActive) "${branch.label} (active)" else branch.label,
                        style = MaterialTheme.typography.bodyLarge,
                        color = if (branch.isActive) colors.foregroundMuted else colors.foreground,
                    )
                }
                if (idx < branches.lastIndex) {
                    HorizontalDivider(
                        thickness = GoatTokens.BorderWidth,
                        color = colors.divider,
                        modifier = Modifier.padding(horizontal = 20.dp),
                    )
                }
            }
        }
    }
}

private fun threadActionIcon(action: ThreadMessageActionKind): ImageVector = when (action) {
    ThreadMessageActionKind.COPY -> Icons.Outlined.ContentCopy
    ThreadMessageActionKind.COPY_MARKDOWN -> Icons.Outlined.Code
    ThreadMessageActionKind.COPY_PROMPT_LINK -> Icons.Outlined.Link
    ThreadMessageActionKind.SELECT_TEXT -> Icons.Outlined.SelectAll
    ThreadMessageActionKind.SHARE -> Icons.Outlined.Share
    ThreadMessageActionKind.QUOTE_REPLY -> Icons.Outlined.FormatQuote
    ThreadMessageActionKind.READ_ALOUD -> Icons.AutoMirrored.Outlined.VolumeUp
    ThreadMessageActionKind.STOP_READING -> Icons.Outlined.Stop
    ThreadMessageActionKind.EDIT_AND_RESEND -> Icons.Outlined.Edit
    ThreadMessageActionKind.SWITCH_BRANCH -> Icons.Outlined.AccountTree
    ThreadMessageActionKind.FORK_FROM_HERE, ThreadMessageActionKind.FORK_NEW_WORKTREE -> Icons.AutoMirrored.Outlined.CallSplit
    ThreadMessageActionKind.PRE_COMPACT_FORK -> Icons.Outlined.Compress
    ThreadMessageActionKind.REPORT -> Icons.Outlined.Flag
}
