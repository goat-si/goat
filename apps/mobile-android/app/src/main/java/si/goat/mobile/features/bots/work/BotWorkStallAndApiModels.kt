package si.goat.mobile.features.bots.work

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
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ThreadExtendedActionsClient

/**
 * Stalled bot work row parsed from Rust `CommandValue.botWork: Vec<BotWorkRow>`
 * (`crates/goat2-contracts/src/bot.rs:644-690`). `runId` comes from the active worker card /
 * watchdog notice (null when not yet resolved; Wait/Stop stay disabled until known).
 */
data class StalledBotWorkItem(
    val workKey: String,
    val workerThreadId: String,
    val runId: String?,
    val title: String,
    val state: String,
    val lastActivityAt: String,
    val machine: String? = null,
)

/**
 * Read-only Bot External API status (`crates/goat2-contracts/src/bot_api.rs:124-150`, `phone_policy.rs:848`).
 * Plaintext keys never cross read endpoints and are never cached or logged on mobile.
 */
data class BotApiKeyStatusSummary(
    val botId: String,
    val enabled: Boolean,
    val keyHint: String?,
    val keyGeneration: Long,
    val actsAsOwner: Boolean,
    val permissionVersion: Long,
    val path: String,
)

data class BotApiAttemptSummary(
    val at: String,
    val status: Int,
    val code: String,
    val asOwner: Boolean,
    val threadId: String?,
    val preview: String?,
    val reason: String?,
    val count: Int,
)

data class BotWorkStallAndApiUiState(
    val stalledItems: List<StalledBotWorkItem> = emptyList(),
    val apiStatus: BotApiKeyStatusSummary? = null,
    val apiAttempts: List<BotApiAttemptSummary> = emptyList(),
    val isLoading: Boolean = false,
    val busyThreadIds: Set<String> = emptySet(),
    val statusMessage: String? = null,
    val errorMessage: String? = null,
)

/**
 * Pure closed-schema JSON codecs for `list_bot_work` (`CommandValue.botWork: Vec<BotWorkRow>`)
 * and read-only `bot_api` ops (`status`, `list_attempts`).
 * Per `crates/goat2-host-ws/src/ws/phone_policy.rs:848-856`, write ops (`enable`, `rotate_key`,
 * `disable`, `set_acts_as_owner`) are strictly `LocalUiOnly` and intentionally omitted on phones.
 */
object BotWorkStallAndApiCodec {
    private const val MAX_ID_LEN = 256

    private fun validId(raw: String?): String? {
        val trimmed = raw?.trim().orEmpty()
        if (trimmed.isEmpty() || trimmed.length > MAX_ID_LEN) return null
        if (trimmed.any { it.isISOControl() || it.isWhitespace() || it == '\u2028' || it == '\u2029' }) return null
        return trimmed
    }

    fun listBotWorkParams(botId: String): JSONObject? {
        val bid = validId(botId) ?: return null
        return JSONObject().put("botId", bid)
    }

    fun botApiStatusParams(botId: String): JSONObject? {
        val bid = validId(botId) ?: return null
        return JSONObject().put("request", JSONObject().put("op", "status").put("botId", bid))
    }

    fun botApiListAttemptsParams(botId: String): JSONObject? {
        val bid = validId(botId) ?: return null
        return JSONObject().put("request", JSONObject().put("op", "list_attempts").put("botId", bid))
    }

