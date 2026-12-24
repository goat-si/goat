package si.goat.mobile.features.bots.work

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.pool.BotHostStatus
import si.goat.mobile.features.bots.pool.BotHostStatusStore
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.settings.bot.AutomationPillButton
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.board.BoardHandoffClient
import si.goat.mobile.features.threads.board.BoardPeekState
import si.goat.mobile.features.threads.board.BoardPeekSummary
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.MobileWireBoardProjector
import si.goat.mobile.features.threads.board.ThreadBoardHandoff
import si.goat.mobile.features.threads.board.ThreadBoardHandoffViewModel
import java.util.UUID

/** The open bot chat's work controller, shared by the dock above the composer and the Home sheet. */
internal val LocalBotWorkController = staticCompositionLocalOf<BotWorkStallAndApiController?> { null }

/** Opens the board handoff of one worker; null where the chat cannot show it. */
internal val LocalBotBoardHandoffOpener = staticCompositionLocalOf<((BotHandoffWorker) -> Unit)?> { null }

/** A bot's worker on the bot's own machine. [hostEnvironmentId] is where its board lives. */
internal data class BotHandoffWorker(val hostEnvironmentId: String, val threadId: String, val title: String)

@Composable
internal fun rememberBotWorkEntry(environmentId: String?, botId: String?): BotWorkLiveEntry? {
    val flow = remember(environmentId, botId) { BotWorkLiveStore.observe(environmentId, botId) }
    val initial = remember(environmentId, botId) { BotWorkLiveStore.current(environmentId, botId) }
    val entry by flow.collectAsStateWithLifecycle(initialValue = initial)
    return entry
}

/** Null until the bot's host is directly connected. */
@Composable
internal fun rememberBotWorkController(environmentId: String?, botId: String?): BotWorkStallAndApiController? {
    val host = LocalRichContentScope.current?.host
    val entry = rememberBotWorkEntry(environmentId, botId)
    val hostEnvironmentId = entry?.hostEnvironmentId
    val scope = rememberCoroutineScope()
    val controller = remember(host, hostEnvironmentId, botId) {
        val rpc = host as? LiveViewHostRpc
        if (rpc == null || hostEnvironmentId == null || botId == null) {
            null
        } else {
            BotWorkStallAndApiController(
                botId = botId,
                environmentId = hostEnvironmentId,
                extendedActions = host as? ThreadExtendedActionsClient,
                liveRpc = rpc,
                scope = scope,
                scopeThreadId = { HostScopedThreadId.format(hostEnvironmentId, it) },
            )
        }
    }
    LaunchedEffect(controller) { controller?.refreshWork() }
    LaunchedEffect(controller, entry) { entry?.let { controller?.applyLive(it) } }
    return controller
}

/** Stalled work above the composer (apps/web/src/bot-home/BotStallDock.tsx). */
@Composable
internal fun BotStallDockHost(controller: BotWorkStallAndApiController?, onOpenTask: ((StalledBotWorkItem) -> Unit)?) {
    if (controller == null) return
    val status = rememberBotHostStatus(controller.environmentId)
    // A connected computer sends its status first. Until then nothing says that it lacks the ledger or the stop.
    if (status?.stallAlerts == false) return
    val state by controller.state.collectAsStateWithLifecycle()
    BotStallDock(
        state = state,
        onWaitStall = controller::waitOnStalledWork,
        onStopStall = controller::stopStalledWork,
        canStop = status?.stallStop != false,
        onOpenTask = onOpenTask,
    )
}

@Composable
private fun rememberBotHostStatus(environmentId: String?): BotHostStatus? {
    val statuses by BotHostStatusStore.statuses.collectAsStateWithLifecycle()
    return statuses[environmentId]
}

/** Home sheet section: board handoffs of the bot's workers, stalled work and the read-only Bot API status. */
@Composable
internal fun BotHomeWorkSection() {
    val controller = LocalBotWorkController.current ?: return
    val state by controller.state.collectAsStateWithLifecycle()
    LaunchedEffect(controller) { controller.refreshAll() }
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        BotHandoffCard(controller.environmentId, state.workers)
        BotWorkStallAndApiUi(
            state = state,
            onRefresh = controller::refreshAll,
            onWaitStall = controller::waitOnStalledWork,
            onStopStall = controller::stopStalledWork,
            canStop = rememberBotHostStatus(controller.environmentId)?.stallStop != false,
        )
    }
}

@Composable
private fun BotHandoffCard(hostEnvironmentId: String?, allWorkers: List<BotWorkWorker>) {
    val open = LocalBotBoardHandoffOpener.current ?: return
    val client = LocalRichContentScope.current?.host as? GoatCoreClient ?: return
    if (hostEnvironmentId == null || allWorkers.isEmpty()) return
    // Work rows include workers on other machines. Join takes only threads the bot's own host has.
    val localWorkers = remember(client, hostEnvironmentId, allWorkers) {
        client.workspace.map { workspace ->
            val local = workspace.threads.filter { it.environmentId == hostEnvironmentId }
                .mapTo(HashSet()) { LiveGoatBotFullSupport.stripRawThreadId(it.id) }
            allWorkers.filter { it.threadId in local }
        }.distinctUntilChanged()
    }
    val workers by localWorkers.collectAsStateWithLifecycle(initialValue = emptyList())
    if (workers.isEmpty()) return
    val colors = GoatTheme.colors
    val details = stringResource(R.string.w11f_board_handoff_details)
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
    ) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                text = stringResource(R.string.w11f_board_title),
                style = MaterialTheme.typography.titleSmall,
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            workers.forEachIndexed { index, worker ->
                if (index > 0) HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = worker.title,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    AutomationPillButton(
                        label = details,
                        accessibilityLabel = "$details, ${worker.title}",
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                        onClick = { open(BotHandoffWorker(hostEnvironmentId, worker.threadId, worker.title)) },
                    )
                }
            }
        }
    }
}

