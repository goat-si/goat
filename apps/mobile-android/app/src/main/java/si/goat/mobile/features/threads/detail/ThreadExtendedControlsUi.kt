package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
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
    val eventName: String,
    val matcher: String? = null,
    val sourcePath: String = "",
    val enabled: Boolean,
    val isManaged: Boolean = false,
    val currentHash: String = "",
    val trustStatus: String = "trusted",
) {
    val displayName: String get() = if (!matcher.isNullOrBlank()) "$eventName ($matcher)" else eventName
}

data class CodexHooksParsedResult(
    val status: String,
    val bypassHookTrust: Boolean,
    val hooks: List<CodexHookItem>,
    val message: String? = null,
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
    val plannedCheckpointId: String? = null,
    val lastRedoId: String? = null,
    val codexHooks: List<CodexHookItem> = emptyList(),
    val codexHooksStatus: String? = null,
    val codexHooksMessage: String? = null,
    val locatedMachine: ThreadLocationResult? = null,
    val lastArtifactRender: ArtifactRenderSession? = null,
    val desktopApps: List<DesktopAppSummary> = emptyList(),
    val desktopAppsUnavailableReason: String? = null,
    val resolvedSurfaceIcons: Map<String, String> = emptyMap(),
    val activeOps: Int = 0,
    val inFlightOps: Set<String> = emptySet(),
    val statusMessage: String? = null,
    val errorMessage: String? = null,
) {
    val busy: Boolean get() = activeOps > 0
}

/** Pure closed-schema wire codecs matching `crates/goat2-contracts/src/`. */
object ThreadExtendedControlsCodec {
    private val ICON_HASH_REGEX = Regex("^[0-9a-f]{64}$")
    private val ARTIFACT_ID_REGEX = Regex("^art_[0-9a-f]{32}$")
    private const val MAX_ID_LEN = 256

    private fun validId(raw: String?): String? {
        val t = raw?.trim().orEmpty()
        if (t.isEmpty() || t.length > MAX_ID_LEN) return null
        if (t.any { it.isISOControl() || it.isWhitespace() || it == '\u2028' || it == '\u2029' }) return null
        return t
    }

    /** Mobile shells always pass `shell: { kind: "mobile" }` with NO `origin` (`artifact.rs:297-304`). */
    fun artifactRenderOpenParams(artifactId: String, version: Int? = null, storageBridge: Boolean = false): JSONObject? {
        val aid = artifactId.trim()
        if (!ARTIFACT_ID_REGEX.matches(aid) || (version != null && version <= 0)) return null
        return JSONObject()
            .put("artifactId", aid)
            .put("shell", JSONObject().put("kind", "mobile"))
            .apply {
                version?.let { put("version", it) }
                if (storageBridge) put("capabilities", JSONObject().put("storage", true))
            }
    }

    fun listDesktopAppsParams(threadId: String? = null): JSONObject {
        val cleanTid = threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { validId(HostScopedThreadId.parse(it).threadId) }
        return JSONObject().apply { cleanTid?.let { put("threadId", it) } }
    }

    fun surfaceIconUrlParams(iconHash: String): JSONObject? {
        val clean = iconHash.trim().lowercase()
        return if (ICON_HASH_REGEX.matches(clean)) JSONObject().put("iconHash", clean) else null
    }

    /** Parses Rust `CommandValue.codexHooks` (`CodexHooksResult { status, bypassHookTrust, entries[].hooks[], message }`). */
    fun parseCodexHooksResult(root: JSONObject): CodexHooksParsedResult {
        val container = root.optJSONObject("codexHooks") ?: root.optJSONObject("value")?.optJSONObject("codexHooks") ?: root
        val status = container.optString("status", "ok").trim().ifEmpty { "ok" }
        val bypass = container.optBoolean("bypassHookTrust", false)
        val message = container.optString("message", "").trim().ifEmpty { null }
        val entries = container.optJSONArray("entries")
        val hooks = buildList {
            if (entries != null) {
                for (i in 0 until entries.length()) {
                    val arr = entries.optJSONObject(i)?.optJSONArray("hooks") ?: continue
                    for (j in 0 until arr.length()) {
                        val obj = arr.optJSONObject(j) ?: continue
                        val id = obj.optString("hookId", "").trim().ifEmpty { continue }
                        add(
                            CodexHookItem(
                                hookId = id,
                                eventName = obj.optString("eventName", "").trim().ifEmpty { id },
                                matcher = obj.optString("matcher", "").trim().ifEmpty { null },
                                sourcePath = obj.optString("sourcePath", "").trim(),
                                enabled = obj.optBoolean("enabled", false),
                                isManaged = obj.optBoolean("isManaged", false),
                                currentHash = obj.optString("currentHash", "").trim(),
                                trustStatus = obj.optString("trustStatus", "trusted").trim().ifEmpty { "trusted" },
                            ),
                        )
                    }
                }
            }
        }
        return CodexHooksParsedResult(status, bypass, hooks, message)
    }