    /**
     * Parses canonical Rust `CommandValue.botWork` (`JSONArray` of `BotWorkRow`, matching
     * `state == "no_progress"` and timestamp `since`) and `HostFrame::BotWorkChanged` (`rows[]`).
     */
    fun parseStalledBotWork(
        root: JSONObject,
        runIdLookup: (threadId: String) -> String? = { null },
    ): List<StalledBotWorkItem> {
        val arr = root.optJSONArray("botWork")
            ?: root.optJSONObject("value")?.optJSONArray("botWork")
            ?: root.optJSONArray("rows")
            ?: JSONArray()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val state = obj.optString("state", "").trim().lowercase()
                if (state != "no_progress") continue
                val threadId = obj.optString("threadId", "").trim()
                val since = obj.optString("since", "").trim()
                if (threadId.isEmpty() || since.isEmpty()) continue
                val workKey = obj.optString("workKey", "").trim().ifEmpty { threadId }
                val title = obj.optString("title", "").trim().ifEmpty { workKey }
                val resolvedRunId = obj.optString("runId", "").trim().ifEmpty { null }
                    ?: runIdLookup(threadId)?.trim()?.takeIf { it.isNotEmpty() }
                add(
                    StalledBotWorkItem(
                        workKey = workKey,
                        workerThreadId = threadId,
                        runId = resolvedRunId,
                        title = title,
                        state = state,
                        lastActivityAt = since,
                        machine = obj.optString("machine", "").trim().ifEmpty { null },
                    ),
                )
            }
        }
    }

    fun parseBotApiStatus(root: JSONObject): BotApiKeyStatusSummary? {
        val botApi = root.optJSONObject("botApi") ?: root.optJSONObject("value")?.optJSONObject("botApi") ?: root
        val status = botApi.optJSONObject("status") ?: return null
        val botId = status.optString("botId", "").trim().ifEmpty { return null }
        return BotApiKeyStatusSummary(
            botId = botId,
            enabled = status.optBoolean("enabled", false),
            keyHint = status.optString("keyHint", "").trim().ifEmpty { null },
            keyGeneration = status.optLong("keyGeneration", 0L),
            actsAsOwner = status.optBoolean("actsAsOwner", false),
            permissionVersion = status.optLong("permissionVersion", 0L),
            path = status.optString("path", "").trim().ifEmpty { "/v1/bots/$botId/messages" },
        )
    }

    fun parseBotApiAttempts(root: JSONObject): List<BotApiAttemptSummary> {
        val botApi = root.optJSONObject("botApi") ?: root.optJSONObject("value")?.optJSONObject("botApi") ?: root
        val arr = botApi.optJSONArray("attempts") ?: JSONArray()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val at = obj.optString("at", "").trim().ifEmpty { continue }
                add(
                    BotApiAttemptSummary(
                        at = at,
                        status = obj.optInt("status", 0),
                        code = obj.optString("code", "").trim().ifEmpty { "unknown" },
                        asOwner = obj.optBoolean("asOwner", false),
                        threadId = obj.optString("thread", "").trim().ifEmpty { null },
                        preview = obj.optString("preview", "").trim().ifEmpty { null },
                        reason = obj.optString("reason", "").trim().ifEmpty { null },
                        count = obj.optInt("count", 1),
                    ),
                )
            }
        }
    }
}

/**
 * Controller wiring `work_stall_stop` & `work_stall_wait` (`U-P0-8`), `list_bot_work`, and
 * phone-allowed `bot_api` read endpoints (`U-P1-6`) with stale-load guards and fail-closed parsing.
 */