/** Full-screen board handoff of [worker] over the bot chat (RN MobileBotWork.tsx:935-939). */
@Composable
internal fun BotBoardHandoffDialog(
    worker: BotHandoffWorker,
    snapshot: GoatBotFullSnapshot?,
    onClose: () -> Unit,
    onOpenThread: (environmentId: String, threadId: String) -> Unit,
) {
    val host = LocalRichContentScope.current?.host
    val rpc = host as? LiveViewHostRpc ?: return
    val boardThreadId = snapshot?.let { it.chatTabs.firstOrNull()?.threadId ?: it.activeThreadId }
        ?.let(LiveGoatBotFullSupport::stripRawThreadId) ?: return
    val canOperate = snapshot.isOnline && snapshot.refusedBy == null
    val store = remember(worker, boardThreadId, rpc) { ViewModelStore() }
    DisposableEffect(store) { onDispose { store.clear() } }
    val viewModel = remember(store) {
        val titles = (host as? GoatCoreClient)?.workspace?.value?.threads.orEmpty()
            .filter { it.environmentId == worker.hostEnvironmentId }
            .associate { LiveGoatBotFullSupport.stripRawThreadId(it.id) to it.title }
        val factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST") // This private store holds only ThreadBoardHandoffViewModel.
            override fun <T : ViewModel> create(modelClass: Class<T>): T = ThreadBoardHandoffViewModel(
                client = LiveBoardHandoffClient(rpc),
                environmentId = worker.hostEnvironmentId,
                boardThreadId = boardThreadId,
                boardTitle = snapshot.botName,
                threadId = worker.threadId,
                canOperate = canOperate,
                threadTitles = titles,
            ) as T
        }
        ViewModelProvider(store, factory)[ThreadBoardHandoffViewModel::class.java]
    }
    LaunchedEffect(viewModel, canOperate) { viewModel.updateCanOperate(canOperate) }
    Dialog(
        onDismissRequest = onClose,
        properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
        Surface(modifier = Modifier.fillMaxSize(), color = GoatTheme.colors.screen, tonalElevation = 0.dp) {
            ThreadBoardHandoff(
                viewModel = viewModel,
                onBack = onClose,
                onOpenThread = onOpenThread,
                modifier = Modifier.windowInsetsPadding(WindowInsets.safeDrawing),
            )
        }
    }
}

/** Board reads and the person's join_thread over board_action (RN useMobileBoard.ts readBoardPeek, runBoardWrite). */
internal class LiveBoardHandoffClient(private val rpc: LiveViewHostRpc) : BoardHandoffClient {
    override suspend fun readPeek(environmentId: String, boardThreadId: String): BoardPeekState {
        val boardId = "brd_$boardThreadId"
        val summaryAnswer = when (val res = action(environmentId, JSONObject().put("action", "summary").put("boardId", boardId))) {
            is CoreValueResult.Success -> res.value
            is CoreValueResult.Failure -> return BoardPeekState.Error(res.message)
        }
        // The bot has no board yet.
        val summary = MobileWireBoardProjector.decodeSummaryMeta(summaryAnswer.optJSONObject("summary"))
            ?: return BoardPeekState.Ready(summary = null, plan = null, members = emptyList())
        val input = JSONObject().put("boardId", boardId)
        val plan = when (val res = action(environmentId, JSONObject().put("action", "plan_read").put("input", input))) {
            is CoreValueResult.Success -> res.value.optJSONObject("result")?.optJSONObject("plan")
            is CoreValueResult.Failure -> return BoardPeekState.Error(res.message)
        }
        val members = when (val res = action(environmentId, JSONObject().put("action", "members").put("input", input))) {
            is CoreValueResult.Success -> res.value.optJSONObject("result")?.optJSONArray("members")
            is CoreValueResult.Failure -> return BoardPeekState.Error(res.message)
        }
        return BoardPeekState.Ready(
            summary = BoardPeekSummary(readOnly = summary.readOnly, tombstoned = summary.tombstoned),
            plan = MobileWireBoardProjector.decodePlan(plan, summary.readOnly, summary.tombstoned),
            members = MobileWireBoardProjector.decodeMemberships(members),
        )
    }

    override suspend fun joinThread(environmentId: String, boardThreadId: String, threadId: String): BoardWriteResult {
        val join = JSONObject().put("action", "join_thread").put("boardId", "brd_$boardThreadId").put("threadId", threadId)
        return when (val res = action(environmentId, join)) {
            is CoreValueResult.Success -> BoardWriteResult.Ok
            is CoreValueResult.Failure -> BoardWriteResult.Refused(res.errorCode ?: "unavailable", res.message)
        }
    }

    private suspend fun action(environmentId: String, action: JSONObject): CoreValueResult<JSONObject> {
        val params = JSONObject().put("action", action)
        return when (val res = rpc.performLiveViewRpc(environmentId, "board_action", params, "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull()
                val answer = root?.optJSONObject("boardAction") ?: root?.optJSONObject("value")?.optJSONObject("boardAction")
                if (answer == null) CoreValueResult.Failure("Malformed board response.") else CoreValueResult.Success(answer)
            }
        }
    }
}