    fun parseArtifactRender(root: JSONObject): ArtifactRenderSession? {
        val c = root.optJSONObject("artifactRender") ?: root.optJSONObject("value")?.optJSONObject("artifactRender") ?: root
        val url = c.optString("renderUrl", "").trim().ifEmpty { return null }
        val aid = c.optString("artifactId", "").trim().ifEmpty { return null }
        return ArtifactRenderSession(
            renderUrl = url,
            expiresAt = c.optLong("expiresAt", 0L),
            artifactId = aid,
            version = c.optInt("version", 1),
            frameGeneration = c.optLong("frameGeneration", 0L),
            bridgeHandle = c.optString("bridgeHandle", "").trim().ifEmpty { null },
        )
    }

    fun parseDesktopApps(root: JSONObject): Pair<List<DesktopAppSummary>, String?> {
        val c = root.optJSONObject("desktopApps") ?: root.optJSONObject("value")?.optJSONObject("desktopApps") ?: root
        val reason = c.optString("unavailableReason", "").trim().ifEmpty { null }
        val arr = c.optJSONArray("apps") ?: JSONArray()
        val apps = buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val o = arr.optJSONObject(i) ?: continue
                val id = o.optString("id", "").trim().ifEmpty { continue }
                add(
                    DesktopAppSummary(
                        id = id,
                        name = o.optString("name", "").trim().ifEmpty { id },
                        running = o.optBoolean("running", false),
                        frontmost = o.optBoolean("frontmost", false),
                        alwaysAllowed = o.optBoolean("alwaysAllowed", false),
                        iconUrl = o.optString("iconUrl", "").trim().ifEmpty { null },
                    ),
                )
            }
        }
        return apps to reason
    }

    /** Parses `CommandValue.assetUrl` (`AssetUrl { relativeUrl, expiresAt }`, `mcp_app.rs:110-125`). */
    fun parseSurfaceIconUrl(root: JSONObject): String? {
        val c = root.optJSONObject("value") ?: root
        c.optJSONObject("assetUrl")?.optString("relativeUrl", "")?.trim()?.takeIf { it.isNotEmpty() }?.let { return it }
        c.optString("relativeUrl", "").trim().takeIf { it.isNotEmpty() }?.let { return it }
        return (c.opt("assetUrl") as? String)?.trim()?.takeIf { it.isNotEmpty() }
    }
}

