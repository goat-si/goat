package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale
import java.util.UUID
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.bot.AutomationPillButton
import si.goat.mobile.features.threads.ChatApprovalBinding
import si.goat.mobile.features.threads.CheckpointRestoreResult
import si.goat.mobile.features.threads.CodexHookStateUpdateSpec
import si.goat.mobile.features.threads.CodexHooksRequestSpec
import si.goat.mobile.features.threads.ExtendedThreadOperationsClient
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadLocationResult

data class CodexHookItem(
    val hookId: String,
    val name: String,
    val enabled: Boolean,
    val trustedHash: String? = null,
)

data class ArtifactRenderSession(
    val renderUrl: String,
    val expiresAt: Long,
    val artifactId: String,
    val version: Int,
    val frameGeneration: Long,
    val bridgeHandle: String? = null,
)

data class DesktopAppSummary(
    val id: String,
    val name: String,
    val running: Boolean,
    val frontmost: Boolean,
    val alwaysAllowed: Boolean,
    val iconUrl: String? = null,
)

data class ThreadExtendedControlsUiState(
    val checkpointPlan: CheckpointRestoreResult? = null,
    val lastRedoId: String? = null,
    val codexHooks: List<CodexHookItem> = emptyList(),
    val locatedMachine: ThreadLocationResult? = null,
    val lastArtifactRender: ArtifactRenderSession? = null,
    val desktopApps: List<DesktopAppSummary> = emptyList(),
    val desktopAppsUnavailableReason: String? = null,
    val resolvedSurfaceIcons: Map<String, String> = emptyMap(),
    val busy: Boolean = false,
    val statusMessage: String? = null,
    val errorMessage: String? = null,
)

/**
 * Pure closed-schema wire codecs for `U-P1-6` phone-allowed thread-context RPCs:
 * `artifact_render_open`, `list_desktop_apps`, and `surface_icon_url`
 * (`crates/goat2-contracts/src/artifact.rs:297-335`, `desktop_apps.rs`, `client_frame_workspace_turns.rs:327`).
 */
object ThreadExtendedControlsCodec {
    private val ICON_HASH_REGEX = Regex("^[0-9a-f]{64}$")
    private const val MAX_ID_LEN = 256

    private fun validId(raw: String?): String? {
        val t = raw?.trim().orEmpty()
        if (t.isEmpty() || t.length > MAX_ID_LEN) return null
        if (t.any { it.isISOControl() || it.isWhitespace() }) return null
        return t
    }

    /** Mobile shells always pass `shell: { kind: "mobile" }` with NO `origin` (`artifact.rs:297-304`). */
    fun artifactRenderOpenParams(
        artifactId: String,
        version: Int? = null,
        storageBridge: Boolean = false,
    ): JSONObject? {
        val aid = validId(artifactId) ?: return null
        if (version != null && version <= 0) return null
        return JSONObject()
            .put("artifactId", aid)
            .put("shell", JSONObject().put("kind", "mobile"))
            .apply {
                version?.let { put("version", it) }
                if (storageBridge) put("capabilities", JSONObject().put("storage", true))
            }
    }

    fun listDesktopAppsParams(threadId: String? = null): JSONObject {
        val cleanTid = threadId?.trim()?.takeIf { it.isNotEmpty() }
            ?.let { validId(HostScopedThreadId.parse(it).threadId) }
        return JSONObject().apply { cleanTid?.let { put("threadId", it) } }
    }

    fun surfaceIconUrlParams(iconHash: String): JSONObject? {
        val clean = iconHash.trim().lowercase()
        if (!ICON_HASH_REGEX.matches(clean)) return null
        return JSONObject().put("iconHash", clean)
    }