internal class BotWorkStallAndApiController(
    private val botId: String,
    private val environmentId: String?,
    private val extendedActions: ThreadExtendedActionsClient?,
    private val liveRpc: LiveViewHostRpc?,
    private val scope: CoroutineScope,
    private val runIdLookup: (threadId: String) -> String? = { null },
    private val localeProvider: () -> Locale = { Locale.getDefault() },
) {
    private val _state = MutableStateFlow(BotWorkStallAndApiUiState())
    val state: StateFlow<BotWorkStallAndApiUiState> = _state.asStateFlow()
    private var refreshGen = 0L

    private fun isKo(): Boolean = GoatTokens.isKoreanLocale(localeProvider())

    fun refreshAll() {
        val rpc = liveRpc ?: return
        val workParams = BotWorkStallAndApiCodec.listBotWorkParams(botId) ?: return
        val statusParams = BotWorkStallAndApiCodec.botApiStatusParams(botId) ?: return
        val attemptsParams = BotWorkStallAndApiCodec.botApiListAttemptsParams(botId) ?: return
        val gen = ++refreshGen

        _state.update { it.copy(isLoading = true, errorMessage = null) }
        scope.launch {
            try {
                val workRes = rpc.performLiveViewRpc(environmentId, "list_bot_work", workParams, "crq-${UUID.randomUUID()}")
                val statusRes = rpc.performLiveViewRpc(environmentId, "bot_api", statusParams, "crq-${UUID.randomUUID()}")
                val attemptsRes = rpc.performLiveViewRpc(environmentId, "bot_api", attemptsParams, "crq-${UUID.randomUUID()}")
                if (gen != refreshGen) return@launch

                var parseError: String? = null
                val stalled = when (workRes) {
                    is CoreValueResult.Success -> {
                        val json = runCatching { JSONObject(workRes.value) }.getOrNull()
                        if (json == null) {
                            parseError = if (isKo()) "봇 작업 응답을 파싱하지 못했습니다." else "Malformed bot work response."
                            _state.value.stalledItems
                        } else {
                            BotWorkStallAndApiCodec.parseStalledBotWork(json, runIdLookup)
                        }
                    }
                    is CoreValueResult.Failure -> _state.value.stalledItems
                }
                val apiStatus = when (statusRes) {
                    is CoreValueResult.Success -> {
                        val json = runCatching { JSONObject(statusRes.value) }.getOrNull()
                        if (json == null) {
                            parseError = parseError ?: if (isKo()) "봇 API 상태 응답을 파싱하지 못했습니다." else "Malformed Bot API status response."
                            _state.value.apiStatus
                        } else {
                            BotWorkStallAndApiCodec.parseBotApiStatus(json)
                        }
                    }
                    is CoreValueResult.Failure -> _state.value.apiStatus
                }
                val apiAttempts = when (attemptsRes) {
                    is CoreValueResult.Success -> {
                        val json = runCatching { JSONObject(attemptsRes.value) }.getOrNull()
                        if (json == null) {
                            parseError = parseError ?: if (isKo()) "봇 API 호출 기록을 파싱하지 못했습니다." else "Malformed Bot API attempts response."
                            _state.value.apiAttempts
                        } else {
                            BotWorkStallAndApiCodec.parseBotApiAttempts(json)
                        }
                    }
                    is CoreValueResult.Failure -> _state.value.apiAttempts
                }
                val rpcError = listOf(workRes, statusRes, attemptsRes)
                    .filterIsInstance<CoreValueResult.Failure>()
                    .firstOrNull { !it.isUnavailable }
                    ?.message

                _state.update {
                    it.copy(
                        stalledItems = stalled,
                        apiStatus = apiStatus,
                        apiAttempts = apiAttempts,
                        isLoading = false,
                        errorMessage = parseError ?: rpcError,
                    )
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                if (gen != refreshGen) return@launch
                _state.update {
                    it.copy(
                        isLoading = false,
                        errorMessage = if (isKo()) "봇 작업 상태를 불러오지 못했습니다." else "Could not load bot work status.",
                    )
                }
            }
        }
    }

    fun waitOnStalledWork(item: StalledBotWorkItem) {
        val actions = extendedActions ?: return
        val runId = item.runId?.trim()?.takeIf { it.isNotEmpty() } ?: run {
            _state.update {
                it.copy(errorMessage = if (isKo()) "실행 ID가 없어 대기 연장을 보낼 수 없습니다." else "Active run ID is required to extend wait.")
            }
            return
        }
        if (item.workerThreadId in _state.value.busyThreadIds) return
        _state.update { it.copy(busyThreadIds = it.busyThreadIds + item.workerThreadId, errorMessage = null) }
        scope.launch {
            try {
                when (val res = actions.waitOnStalledWork(item.workerThreadId, runId, item.lastActivityAt)) {
                    CoreActionResult.Accepted -> _state.update { current ->
                        current.copy(
                            stalledItems = current.stalledItems.filterNot { it.workerThreadId == item.workerThreadId && it.workKey == item.workKey },
                            busyThreadIds = current.busyThreadIds - item.workerThreadId,
                            statusMessage = if (isKo()) "계속 기다리도록 설정했습니다." else "Continuing to wait on worker.",
                        )
                    }
                    is CoreActionResult.QueuedOffline -> _state.update {
                        it.copy(busyThreadIds = it.busyThreadIds - item.workerThreadId, statusMessage = res.message)
                    }
                    is CoreActionResult.Unavailable -> _state.update {
                        it.copy(busyThreadIds = it.busyThreadIds - item.workerThreadId, errorMessage = res.reason)
                    }
                    is CoreActionResult.Rejected -> _state.update {
                        it.copy(busyThreadIds = it.busyThreadIds - item.workerThreadId, errorMessage = res.message)
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                _state.update {
                    it.copy(
                        busyThreadIds = it.busyThreadIds - item.workerThreadId,
                        errorMessage = if (isKo()) "대기 연장 요청에 실패했습니다." else "Could not extend wait.",
                    )
                }
            }
        }
    }

    fun stopStalledWork(item: StalledBotWorkItem) {
        val actions = extendedActions ?: return
        val runId = item.runId?.trim()?.takeIf { it.isNotEmpty() } ?: run {
            _state.update {
                it.copy(errorMessage = if (isKo()) "실행 ID가 없어 작업을 중지할 수 없습니다." else "Active run ID is required to stop stalled work.")
            }
            return
        }
        if (item.workerThreadId in _state.value.busyThreadIds) return
        _state.update { it.copy(busyThreadIds = it.busyThreadIds + item.workerThreadId, errorMessage = null) }
        scope.launch {
            try {
                when (val res = actions.stopStalledWork(item.workerThreadId, runId, item.lastActivityAt)) {
                    CoreActionResult.Accepted -> _state.update { current ->
                        current.copy(
                            stalledItems = current.stalledItems.filterNot { it.workerThreadId == item.workerThreadId && it.workKey == item.workKey },
                            busyThreadIds = current.busyThreadIds - item.workerThreadId,
                            statusMessage = if (isKo()) "멈춘 작업을 중지했습니다." else "Stopped stalled work.",
                        )
                    }
                    is CoreActionResult.QueuedOffline -> _state.update {
                        it.copy(busyThreadIds = it.busyThreadIds - item.workerThreadId, statusMessage = res.message)
                    }
                    is CoreActionResult.Unavailable -> _state.update {
                        it.copy(busyThreadIds = it.busyThreadIds - item.workerThreadId, errorMessage = res.reason)
                    }
                    is CoreActionResult.Rejected -> _state.update {
                        it.copy(busyThreadIds = it.busyThreadIds - item.workerThreadId, errorMessage = res.message)
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                _state.update {
                    it.copy(
                        busyThreadIds = it.busyThreadIds - item.workerThreadId,
                        errorMessage = if (isKo()) "작업 중지에 실패했습니다." else "Could not stop stalled work.",
                    )
                }
            }
        }
    }
}