/** Controller wiring Beta .18 thread extended RPCs (`U-P0-8`) and `U-P1-6`. */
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
    private var hooksGen = 0L
    private var appsGen = 0L
    private var locateGen = 0L
    private var checkpointGen = 0L

    private fun isKo(): Boolean = GoatTokens.isKoreanLocale(localeProvider())

    fun previewCheckpointRestore(checkpointId: String) {
        val ops = extendedOps ?: return
        val gen = ++checkpointGen
        runOp("checkpoint_preview") {
            when (val res = ops.checkpointRestore(threadId, checkpointId, dryRun = true, expectedPlanHash = null)) {
                is CoreValueResult.Success -> if (gen == checkpointGen) _state.update {
                    it.copy(
                        checkpointPlan = res.value,
                        plannedCheckpointId = checkpointId,
                        errorMessage = null,
                        statusMessage = if (isKo()) "체크포인트 복원 미리보기가 준비되었습니다." else "Checkpoint restore plan ready.",
                    )
                }
                is CoreValueResult.Failure -> if (gen == checkpointGen) setFailure(res)
            }
        }
    }

    fun confirmCheckpointRestore(checkpointId: String) {
        val ops = extendedOps ?: return
        val cur = _state.value
        val planHash = cur.checkpointPlan?.planHash
        if (planHash == null || cur.plannedCheckpointId != checkpointId) {
            setError(if (isKo()) "먼저 이 체크포인트의 복원 미리보기를 실행하세요." else "Run dry-run preview for this checkpoint before restoring.")
            return
        }
        val gen = ++checkpointGen
        runOp("checkpoint_restore") {
            when (val res = ops.checkpointRestore(threadId, checkpointId, dryRun = false, expectedPlanHash = planHash)) {
                is CoreValueResult.Success -> if (gen == checkpointGen) _state.update {
                    it.copy(
                        checkpointPlan = res.value,
                        plannedCheckpointId = null,
                        lastRedoId = res.value.redoId ?: it.lastRedoId,
                        errorMessage = null,
                        statusMessage = if (isKo()) "체크포인트를 복원했습니다." else "Checkpoint restored.",
                    )
                }
                is CoreValueResult.Failure -> if (gen == checkpointGen) setFailure(res)
            }
        }
    }

    fun redoLastCheckpoint() {
        val ops = extendedOps ?: return
        val redoId = _state.value.lastRedoId ?: return
        runOp("checkpoint_redo") {
            when (val res = ops.checkpointRedo(threadId, redoId)) {
                is CoreValueResult.Success -> _state.update {
                    it.copy(
                        lastRedoId = res.value.redoId,
                        errorMessage = null,
                        statusMessage = if (isKo()) "체크포인트 복원을 다시 적용했습니다." else "Checkpoint redo applied.",
                    )
                }
                is CoreValueResult.Failure -> setFailure(res)
            }
        }
    }

    fun loadCodexHooks(forceRefresh: Boolean = false) {
        val ops = extendedOps ?: return
        val gen = ++hooksGen
        runOp("codex_hooks_list") {
            val req = CodexHooksRequestSpec.List(threadId = threadId, forceRefresh = forceRefresh)
            when (val res = ops.codexHooks(environmentId, req)) {
                is CoreValueResult.Success -> if (gen == hooksGen) applyCodexHooksParsed(res.value, null, null)
                is CoreValueResult.Failure -> if (gen == hooksGen) setFailure(res)
            }
        }
    }

    fun toggleCodexHook(hookId: String, enabled: Boolean, trustedHash: String? = null) {
        val ops = extendedOps ?: return
        val existing = _state.value.codexHooks.firstOrNull { it.hookId == hookId }
        if (existing?.isManaged == true) {
            setError(if (isKo()) "관리되는 Codex 훅은 변경할 수 없습니다." else "Managed Codex hooks cannot be toggled.")
            return
        }
        val effectiveHash = trustedHash?.trim()?.takeIf { it.isNotEmpty() }
            ?: existing?.currentHash?.takeIf { it.isNotEmpty() && existing.trustStatus != "trusted" }
        val gen = ++hooksGen
        runOp("codex_hooks_update:$hookId") {
            val update = CodexHookStateUpdateSpec(hookId = hookId, trustedHash = effectiveHash, enabled = enabled)
            val req = CodexHooksRequestSpec.Update(threadId = threadId, updates = listOf(update))
            when (val res = ops.codexHooks(environmentId, req)) {
                is CoreValueResult.Success -> if (gen == hooksGen) applyCodexHooksParsed(res.value, hookId, enabled)
                is CoreValueResult.Failure -> if (gen == hooksGen) setFailure(res)
            }
        }
    }

    private fun applyCodexHooksParsed(root: JSONObject, toggledId: String?, toggledEnabled: Boolean?) {
        val parsed = ThreadExtendedControlsCodec.parseCodexHooksResult(root)
        val nonOkMsg = if (parsed.status != "ok") {
            parsed.message ?: if (isKo()) "Codex 훅 상태: ${parsed.status}" else "Codex hooks status: ${parsed.status}"
        } else null
        _state.update { cur ->
            val next = if (parsed.hooks.isNotEmpty() || toggledId == null || toggledEnabled == null) {
                parsed.hooks
            } else {
                cur.codexHooks.map { if (it.hookId == toggledId) it.copy(enabled = toggledEnabled) else it }
            }
            cur.copy(codexHooks = next, codexHooksStatus = parsed.status, codexHooksMessage = parsed.message, errorMessage = nonOkMsg)
        }
    }

    fun rewindBranch(targetRunId: String, newText: String? = null) {
        val actions = extendedActions ?: return
        if (targetRunId.trim().isEmpty()) {
            setError(if (isKo()) "대상 실행 ID가 필요합니다." else "Target run ID is required.")
            return
        }
        runOp("rewind_branch:$targetRunId") {
            applyActionResult(actions.rewindThreadBranch(threadId, targetRunId, newText), "Branch rewound.", "브랜치를 되돌렸습니다.")
        }
    }

    fun preCompactFork() {
        val actions = extendedActions ?: return
        runOp("pre_compact_fork") {
            val (result, newThreadId) = actions.preCompactForkThread(threadId)
            applyActionResult(result, "Created pre-compact fork.", "압축 전 분기 스레드를 만들었습니다.")
            if (result == CoreActionResult.Accepted && !newThreadId.isNullOrBlank()) onOpenThread?.invoke(newThreadId)
        }
    }

    fun sendChatApproval(text: String, binding: ChatApprovalBinding) {
        val actions = extendedActions ?: return
        if (text.trim().isEmpty()) {
            setError(if (isKo()) "승인 메시지를 입력하세요." else "Approval reply text is required.")
            return
        }
        runOp("send_chat_approval:${binding.requestId}") {
            applyActionResult(actions.sendChatApproval(threadId, text, binding), "Approval reply sent.", "승인 응답을 보냈습니다.")
        }
    }

    fun locateThread() {
        val ops = extendedOps ?: return
        val gen = ++locateGen
        runOp("locate_thread") {
            when (val res = ops.locateThread(environmentId, threadId)) {
                is CoreValueResult.Success -> if (gen == locateGen) _state.update { it.copy(locatedMachine = res.value, errorMessage = null) }
                is CoreValueResult.Failure -> if (gen == locateGen) setFailure(res)
            }
        }
    }

    fun openLocatedMachine() {
        val ops = extendedOps ?: return
        val loc = _state.value.locatedMachine ?: return
        val nodeId = loc.machineNodeId?.takeIf { it.isNotBlank() } ?: return
        val name = loc.machineName?.takeIf { it.isNotBlank() } ?: nodeId
        runOp("open_machine:$nodeId") {
            applyActionResult(ops.openMachine(environmentId, nodeId, name), "Opened machine $name.", "$name 머신을 열었습니다.")
        }
    }

    fun openArtifactRender(artifactId: String, version: Int? = null, storageBridge: Boolean = false) {
        val rpc = liveRpc ?: return
        val params = ThreadExtendedControlsCodec.artifactRenderOpenParams(artifactId, version, storageBridge) ?: run {
            setError(if (isKo()) "유효하지 않은 아티팩트 ID입니다." else "Invalid artifact ID.")
            return
        }
        runOp("artifact_render_open:$artifactId") {
            when (val res = rpc.performLiveViewRpc(environmentId, "artifact_render_open", params, "crq-${UUID.randomUUID()}")) {
                is CoreValueResult.Success -> {
                    val session = parseJsonOrNull(res.value)?.let(ThreadExtendedControlsCodec::parseArtifactRender)
                    if (session == null) setError(if (isKo()) "렌더 세션을 파싱하지 못했습니다." else "Malformed artifact render response.")
                    else _state.update { it.copy(lastArtifactRender = session, errorMessage = null) }
                }
                is CoreValueResult.Failure -> setFailure(res)
            }
        }
    }

    fun loadDesktopApps() {
        val rpc = liveRpc ?: return
        val gen = ++appsGen
        runOp("list_desktop_apps") {
            val params = ThreadExtendedControlsCodec.listDesktopAppsParams(threadId)
            when (val res = rpc.performLiveViewRpc(environmentId, "list_desktop_apps", params, "crq-${UUID.randomUUID()}")) {
                is CoreValueResult.Success -> if (gen == appsGen) {
                    val json = parseJsonOrNull(res.value)
                    if (json == null) setError(if (isKo()) "데스크톱 앱 응답을 파싱하지 못했습니다." else "Malformed desktop apps response.")
                    else {
                        val (apps, reason) = ThreadExtendedControlsCodec.parseDesktopApps(json)
                        _state.update { it.copy(desktopApps = apps, desktopAppsUnavailableReason = reason, errorMessage = null) }
                    }
                }
                is CoreValueResult.Failure -> if (gen == appsGen) setFailure(res)
            }
        }
    }

    fun resolveSurfaceIconUrl(iconHash: String) {
        val rpc = liveRpc ?: return
        val cleanHash = iconHash.trim().lowercase()
        val params = ThreadExtendedControlsCodec.surfaceIconUrlParams(cleanHash) ?: return
        runOp("surface_icon_url:$cleanHash") {
            when (val res = rpc.performLiveViewRpc(environmentId, "surface_icon_url", params, "crq-${UUID.randomUUID()}")) {
                is CoreValueResult.Success -> {
                    val url = parseJsonOrNull(res.value)?.let(ThreadExtendedControlsCodec::parseSurfaceIconUrl)
                    if (url == null) setError(if (isKo()) "아이콘 URL 응답을 파싱하지 못했습니다." else "Malformed surface icon URL response.")
                    else _state.update { it.copy(resolvedSurfaceIcons = it.resolvedSurfaceIcons + (cleanHash to url), errorMessage = null) }
                }
                is CoreValueResult.Failure -> setFailure(res)
            }
        }
    }

    private fun parseJsonOrNull(raw: String): JSONObject? = runCatching { JSONObject(raw) }.getOrNull()

    private fun desktopOnlyError(): String =
        if (isKo()) "이 작업은 호스트 데스크톱 앱에서만 실행할 수 있습니다." else "This action is only available on the host desktop app."

    private fun setFailure(f: CoreValueResult.Failure) = setError(if (f.errorCode == "local_ui_only") desktopOnlyError() else f.message)

    private fun applyActionResult(result: CoreActionResult, enOk: String, koOk: String) = when (result) {
        CoreActionResult.Accepted -> _state.update { it.copy(statusMessage = if (isKo()) koOk else enOk, errorMessage = null) }
        is CoreActionResult.QueuedOffline -> _state.update { it.copy(statusMessage = result.message, errorMessage = null) }
        is CoreActionResult.Unavailable -> setError(result.reason)
        is CoreActionResult.Rejected -> setError(if (result.reason == "local_ui_only") desktopOnlyError() else result.message)
    }

    private fun setError(message: String) = _state.update {
        it.copy(errorMessage = message.ifBlank { if (isKo()) "요청을 처리하지 못했습니다." else "Request failed." })
    }

    private fun runOp(opKey: String, block: suspend () -> Unit) {
        if (opKey in _state.value.inFlightOps) return
        _state.update { it.copy(activeOps = it.activeOps + 1, inFlightOps = it.inFlightOps + opKey, errorMessage = null) }
        scope.launch {
            try {
                block()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                setError("")
            } finally {
                _state.update { it.copy(activeOps = (it.activeOps - 1).coerceAtLeast(0), inFlightOps = it.inFlightOps - opKey) }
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

@Composable
private fun ExtendedControlCard(content: @Composable ColumnScope.() -> Unit) {
    val colors = GoatTheme.colors
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
    ) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp), content = content)
    }
}