    fun parseCodexHooks(root: JSONObject): List<CodexHookItem> {
        val container = root.optJSONObject("codexHooks") ?: root.optJSONObject("value") ?: root
        val arr = container.optJSONArray("hooks") ?: JSONArray()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val id = obj.optString("hookId", "").trim().ifEmpty { obj.optString("id", "").trim() }
                if (id.isEmpty()) continue
                add(
                    CodexHookItem(
                        hookId = id,
                        name = obj.optString("name", "").trim().ifEmpty { id },
                        enabled = obj.optBoolean("enabled", false),
                        trustedHash = obj.optString("trustedHash", "").trim().ifEmpty { null },
                    ),
                )
            }
        }
    }

    fun parseArtifactRender(root: JSONObject): ArtifactRenderSession? {
        val container = root.optJSONObject("artifactRender")
            ?: root.optJSONObject("value")?.optJSONObject("artifactRender")
            ?: root
        val url = container.optString("renderUrl", "").trim().ifEmpty { return null }
        val aid = container.optString("artifactId", "").trim().ifEmpty { return null }
        return ArtifactRenderSession(
            renderUrl = url,
            expiresAt = container.optLong("expiresAt", 0L),
            artifactId = aid,
            version = container.optInt("version", 1),
            frameGeneration = container.optLong("frameGeneration", 0L),
            bridgeHandle = container.optString("bridgeHandle", "").trim().ifEmpty { null },
        )
    }

    fun parseDesktopApps(root: JSONObject): Pair<List<DesktopAppSummary>, String?> {
        val container = root.optJSONObject("desktopApps")
            ?: root.optJSONObject("value")?.optJSONObject("desktopApps")
            ?: root
        val reason = container.optString("unavailableReason", "").trim().ifEmpty { null }
        val arr = container.optJSONArray("apps") ?: JSONArray()
        val apps = buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val id = obj.optString("id", "").trim().ifEmpty { continue }
                val name = obj.optString("name", "").trim().ifEmpty { id }
                add(
                    DesktopAppSummary(
                        id = id,
                        name = name,
                        running = obj.optBoolean("running", false),
                        frontmost = obj.optBoolean("frontmost", false),
                        alwaysAllowed = obj.optBoolean("alwaysAllowed", false),
                        iconUrl = obj.optString("iconUrl", "").trim().ifEmpty { null },
                    ),
                )
            }
        }
        return apps to reason
    }

    fun parseSurfaceIconUrl(root: JSONObject): String? {
        val container = root.optJSONObject("value") ?: root
        return container.optString("assetUrl", "").trim()
            .ifEmpty { container.optString("iconUrl", "").trim() }
            .ifEmpty { container.optString("url", "").trim() }
            .ifEmpty { null }
    }
}

/**
 * Controller wiring Beta .18 thread extended RPCs (`U-P0-8`: `checkpoint_restore`, `checkpoint_redo`,
 * `codex_hooks`, `rewind_branch`, `pre_compact_fork`, `send_chat_approval`, `locate_thread`,
 * `open_machine`) and `U-P1-6` (`artifact_render_open`, `list_desktop_apps`, `surface_icon_url`).
 */
