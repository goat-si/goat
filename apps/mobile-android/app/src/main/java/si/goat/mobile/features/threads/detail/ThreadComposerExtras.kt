package si.goat.mobile.features.threads.detail

import android.content.Context
import android.net.Uri
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.io.File
import java.util.UUID
import kotlin.math.roundToInt
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.accountIn
import si.goat.mobile.features.threads.resolveLiveThreadRuntime

/** Sends one request about this thread to the machine that owns it. */
internal suspend fun callThreadHost(coreClient: GoatCoreClient, threadKey: String, method: String, params: JSONObject, namesThread: Boolean = true): CoreValueResult<JSONObject> {
    val rpc = coreClient as? LiveViewHostRpc ?: return CoreValueResult.Failure("This action requires a connected host.", isUnavailable = true)
    val scoped = HostScopedThreadId.parse(threadKey)
    val (transport, machine) = ThreadRequestWireParser.resolveFleetTransportAndMachine(coreClient, scoped.environmentId.ifBlank { null })
    if (namesThread) params.put("threadId", scoped.threadId)
    machine?.let { params.put("machine", it) }
    return when (val result = rpc.performLiveViewRpc(transport, method, params, "crq-${UUID.randomUUID()}")) {
        is CoreValueResult.Failure -> result
        is CoreValueResult.Success -> CoreValueResult.Success(runCatching { JSONObject(result.value) }.getOrNull() ?: JSONObject())
    }
}

/** How full the context is, beside the attach button. Hidden until the thread reported it. */
@Composable
internal fun ThreadContextRing(coreClient: GoatCoreClient, threadKey: String, onOpen: () -> Unit) {
    val source = remember(coreClient, threadKey) { ThreadContextUsageSource(coreClient, threadKey) }
    LaunchedEffect(source) { source.loadStored() }
    val usage by remember(source) { source.observe() }.collectAsStateWithLifecycle(initialValue = null)
    val fraction = usage?.fraction ?: return
    val label = stringResource(R.string.b22t_context_used, (fraction * 100).roundToInt())
    val colors = GoatTheme.colors
    CircularProgressIndicator(
        progress = { fraction.coerceIn(0f, 1f) },
        color = if (fraction >= 0.9f) colors.warning else colors.foregroundMuted,
        trackColor = colors.border, strokeWidth = 2.dp, gapSize = 0.dp,
        modifier = Modifier.workLogPressable(onTap = onOpen, onLongPress = null).padding(horizontal = 6.dp, vertical = 14.dp).size(16.dp)
            .semantics { contentDescription = label }.testTag("thread_context_ring"),
    )
}

/** Why the chosen model cannot take a message, or null. A model the list does not know stays allowed. */
internal fun unavailableModel(state: ThreadUiState): ComposerModelOption? = ComposerModelOption.resolve(
    state.availableModels, state.composerSelection.modelId, state.composerSelection.providerInstanceId,
)?.accountIn(state.composerSelection)?.takeIf { it.isUnavailable }

/**
 * The apps the running agent may control, with the way to end that. A phone may not revoke one app (host-ws
 * phone_policy.rs:761-768), only stop computer use on the whole computer, so the person confirms that first.
 */
