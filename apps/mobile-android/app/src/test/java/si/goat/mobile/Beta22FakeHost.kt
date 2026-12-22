package si.goat.mobile

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.ffi.RustNormalizedHostFrame
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.devtools.LiveTerminalFrameState
import si.goat.mobile.features.devtools.LiveTerminalStreamClient
import si.goat.mobile.features.devtools.terminal.TerminalAccess
import si.goat.mobile.features.devtools.terminal.TerminalEmulationClient
import si.goat.mobile.features.devtools.terminal.terminalAccess
import si.goat.mobile.features.devtools.terminal.terminalRawOutput
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Runs the app's real frame and session code. Only the wire is fake. */
internal class Beta22FakeHost(
    private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
) : GoatCoreClient by base, LiveTerminalStreamClient, LiveViewHostRpc, TerminalEmulationClient {
    val frames = LiveTerminalFrameState(clockMs = { 1_000L }, outputCoalesceMs = 0L)
    val inputs = mutableListOf<String>()
    val requests = mutableListOf<Pair<String, JSONObject>>()
    val methods get() = requests.map { it.first }
    val resizes = mutableListOf<Pair<Int, Int>>()
    val access = MutableStateFlow(TerminalAccess())
    var connected = true
    private var position = 0L
    private var epoch = 7L
    private var resume: JSONObject? = null

    init {
        frames.resumeFor = { _, _ -> resume }
    }

    /**
     * What the host sends when this phone subscribes, or attaches again after a lost connection: the status, where the
     * output resumes, the output so far in as many frames as it takes, then the grid (host-ports terminal/ws/output.rs).
     * Another [epoch] is another shell.
     */
    fun attach(vararg history: String, epoch: Long = this.epoch) {
        if (epoch != this.epoch) position = 0L
        this.epoch = epoch
        frames.handleTerminalStatus("env-1", frame("terminal_status").put("status", "running").put("live", true))
        resume = frame("terminal_resume").put("cursor", cursor())
        history.forEach(::output)
        frames.handleTerminalResized("env-1", frame("terminal_resized").put("cols", 80).put("rows", 24))
    }

    private fun cursor() = JSONObject().put("epoch", epoch).put("position", position)
    private val shown = MutableStateFlow(base.workspace.value)
    override val workspace: StateFlow<WorkspaceSnapshot> get() = shown

    /** Two machines; the first has threads in two folders. */
    fun showWorkspace(miniOnline: Boolean = false) {
        fun machine(id: String, name: String, online: Boolean) = HostConnectionSummary(
            id = id, name = name, routeKind = ConnectionRouteKind.PEN_RELAY, endpointSummary = "", isActive = online, isOnline = online,
        )
        fun thread(id: String, folder: String, usedAt: Long) = ThreadSummary(
            id = "env-1::$id", title = id, projectName = "", environmentName = "Studio", updatedRelativeLabel = "",
            environmentId = "env-1", workspaceRoot = folder, updatedEpochMs = usedAt,
        )
        shown.value = shown.value.copy(
            hosts = listOf(machine("env-1", "Studio", true), machine("env-2", "Mini", miniOnline)),
            threads = listOf(thread("thr-1", "/home/jun/repo", 2L), thread("thr-2", "/home/jun/other", 1L), thread("bot", "~", 3L)),
        )
    }

    fun outputFrame(data: String, advance: Boolean = true): JSONObject {
        if (advance) position += data.toByteArray().size
        return frame("terminal_output").put("data", data).put("cursor", cursor())
    }

    fun output(data: String) = frames.handleTerminalOutput("env-1", outputFrame(data))

    fun exit(reason: String) = frames.handleTerminalExited("env-1", frame("terminal_exited").put("reason", reason))

    fun frame(type: String): JSONObject = JSONObject().put("type", type).put("subId", "sub-1").put("terminalId", "t1")

    private fun answer(method: String, params: JSONObject): CoreValueResult<String> {
        requests += method to params
        fun terminal(id: String, cwd: String) = JSONObject().put("terminalId", id).put("threadId", params.optString("threadId"))
            .put("cwd", cwd).put("title", "Shell").put("cols", 80).put("rows", 24).put("live", true)
        return CoreValueResult.Success(
            when (method) {
                "terminal_list" -> {
                    val open = if (params.optString("threadId") == "thr-1") listOf(terminal("t1", "/home/jun/repo")) else emptyList()
                    JSONObject().put("terminals", JSONArray(open))
                }
                "terminal_open" -> JSONObject().put("terminal", terminal(params.getString("terminalId"), params.getString("cwd")))
                "start_thread" -> JSONObject().put("threadId", "thr-new")
                else -> JSONObject()
            }.toString(),
        )
    }

    private fun send(frame: JSONObject): Boolean {
        if (!connected) return false
        when (frame.getString("type")) {
            "terminal_input" -> inputs += frame.getString("data")
            "terminal_resize" -> resizes += frame.getInt("cols") to frame.getInt("rows")
        }
        return true
    }

    private val surfaces = LiveGoatCoreClientDevSurfaces(
        performRpc = { _, method, params, _ -> answer(method, params) },
        subscribeTopic = { _, _, _, _ -> connected },
        sendFireAndForget = { _, frame -> send(frame) },
        terminalState = frames,
        subscribeTopicWithId = { _, _, _, _ -> if (connected) "surface-sub" else null },
        unsubscribeTopic = { _, _ -> },
    )

    override fun threadKey(environmentId: String, threadId: String) =
        HostScopedThreadId.format(environmentId, HostScopedThreadId.parse(threadId).threadId)
    override suspend fun loadTerminalSnapshot(threadId: String?) = surfaces.loadTerminalSnapshot(threadId)
    override suspend fun selectTerminalSession(sessionId: String) = surfaces.selectTerminalSession(sessionId)
    override suspend fun sendTerminalInput(sessionId: String, input: String) = surfaces.sendTerminalInput(sessionId, input)
    override suspend fun reconnectTerminalSession(sessionId: String) = surfaces.reconnectTerminalSession(sessionId)
    override fun observeTerminalSession(sessionId: String) = frames.observeSession(sessionId)
    override suspend fun resizeTerminalSession(sessionId: String, cols: Int, rows: Int, threadId: String?) =
        surfaces.resizeTerminalSession(sessionId, cols, rows, threadId)
    override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?) =
        answer(method, params)
    override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?) =
        if (connected) "sub-1" else null
    override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    override fun terminalRawOutput(sessionId: String) = frames.rawOutput(sessionId)
    override fun terminalAccess(environmentId: String?) = access
}

internal fun routed(raw: String) = RustNormalizedHostFrame(
    kindName = "", domainName = "", wireType = JSONObject(raw).getString("type"), subId = null, reqId = null, machineNodeId = null,
    machineName = null, threadId = null, itemId = null, botId = null, boardId = null, terminalId = null, cwd = null, sequence = null,
    epoch = null, ok = null, count = null, errorCode = null, errorMessage = null, hasReplayGap = false, requiresResync = false, rawJson = raw,
)