internal class ThreadExtendedControlsController(
    private val threadId: String,
    private val environmentId: String?,
    private val extendedOps: ExtendedThreadOperationsClient?,
    private val extendedActions: ThreadExtendedActionsClient?,
    private val liveRpc: LiveViewHostRpc?,
    private val scope: CoroutineScope,
    private val onOpenThread: ((String) -> Unit)? = null,
    private val localeProvider: () -> Locale = { Locale.getDefault() },
) {
    private val _state = MutableStateFlow(ThreadExtendedControlsUiState())
    val state: StateFlow<ThreadExtendedControlsUiState> = _state.asStateFlow()

    private fun isKo(): Boolean = GoatTokens.isKoreanLocale(localeProvider())

    fun previewCheckpointRestore(checkpointId: String) {
        val ops = extendedOps ?: return
        runOp {
            when (val res = ops.checkpointRestore(threadId, checkpointId, dryRun = true, expectedPlanHash = null)) {
                is CoreValueResult.Success -> _state.update {
                    it.copy(
                        checkpointPlan = res.value,
                        errorMessage = null,
                        statusMessage = if (isKo()) "체크포인트 복원 미리보기가 준비되었습니다." else "Checkpoint restore plan ready.",
                    )
                }
                is CoreValueResult.Failure -> setError(res.message)
            }
        }
    }

    fun confirmCheckpointRestore(checkpointId: String) {
        val ops = extendedOps ?: return
        val planHash = _state.value.checkpointPlan?.planHash ?: run {
            setError(if (isKo()) "먼저 복원 미리보기를 실행하세요." else "Run dry-run preview before restoring.")
            return
        }
        runOp {
            when (val res = ops.checkpointRestore(threadId, checkpointId, dryRun = false, expectedPlanHash = planHash)) {
                is CoreValueResult.Success -> _state.update {
                    it.copy(
                        checkpointPlan = res.value,
                        lastRedoId = res.value.redoId ?: it.lastRedoId,
                        errorMessage = null,
                        statusMessage = if (isKo()) "체크포인트를 복원했습니다." else "Checkpoint restored.",
                    )
                }
                is CoreValueResult.Failure -> setError(res.message)
            }
        }
    }

    fun redoLastCheckpoint() {
        val ops = extendedOps ?: return
        val redoId = _state.value.lastRedoId ?: return
        runOp {
            when (val res = ops.checkpointRedo(threadId, redoId)) {
                is CoreValueResult.Success -> _state.update {
                    it.copy(
                        lastRedoId = res.value.redoId,
                        errorMessage = null,
                        statusMessage = if (isKo()) "체크포인트 복원을 다시 적용했습니다." else "Checkpoint redo applied.",
                    )
                }
                is CoreValueResult.Failure -> setError(res.message)
            }
        }
    }

    fun loadCodexHooks(forceRefresh: Boolean = false) {
        val ops = extendedOps ?: return
        runOp {
            val req = CodexHooksRequestSpec.List(threadId = threadId, forceRefresh = forceRefresh)
            when (val res = ops.codexHooks(environmentId, req)) {
                is CoreValueResult.Success -> _state.update {
                    it.copy(codexHooks = ThreadExtendedControlsCodec.parseCodexHooks(res.value), errorMessage = null)
                }
                is CoreValueResult.Failure -> setError(res.message)
            }
        }
    }

    fun toggleCodexHook(hookId: String, enabled: Boolean, trustedHash: String? = null) {
        val ops = extendedOps ?: return
        runOp {
            val update = CodexHookStateUpdateSpec(hookId = hookId, trustedHash = trustedHash, enabled = enabled)
            val req = CodexHooksRequestSpec.Update(threadId = threadId, updates = listOf(update))
            when (val res = ops.codexHooks(environmentId, req)) {
                is CoreValueResult.Success -> _state.update { current ->
                    val parsed = ThreadExtendedControlsCodec.parseCodexHooks(res.value)
                    val next = if (parsed.isNotEmpty()) parsed else current.codexHooks.map {
                        if (it.hookId == hookId) it.copy(enabled = enabled) else it
                    }
                    current.copy(codexHooks = next, errorMessage = null)
                }
                is CoreValueResult.Failure -> setError(res.message)
            }
        }
    }

    fun rewindBranch(targetRunId: String, newText: String? = null) {
        val actions = extendedActions ?: return
        runOp { applyActionResult(actions.rewindThreadBranch(threadId, targetRunId, newText), "Branch rewound.", "브랜치를 되돌렸습니다.") }
    }

    fun preCompactFork() {
        val actions = extendedActions ?: return
        runOp {
            val (result, newThreadId) = actions.preCompactForkThread(threadId)
            applyActionResult(result, "Created pre-compact fork.", "압축 전 분기 스레드를 만들었습니다.")
            if (result == CoreActionResult.Accepted && !newThreadId.isNullOrBlank()) {
                onOpenThread?.invoke(newThreadId)
            }
        }
    }

    fun sendChatApproval(text: String, binding: ChatApprovalBinding) {
        val actions = extendedActions ?: return
        runOp { applyActionResult(actions.sendChatApproval(threadId, text, binding), "Approval reply sent.", "승인 응답을 보냈습니다.") }
    }

    fun locateThread() {
        val ops = extendedOps ?: return
        runOp {
            when (val res = ops.locateThread(environmentId, threadId)) {
                is CoreValueResult.Success -> _state.update {
                    it.copy(locatedMachine = res.value, errorMessage = null)
                }
                is CoreValueResult.Failure -> setError(res.message)
            }
        }
    }

    fun openLocatedMachine() {
        val ops = extendedOps ?: return
        val loc = _state.value.locatedMachine ?: return
        val nodeId = loc.machineNodeId?.takeIf { it.isNotBlank() } ?: return
        val name = loc.machineName?.takeIf { it.isNotBlank() } ?: nodeId
        runOp { applyActionResult(ops.openMachine(environmentId, nodeId, name), "Opened machine $name.", "$name 머신을 열었습니다.") }
    }

    fun openArtifactRender(artifactId: String, version: Int? = null, storageBridge: Boolean = false) {
        val rpc = liveRpc ?: return
        val params = ThreadExtendedControlsCodec.artifactRenderOpenParams(artifactId, version, storageBridge) ?: run {
            setError(if (isKo()) "유효하지 않은 아티팩트 ID입니다." else "Invalid artifact ID.")
            return
        }
        runOp {
            when (val res = rpc.performLiveViewRpc(environmentId, "artifact_render_open", params, "crq-${UUID.randomUUID()}")) {
                is CoreValueResult.Success -> {
                    val json = runCatching { JSONObject(res.value) }.getOrElse { JSONObject() }
                    val session = ThreadExtendedControlsCodec.parseArtifactRender(json)
                    _state.update {
                        it.copy(
                            lastArtifactRender = session,
                            errorMessage = if (session == null) (if (isKo()) "렌더 세션을 파싱하지 못했습니다." else "Could not parse render session.") else null,
                        )
                    }
                }
                is CoreValueResult.Failure -> setError(res.message)
            }
        }
    }

    fun loadDesktopApps() {
        val rpc = liveRpc ?: return
        val params = ThreadExtendedControlsCodec.listDesktopAppsParams(threadId)
        runOp {
            when (val res = rpc.performLiveViewRpc(environmentId, "list_desktop_apps", params, "crq-${UUID.randomUUID()}")) {
                is CoreValueResult.Success -> {
                    val json = runCatching { JSONObject(res.value) }.getOrElse { JSONObject() }
                    val (apps, unavailable) = ThreadExtendedControlsCodec.parseDesktopApps(json)
                    _state.update {
                        it.copy(desktopApps = apps, desktopAppsUnavailableReason = unavailable, errorMessage = null)
                    }
                }
                is CoreValueResult.Failure -> setError(res.message)
            }
        }
    }

    fun resolveSurfaceIconUrl(iconHash: String) {
        val rpc = liveRpc ?: return
        val cleanHash = iconHash.trim().lowercase()
        val params = ThreadExtendedControlsCodec.surfaceIconUrlParams(cleanHash) ?: return
        runOp {
            when (val res = rpc.performLiveViewRpc(environmentId, "surface_icon_url", params, "crq-${UUID.randomUUID()}")) {
                is CoreValueResult.Success -> {
                    val json = runCatching { JSONObject(res.value) }.getOrElse { JSONObject() }
                    val url = ThreadExtendedControlsCodec.parseSurfaceIconUrl(json)
                    if (url != null) {
                        _state.update { it.copy(resolvedSurfaceIcons = it.resolvedSurfaceIcons + (cleanHash to url), errorMessage = null) }
                    }
                }
                is CoreValueResult.Failure -> setError(res.message)
            }
        }
    }

    private fun applyActionResult(result: CoreActionResult, enOk: String, koOk: String) {
        when (result) {
            CoreActionResult.Accepted -> _state.update { it.copy(statusMessage = if (isKo()) koOk else enOk, errorMessage = null) }
            is CoreActionResult.QueuedOffline -> _state.update { it.copy(statusMessage = result.message, errorMessage = null) }
            is CoreActionResult.Unavailable -> setError(result.reason)
            is CoreActionResult.Rejected -> setError(result.message)
        }
    }

    private fun setError(message: String) {
        _state.update {
            it.copy(errorMessage = message.ifBlank { if (isKo()) "요청을 처리하지 못했습니다." else "Request failed." })
        }
    }

    private fun runOp(block: suspend () -> Unit) {
        _state.update { it.copy(busy = true, errorMessage = null) }
        scope.launch {
            try {
                block()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                setError("")
            } finally {
                _state.update { it.copy(busy = false) }
            }
        }
    }
}