@Composable
internal fun ThreadComputerUseGrantSlot(
    coreClient: GoatCoreClient, threadKey: String, isActive: Boolean, canOperateThread: Boolean, turnEpoch: Any?, onProblem: (String) -> Unit,
    /** The newest computer use call. An app the person allowed or took back on the computer changes the list between two of them. */
    newestUse: String? = null,
) {
    var apps by remember(coreClient, threadKey) { mutableStateOf<List<String>>(emptyList()) }
    var confirming by remember(coreClient, threadKey) { mutableStateOf(false) }
    var busy by remember(coreClient, threadKey) { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(coreClient, threadKey, isActive, turnEpoch) {
        confirming = false
        apps = if (!isActive) emptyList() else {
            (callThreadHost(coreClient, threadKey, "list_computer_use_apps", JSONObject()) as? CoreValueResult.Success)?.let { grantedApps(it.value) }.orEmpty()
        }
    }
    suspend fun reload() {
        (callThreadHost(coreClient, threadKey, "list_computer_use_apps", JSONObject()) as? CoreValueResult.Success)?.let { apps = grantedApps(it.value) }
    }
    val active by rememberUpdatedState(isActive)
    LaunchedEffect(coreClient, threadKey, newestUse) {
        if (newestUse == null || !active) return@LaunchedEffect
        delay(COMPUTER_USE_RELOAD_DELAY_MS) // Calls come in quick succession.
        reload()
    }
    // The computer says so at once when somebody ends or resumes computer use on it.
    LaunchedEffect(coreClient, threadKey) {
        observeComputerUseStopped(coreClient, threadKey).collect { isStopped ->
            if (isStopped) {
                apps = emptyList()
                confirming = false
            } else if (active) reload()
        }
    }
    if (apps.isEmpty()) return
    ThreadNoticeCard(Modifier.testTag("thread_computer_use_grant")) {
        NoticeTitle(stringResource(R.string.b22t_computer_use_active))
        NoticeText(if (confirming) stringResource(R.string.b22t_computer_use_end_detail) else apps.joinToString(", "))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (confirming) GoatPillButton(stringResource(R.string.action_cancel), enabled = !busy, onClick = { confirming = false })
            GoatPillButton(stringResource(R.string.b22t_computer_use_end), enabled = canOperateThread && !busy, destructive = confirming, onClick = {
                if (!confirming) { confirming = true; return@GoatPillButton }
                busy = true
                scope.launch {
                    when (val result = callThreadHost(coreClient, threadKey, "stop_computer_use", JSONObject(), namesThread = false)) {
                        is CoreValueResult.Success -> apps = emptyList()
                        is CoreValueResult.Failure -> onProblem(result.message)
                    }
                    busy = false
                }
            })
        }
    }
}

private const val COMPUTER_USE_RELOAD_DELAY_MS = 1_000L

/** Each word of the thread's computer on whether computer use is stopped there. */
@OptIn(ExperimentalCoroutinesApi::class)
internal fun observeComputerUseStopped(coreClient: GoatCoreClient, threadKey: String): Flow<Boolean> {
    val environmentId = HostScopedThreadId.parse(threadKey).environmentId
    return coreClient.workspace.map { resolveLiveThreadRuntime(coreClient) }.distinctUntilChanged().flatMapLatest { runtime ->
        if (runtime == null) emptyFlow() else callbackFlow {
            val route = runtime.frames.registerComputerUseStateListener { transport, frame ->
                val node = frame.optJSONObject("machine")?.optString("nodeId")?.trim().orEmpty()
                val sender = if (node.isEmpty()) transport else LiveGoatCoreClientProjections.canonicalizeMachineNodeId(node, runtime.frames.localNodeIdToEnvironmentIdSnapshot()) ?: node
                if (sender == environmentId && frame.has("emergencyStopped")) trySend(frame.optBoolean("emergencyStopped"))
            }
            awaitClose { route.close() }
        }
    }
}

internal fun newestComputerUse(items: List<ThreadFeedItem>): String? =
    items.firstOrNull { it.toolCall != null && resolveWorkLogGlyph(it) == WorkLogMicroGlyphKind.COMPUTER }?.id

internal fun grantedApps(root: JSONObject): List<String> {
    val list = (root.optJSONObject("computerUseApps") ?: root).optJSONArray("apps") ?: return emptyList()
    return (0 until list.length()).mapNotNull { index ->
        val entry = list.optJSONObject(index)
        (entry?.optString("app") ?: list.optString(index)).trim().ifEmpty { null }
    }.distinct()
}