@OptIn(ExperimentalLayoutApi::class)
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
    var confirmRestoreDialog by remember { mutableStateOf(false) }
    val pillTouch = Modifier.heightIn(min = GoatTokens.MinTouchTarget)

    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        state.errorMessage?.let { Text(text = it, style = MaterialTheme.typography.bodySmall, color = colors.danger) }
        state.statusMessage?.let { Text(text = it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }

        ExtendedControlCard {
            Text(
                text = if (ko) "체크포인트 및 브랜치" else "Checkpoints & Branch",
                style = MaterialTheme.typography.titleSmall,
                fontWeight = GoatTokens.emphasisWeight(FontWeight.SemiBold),
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            state.checkpointPlan?.let { plan ->
                Text(
                    text = if (ko) "계획 (${plan.status}): 생성 ${plan.created} · 수정 ${plan.modified} · 삭제 ${plan.deleted}"
                    else "Plan (${plan.status}): +${plan.created} ~${plan.modified} -${plan.deleted}",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                AutomationPillButton(if (ko) "복원 미리보기" else "Preview restore", { onPreviewCheckpoint(checkpointId) }, pillTouch, enabled = !state.busy)
                if (state.checkpointPlan?.planHash != null && state.plannedCheckpointId == checkpointId) {
                    AutomationPillButton(if (ko) "복원 실행" else "Restore", { confirmRestoreDialog = true }, pillTouch, destructive = true, enabled = !state.busy)
                }
                if (state.lastRedoId != null) {
                    AutomationPillButton(if (ko) "다시 실행" else "Redo", onRedoCheckpoint, pillTouch, enabled = !state.busy)
                }
                if (!targetRunId.isNullOrBlank()) {
                    AutomationPillButton(if (ko) "브랜치 되돌리기" else "Rewind branch", { onRewindBranch(targetRunId, null) }, pillTouch, enabled = !state.busy)
                }
                AutomationPillButton(if (ko) "압축 전 분기" else "Pre-compact fork", onPreCompactFork, pillTouch, enabled = !state.busy)
            }
            if (pendingChatApproval != null) {
                HorizontalDivider(color = colors.divider)
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
                    Text(if (ko) "채팅 승인 대기 중" else "Pending chat approval", style = MaterialTheme.typography.bodySmall, color = colors.foreground)
                    AutomationPillButton(if (ko) "승인 보내기" else "Approve", { onSendChatApproval(if (ko) "승인" else "Approve", pendingChatApproval) }, pillTouch, primary = true, enabled = !state.busy)
                }
            }
        }

        ExtendedControlCard {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
                Text(
                    text = if (ko) "Codex 훅" else "Codex hooks",
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = GoatTokens.emphasisWeight(FontWeight.SemiBold),
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                AutomationPillButton(if (ko) "새로고침" else "Refresh", onRefreshHooks, pillTouch, enabled = !state.busy)
            }
            Text(
                text = if (ko) "페어링된 폰에서는 훅 목록 조회만 지원하며, 신뢰·활성 변경은 데스크톱에서 실행됩니다."
                else "Paired phones can inspect hooks; trust and enablement changes run on the host desktop.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
            if (state.codexHooks.isEmpty()) {
                Text(if (ko) "표시할 Codex 훅이 없습니다." else "No Codex hooks loaded.", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            } else {
                state.codexHooks.forEach { hook ->
                    Row(Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
                        Column(Modifier.weight(1f)) {
                            Text(hook.displayName, style = MaterialTheme.typography.bodyMedium, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            Text("${hook.trustStatus}${if (hook.isManaged) " \u00b7 managed" else ""}", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        Switch(checked = hook.enabled, enabled = !state.busy && !hook.isManaged, onCheckedChange = { onToggleHook(hook.hookId, it) })
                    }
                }
            }
        }

        ExtendedControlCard {
            Text(
                text = if (ko) "호스트 위치 및 데스크톱 앱" else "Host location & Desktop apps",
                style = MaterialTheme.typography.titleSmall,
                fontWeight = GoatTokens.emphasisWeight(FontWeight.SemiBold),
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            state.locatedMachine?.let { loc ->
                Text(
                    text = if (ko) "위치: ${loc.machineName ?: loc.machineNodeId ?: "-"}" else "Located on: ${loc.machineName ?: loc.machineNodeId ?: "-"}",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                AutomationPillButton(if (ko) "스레드 위치 찾기" else "Locate thread", onLocateThread, pillTouch, enabled = !state.busy)
                if (state.locatedMachine?.machineNodeId != null) {
                    AutomationPillButton(if (ko) "머신 열기" else "Open machine", onOpenLocatedMachine, pillTouch, enabled = !state.busy)
                }
                AutomationPillButton(if (ko) "앱 목록" else "Desktop apps", onLoadDesktopApps, pillTouch, enabled = !state.busy)
                if (!artifactIdToPreview.isNullOrBlank() && onOpenArtifactRender != null) {
                    AutomationPillButton(if (ko) "아티팩트 열기" else "Open artifact", { onOpenArtifactRender(artifactIdToPreview) }, pillTouch, enabled = !state.busy)
                }
            }
            state.lastArtifactRender?.let { render ->
                Text(
                    text = if (ko) "렌더 세션 v${render.version}: ${render.renderUrl}" else "Render v${render.version}: ${render.renderUrl}",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            state.desktopAppsUnavailableReason?.let { reason ->
                Text(if (ko) "데스크톱 앱 제한: $reason" else "Desktop apps unavailable: $reason", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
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

    if (confirmRestoreDialog) {
        AlertDialog(
            onDismissRequest = { confirmRestoreDialog = false },
            containerColor = colors.card,
            tonalElevation = 0.dp,
            titleContentColor = colors.foreground,
            textContentColor = colors.foregroundMuted,
            title = { Text(if (ko) "체크포인트로 복원할까요?" else "Restore checkpoint?") },
            text = { Text(if (ko) "작업 트리를 체크포인트 $checkpointId 상태로 되돌립니다." else "Restore workspace files to checkpoint $checkpointId?") },
            confirmButton = {
                TextButton(modifier = pillTouch, onClick = { confirmRestoreDialog = false; onConfirmCheckpoint(checkpointId) }) {
                    Text(if (ko) "복원" else "Restore", color = colors.danger)
                }
            },
            dismissButton = {
                TextButton(modifier = pillTouch, onClick = { confirmRestoreDialog = false }) {
                    Text(if (ko) "취소" else "Cancel", color = colors.foreground)
                }
            },
        )
    }
}