@Composable
private fun rememberThreadControlsKorean(): Boolean {
    val config = LocalConfiguration.current
    val locale = if (!config.locales.isEmpty) config.locales[0] ?: Locale.getDefault() else Locale.getDefault()
    return GoatTokens.isKoreanLocale(locale) || GoatTokens.isKoreanLocale(Locale.getDefault())
}

/**
 * Compact Recessed Precision sheet/panel surfacing extended thread controls (`U-P0-8` & `U-P1-6`):
 * checkpoints (`checkpoint_restore` / `checkpoint_redo`), Codex hooks (`codex_hooks`), branch rewind &
 * pre-compact fork (`rewind_branch` / `pre_compact_fork`), chat approval (`send_chat_approval`),
 * thread location & machine jump (`locate_thread` / `open_machine`), and desktop apps (`list_desktop_apps`).
 */
@Composable
internal fun ThreadExtendedControlsUi(
    state: ThreadExtendedControlsUiState,
    checkpointId: String = "turn:1",
    targetRunId: String? = null,
    pendingChatApproval: ChatApprovalBinding? = null,
    onPreviewCheckpoint: (String) -> Unit,
    onConfirmCheckpoint: (String) -> Unit,
    onRedoCheckpoint: () -> Unit,
    onRefreshHooks: () -> Unit,
    onToggleHook: (hookId: String, enabled: Boolean) -> Unit,
    onRewindBranch: (targetRunId: String, newText: String?) -> Unit,
    onPreCompactFork: () -> Unit,
    onSendChatApproval: (text: String, binding: ChatApprovalBinding) -> Unit,
    onLocateThread: () -> Unit,
    onOpenLocatedMachine: () -> Unit,
    onLoadDesktopApps: () -> Unit,
    artifactIdToPreview: String? = null,
    onOpenArtifactRender: ((String) -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val ko = rememberThreadControlsKorean()

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        state.errorMessage?.let { err ->
            Text(text = err, style = MaterialTheme.typography.bodySmall, color = colors.danger)
        }
        state.statusMessage?.let { msg ->
            Text(text = msg, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }

        // 1. Checkpoints & Branch controls
        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        ) {
            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = if (ko) "체크포인트 및 브랜치" else "Checkpoints & Branch",
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = GoatTokens.emphasisWeight(FontWeight.SemiBold),
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                state.checkpointPlan?.let { plan ->
                    Text(
                        text = if (ko) {
                            "계획 (${plan.status}): 생성 ${plan.created} · 수정 ${plan.modified} · 삭제 ${plan.deleted}"
                        } else {
                            "Plan (${plan.status}): +${plan.created} ~${plan.modified} -${plan.deleted}"
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    AutomationPillButton(
                        label = if (ko) "복원 미리보기" else "Preview restore",
                        enabled = !state.busy,
                        onClick = { onPreviewCheckpoint(checkpointId) },
                    )
                    if (state.checkpointPlan?.planHash != null) {
                        AutomationPillButton(
                            label = if (ko) "복원 실행" else "Restore",
                            primary = true,
                            enabled = !state.busy,
                            onClick = { onConfirmCheckpoint(checkpointId) },
                        )
                    }
                    if (state.lastRedoId != null) {
                        AutomationPillButton(
                            label = if (ko) "다시 실행" else "Redo",
                            enabled = !state.busy,
                            onClick = onRedoCheckpoint,
                        )
                    }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (!targetRunId.isNullOrBlank()) {
                        AutomationPillButton(
                            label = if (ko) "브랜치 되돌리기" else "Rewind branch",
                            enabled = !state.busy,
                            onClick = { onRewindBranch(targetRunId, null) },
                        )
                    }
                    AutomationPillButton(
                        label = if (ko) "압축 전 분기" else "Pre-compact fork",
                        enabled = !state.busy,
                        onClick = onPreCompactFork,
                    )
                }
                if (pendingChatApproval != null) {
                    HorizontalDivider(color = colors.divider)
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(
                            text = if (ko) "채팅 승인 대기 중" else "Pending chat approval",
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foreground,
                        )
                        AutomationPillButton(
                            label = if (ko) "승인 보내기" else "Approve",
                            primary = true,
                            enabled = !state.busy,
                            onClick = { onSendChatApproval(if (ko) "승인" else "Approve", pendingChatApproval) },
                        )
                    }
                }
            }
        }

        // 2. Codex Hooks
        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        ) {
            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = if (ko) "Codex 훅" else "Codex hooks",
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = GoatTokens.emphasisWeight(FontWeight.SemiBold),
                        color = colors.foreground,
                        modifier = Modifier.semantics { heading() },
                    )
                    AutomationPillButton(
                        label = if (ko) "새로고침" else "Refresh",
                        enabled = !state.busy,
                        onClick = onRefreshHooks,
                    )
                }
                if (state.codexHooks.isEmpty()) {
                    Text(
                        text = if (ko) "표시할 Codex 훅이 없습니다." else "No Codex hooks loaded.",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                } else {
                    state.codexHooks.forEach { hook ->
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = GoatTokens.MinTouchTarget),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = hook.name,
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.foreground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                            Switch(
                                checked = hook.enabled,
                                enabled = !state.busy,
                                onCheckedChange = { onToggleHook(hook.hookId, it) },
                            )
                        }
                    }
                }
            }
        }

        // 3. Machine location & Desktop apps
        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        ) {
            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = if (ko) "호스트 위치 및 데스크톱 앱" else "Host location & Desktop apps",
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = GoatTokens.emphasisWeight(FontWeight.SemiBold),
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                state.locatedMachine?.let { loc ->
                    Text(
                        text = if (ko) {
                            "위치: ${loc.machineName ?: loc.machineNodeId ?: "-"}"
                        } else {
                            "Located on: ${loc.machineName ?: loc.machineNodeId ?: "-"}"
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    AutomationPillButton(
                        label = if (ko) "스레드 위치 찾기" else "Locate thread",
                        enabled = !state.busy,
                        onClick = onLocateThread,
                    )
                    if (state.locatedMachine?.machineNodeId != null) {
                        AutomationPillButton(
                            label = if (ko) "머신 열기" else "Open machine",
                            enabled = !state.busy,
                            onClick = onOpenLocatedMachine,
                        )
                    }
                    AutomationPillButton(
                        label = if (ko) "앱 목록" else "Desktop apps",
                        enabled = !state.busy,
                        onClick = onLoadDesktopApps,
                    )
                    if (!artifactIdToPreview.isNullOrBlank() && onOpenArtifactRender != null) {
                        AutomationPillButton(
                            label = if (ko) "아티팩트 열기" else "Open artifact",
                            enabled = !state.busy,
                            onClick = { onOpenArtifactRender(artifactIdToPreview) },
                        )
                    }
                }
                state.lastArtifactRender?.let { render ->
                    Text(
                        text = if (ko) {
                            "렌더 세션 v${render.version}: ${render.renderUrl}"
                        } else {
                            "Render v${render.version}: ${render.renderUrl}"
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                state.desktopAppsUnavailableReason?.let { reason ->
                    Text(
                        text = if (ko) "데스크톱 앱 제한: $reason" else "Desktop apps unavailable: $reason",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                state.desktopApps.take(5).forEach { app ->
                    Text(
                        text = "${app.name} \u00b7 ${if (app.running) (if (ko) "실행 중" else "Running") else (if (ko) "설치됨" else "Installed")}",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}