/** Stands in for the composer in a subagent the provider runs itself: it takes no messages (RN `ProviderSubagentBar.tsx`). */
@Composable
internal fun ThreadProviderSubagentBar(modelLabel: String, status: String, onOpenParent: (() -> Unit)?) {
    ThreadNoticeCard(Modifier.padding(bottom = 8.dp).testTag("thread_provider_subagent_bar")) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            androidx.compose.foundation.layout.Column(Modifier.weight(1f)) {
                NoticeTitle(modelLabel)
                NoticeText(stringResource(R.string.b22t_runs_on_its_own, status))
            }
            if (onOpenParent != null) GoatPillButton(stringResource(R.string.b22t_open_parent), onClick = onOpenParent)
        }
    }
}

/** The parent to open from a provider's own subagent, or null when this thread takes messages. */
internal data class ProviderSubagentThread(val parentThreadKey: String?)

internal fun providerSubagentThread(coreClient: GoatCoreClient, threadKey: String, canOperateThread: Boolean): ProviderSubagentThread? {
    if (canOperateThread) return null
    val meta = (coreClient as? ThreadsListClient)?.threadsListMetadata?.value?.get(threadKey)?.takeIf { it.isSubagent } ?: return null
    if (meta.isRemoteMachine) return null
    val scoped = HostScopedThreadId.parse(threadKey)
    val parent = coreClient.workspace.value.threads.firstOrNull { it.id == threadKey }?.parentThreadId ?: return ProviderSubagentThread(null)
    return ProviderSubagentThread(HostScopedThreadId.parse(parent, scoped.environmentId).compositeId)
}

/** Takes a very long pasted text out of the message; true when it was attached as a file. */
internal val LocalComposerLongPaste = staticCompositionLocalOf<((String) -> Boolean)?> { null }

/** Pasted text over 32 KB becomes a file (RN `textPaste.ts:1`). */
internal object ThreadLongPaste {
    const val THRESHOLD_BYTES = 32 * 1024

    /** The text that was put into [before] at once, when it is long enough to be a file. */
    fun insertedText(before: String, after: String): String? {
        if (after.length - before.length < THRESHOLD_BYTES / 4) return null
        val prefix = before.commonPrefixWith(after).length
        val suffix = before.substring(prefix).commonSuffixWith(after.substring(prefix)).length
        val inserted = after.substring(prefix, after.length - suffix)
        return inserted.takeIf { it.toByteArray(Charsets.UTF_8).size > THRESHOLD_BYTES }
    }

    fun save(context: Context, text: String, existingNames: Collection<String>): ComposerAttachment? = runCatching {
        val directory = File(context.noBackupFilesDir, ThreadComposerPasteController.DIRECTORY_NAME).apply { mkdirs() }
        val id = UUID.randomUUID().toString()
        val file = File(directory, id).apply { writeText(text, Charsets.UTF_8) }
        val name = generateSequence(1) { it + 1 }.map { if (it == 1) "pasted-text.txt" else "pasted-text-$it.txt" }.first { it !in existingNames }
        ComposerAttachment(
            id = "att-paste-$id", name = name, kind = AttachmentKind.FILE, sizeLabel = "${(file.length() + 1023) / 1024} KB",
            uriString = Uri.fromFile(file).toString(), mimeType = "text/plain", sizeBytes = file.length(),
        )
    }.getOrNull()
}

/** Forks at the end of [runId] into a worktree of its own (`fork_thread` with `worktree`). */
internal suspend fun forkIntoNewWorktree(coreClient: GoatCoreClient, threadKey: String, runId: String): Pair<CoreActionResult, String?> {
    val params = JSONObject().put("runId", runId).put("worktree", JSONObject().put("includeUncommitted", true))
    return when (val result = callThreadHost(coreClient, threadKey, "fork_thread", params)) {
        is CoreValueResult.Failure -> (if (result.isUnavailable) CoreActionResult.Unavailable(result.message) else CoreActionResult.Rejected(result.message)) to null
        is CoreValueResult.Success -> CoreActionResult.Accepted to result.value.optString("threadId").trim().ifEmpty { null }?.let {
            HostScopedThreadId.format(HostScopedThreadId.parse(threadKey).environmentId, it)
        }
    }
}
