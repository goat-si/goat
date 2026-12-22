package si.goat.mobile.features.settings.storage

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.util.Locale
import java.util.UUID
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ExtendedThreadOperationsClient
import si.goat.mobile.features.threads.WorktreeRemoveTarget

data class StorageCleanupReportSummary(
    val subId: String = "",
    val trigger: String,
    val startedAt: String,
    val finishedAt: String,
    val removedCount: Long,
    val keptCount: Long,
    val failedCount: Long,
    val omittedCount: Long,
    val bytesFreed: Long,
    val runId: String? = null,
)

data class StorageCleanupRunSummary(
    val subId: String = "",
    val runId: String,
    val number: Long,
    val state: String,
    val trigger: String,
    val startedAt: String,
    val error: String? = null,
)

data class DevImportReportSummary(
    val settingsStatus: String,
    val providerInstancesStatus: String,
    val providerInstancesImported: Int,
    val projectsStatus: String,
    val projectsImported: Int,
    val projectsSkipped: Int,
    val approvedSetupScriptsStatus: String,
    val approvedSetupScriptsImported: Int,
)

data class WorktreeRemovalCandidate(
    val threadId: String?,
    val branchLabel: String,
    val path: String,
)

data class ActiveProjectCloneItem(
    val cloneId: String,
    val label: String,
)

data class HostStorageCleanupUiState(
    val subscribed: Boolean = false,
    val latestReport: StorageCleanupReportSummary? = null,
    val activeRun: StorageCleanupRunSummary? = null,
    val devImportReport: DevImportReportSummary? = null,
    val devImportDismissed: Boolean = false,
    val activeOps: Int = 0,
    val inFlightOps: Set<String> = emptySet(),
    val statusMessage: String? = null,
    val errorMessage: String? = null,
) {
    val busy: Boolean get() = activeOps > 0
}

/**
 * Pure closed-schema JSON codecs for `storage_cleanup_report`/`storage_cleanup_run` frames and
 * `U-P1-6` RPCs (`import_from_dev`, `dismiss_dev_import_offer`, `open_project_folder`).
 */
object HostStorageCleanupCodec {
    private const val MAX_PATH_LEN = 4096

    /**
     * `ClientFrame::OpenProjectFolder` (`client_frame_settings_projects.rs:410`, `phone_policy.rs:512`):
     * phones MUST omit `machine` (remote add is desktop-only).
     */
    fun openProjectFolderParams(workspaceRoot: String): JSONObject? {
        val clean = workspaceRoot.trim()
        if (clean.isEmpty() || clean.length > MAX_PATH_LEN) return null
        if (clean.any { it.isISOControl() || it == '\u2028' || it == '\u2029' }) return null
        return JSONObject().put("workspaceRoot", clean)
    }

    fun parseStorageCleanupReportPayload(report: JSONObject, subId: String = ""): StorageCleanupReportSummary {
        val counts = report.optJSONObject("counts") ?: JSONObject()
        return StorageCleanupReportSummary(
            subId = subId,
            trigger = report.optString("trigger", "manual"),
            startedAt = report.optString("startedAt", ""),
            finishedAt = report.optString("finishedAt", ""),
            removedCount = counts.optLong("removed", 0L),
            keptCount = counts.optLong("kept", 0L),
            failedCount = counts.optLong("failed", 0L),
            omittedCount = report.optLong("omittedCount", 0L),
            bytesFreed = report.optLong("bytesFreed", 0L),
            runId = report.optString("runId", "").trim().ifEmpty { null },
        )
    }

    fun parseStorageCleanupRunPayload(run: JSONObject, subId: String = ""): StorageCleanupRunSummary? {
        val runId = run.optString("runId", "").trim().ifEmpty { return null }
        return StorageCleanupRunSummary(
            subId = subId,
            runId = runId,
            number = run.optLong("number", 0L),
            state = run.optString("state", "running"),
            trigger = run.optString("trigger", "manual"),
            startedAt = run.optString("startedAt", ""),
            error = run.optString("error", "").trim().ifEmpty { null },
        )
    }

    fun parseStorageCleanupReportFrame(root: JSONObject): StorageCleanupReportSummary? {
        if (root.optString("type", "") != "storage_cleanup_report") return null
        val subId = root.optString("subId", "").trim()
        val report = root.optJSONObject("report") ?: return null
        return parseStorageCleanupReportPayload(report, subId)
    }

    fun parseStorageCleanupRunFrame(root: JSONObject): StorageCleanupRunSummary? {
        if (root.optString("type", "") != "storage_cleanup_run") return null
        val subId = root.optString("subId", "").trim()
        val run = root.optJSONObject("run") ?: return null
        return parseStorageCleanupRunPayload(run, subId)
    }

    fun parseDevImportReport(root: JSONObject): DevImportReportSummary? {
        val obj = root.optJSONObject("devImport")
            ?: root.optJSONObject("value")?.optJSONObject("devImport")
            ?: root
        if (!obj.has("settings") && !obj.has("providerInstances") && !obj.has("projects")) return null
        return DevImportReportSummary(
            settingsStatus = obj.optString("settings", "not_found"),
            providerInstancesStatus = obj.optString("providerInstances", "not_found"),
            providerInstancesImported = obj.optInt("providerInstancesImported", 0),
            projectsStatus = obj.optString("projects", "not_found"),
            projectsImported = obj.optInt("projectsImported", 0),
            projectsSkipped = obj.optInt("projectsSkipped", 0),
            approvedSetupScriptsStatus = obj.optString("approvedSetupScripts", "not_found"),
            approvedSetupScriptsImported = obj.optInt("approvedSetupScriptsImported", 0),
        )
    }
}

/**
 * Controller wiring `U-P0-8` storage/worktree/clone/machine RPCs (`subscribe_storage_cleanup`,
 * `run_storage_cleanup`, `remove_worktree`, `cancel_project_clone`, `open_machine`) and
 * `U-P1-6` (`import_from_dev`, `dismiss_dev_import_offer`, `open_project_folder`) with
 * `subId` isolation, duplicate-op guards, fail-closed JSON parsing, and EN/KO `local_ui_only` copy.
 */
internal class HostStorageCleanupController(
    private val environmentId: String?,
    private val extendedOps: ExtendedThreadOperationsClient?,
    private val liveRpc: LiveViewHostRpc?,
    private val scope: CoroutineScope,
    private val localeProvider: () -> Locale = { Locale.getDefault() },
) {
    private val _state = MutableStateFlow(HostStorageCleanupUiState())
    val state: StateFlow<HostStorageCleanupUiState> = _state.asStateFlow()
    private var cleanupSubId: String? = null
    private var unregisterFrameBus: (() -> Unit)? = null

    private fun isKo(): Boolean = GoatTokens.isKoreanLocale(localeProvider())

    fun startSubscription() {
        val rpc = liveRpc ?: return
        if (unregisterFrameBus == null) {
            val expectedEnv = environmentId?.trim()?.takeIf { it.isNotEmpty() }
            unregisterFrameBus = HostLiveFeatureFrameBus.register { frameEnv, root ->
                if (expectedEnv == null || frameEnv == expectedEnv) {
                    onHostFrame(root)
                }
            }
        }
        if (cleanupSubId != null) return
        val envTag = environmentId?.trim().orEmpty().ifEmpty { "default" }
        cleanupSubId = rpc.subscribeLiveViewTopicWithId(
            scopeId = "storage-cleanup:$envTag",
            environmentId = environmentId,
            topic = "subscribe_storage_cleanup",
            params = null,
        )
        if (cleanupSubId != null) {
            _state.update { it.copy(subscribed = true) }
        }
    }

    fun stopSubscription() {
        unregisterFrameBus?.invoke()
        unregisterFrameBus = null
        val rpc = liveRpc ?: return
        cleanupSubId?.let { id ->
            rpc.unsubscribeLiveViewTopic(environmentId, id)
            cleanupSubId = null
        }
        _state.update { it.copy(subscribed = false) }
    }

    fun onHostFrame(root: JSONObject): Boolean {
        val expectedSub = cleanupSubId
        return when (root.optString("type", "")) {
            "storage_cleanup_report" -> {
                val report = HostStorageCleanupCodec.parseStorageCleanupReportFrame(root) ?: return false
                if (expectedSub != null && report.subId != expectedSub) return false
                _state.update { it.copy(latestReport = report, errorMessage = null) }
                true
            }
            "storage_cleanup_run" -> {
                val run = HostStorageCleanupCodec.parseStorageCleanupRunFrame(root) ?: return false
                if (expectedSub != null && run.subId != expectedSub) return false
                _state.update { it.copy(activeRun = run, errorMessage = run.error) }
                true
            }
            else -> false
        }
    }

    fun runCleanup(background: Boolean = false) {
        val ops = extendedOps ?: return
        runOp("run_storage_cleanup") {
            when (val res = ops.runStorageCleanup(environmentId, background)) {
                is CoreValueResult.Success -> {
                    val container = res.value.optJSONObject("value") ?: res.value
                    val runObj = container.optJSONObject("storageCleanupRun")
                        ?: container.optJSONObject("run")
                        ?: container.takeIf { it.has("runId") }
                    val reportObj = container.optJSONObject("storageCleanupReport")
                        ?: container.optJSONObject("report")
                    val parsedRun = runObj?.let { HostStorageCleanupCodec.parseStorageCleanupRunPayload(it) }
                    val parsedReport = reportObj?.let { HostStorageCleanupCodec.parseStorageCleanupReportPayload(it) }
                    _state.update {
                        it.copy(
                            activeRun = parsedRun ?: it.activeRun,
                            latestReport = parsedReport ?: it.latestReport,
                            statusMessage = if (isKo()) "스토리지 정리를 시작했습니다." else "Storage cleanup started.",
                            errorMessage = parsedRun?.error,
                        )
                    }
                }
                is CoreValueResult.Failure -> setFailure(res)
            }
        }
    }

    fun removeWorktree(
        target: WorktreeRemoveTarget,
        force: Boolean = false,
        deleteBranch: Boolean = false,
        deleteUnsavedBranch: Boolean = false,
    ) {
        val ops = extendedOps ?: return
        val opKey = "remove_worktree:$target"
        runOp(opKey) {
            when (val res = ops.removeWorktree(environmentId, target, force, deleteBranch, deleteUnsavedBranch)) {
                is CoreValueResult.Success -> _state.update {
                    it.copy(
                        statusMessage = if (isKo()) "워크트리를 제거했습니다." else "Worktree removed.",
                        errorMessage = null,
                    )
                }
                is CoreValueResult.Failure -> setFailure(res)
            }
        }
    }

    fun cancelProjectClone(cloneId: String) {
        val ops = extendedOps ?: return
        if (cloneId.trim().isEmpty()) return
        runOp("cancel_project_clone:$cloneId") {
            applyActionResult(ops.cancelProjectClone(environmentId, cloneId), "Project clone cancelled.", "프로젝트 복제를 취소했습니다.")
        }
    }

    fun openMachine(machineNodeId: String, machineName: String) {
        val ops = extendedOps ?: return
        if (machineNodeId.trim().isEmpty()) return
        runOp("open_machine:$machineNodeId") {
            applyActionResult(ops.openMachine(environmentId, machineNodeId, machineName), "Opened $machineName.", "$machineName 머신을 열었습니다.")
        }
    }

    fun importFromDev() {
        val rpc = liveRpc ?: return
        runOp("import_from_dev") {
            when (val res = rpc.performLiveViewRpc(environmentId, "import_from_dev", JSONObject(), "crq-${UUID.randomUUID()}")) {
                is CoreValueResult.Success -> {
                    val json = runCatching { JSONObject(res.value) }.getOrNull()
                    val report = json?.let(HostStorageCleanupCodec::parseDevImportReport)
                    if (report == null) {
                        setError(if (isKo()) "Dev 설정 가져오기 응답을 파싱하지 못했습니다." else "Malformed Dev import response.")
                    } else {
                        _state.update {
                            it.copy(
                                devImportReport = report,
                                statusMessage = if (isKo()) "GOAT 2 (Dev) 설정을 가져왔습니다." else "Imported settings from GOAT 2 (Dev).",
                                errorMessage = null,
                            )
                        }
                    }
                }
                is CoreValueResult.Failure -> setFailure(res)
            }
        }
    }

    fun dismissDevImportOffer() {
        val rpc = liveRpc ?: return
        runOp("dismiss_dev_import_offer") {
            when (val res = rpc.performLiveViewRpc(environmentId, "dismiss_dev_import_offer", JSONObject(), "crq-${UUID.randomUUID()}")) {
                is CoreValueResult.Success -> _state.update { it.copy(devImportDismissed = true, errorMessage = null) }
                is CoreValueResult.Failure -> setFailure(res)
            }
        }
    }

    fun openProjectFolder(workspaceRoot: String) {
        val rpc = liveRpc ?: return
        val params = HostStorageCleanupCodec.openProjectFolderParams(workspaceRoot) ?: run {
            setError(if (isKo()) "유효하지 않은 프로젝트 경로입니다." else "Invalid project folder path.")
            return
        }
        runOp("open_project_folder") {
            when (val res = rpc.performLiveViewRpc(environmentId, "open_project_folder", params, "crq-${UUID.randomUUID()}")) {
                is CoreValueResult.Success -> _state.update {
                    it.copy(
                        statusMessage = if (isKo()) "프로젝트 폴더를 열었습니다." else "Opened project folder.",
                        errorMessage = null,
                    )
                }
                is CoreValueResult.Failure -> setFailure(res)
            }
        }
    }

    private fun setFailure(failure: CoreValueResult.Failure) {
        if (failure.errorCode == "local_ui_only") {
            setError(
                if (isKo()) "이 작업은 호스트 데스크톱 앱에서만 실행할 수 있습니다."
                else "This action is only available on the host desktop app.",
            )
            return
        }
        setError(failure.message)
    }

    private fun applyActionResult(result: CoreActionResult, enOk: String, koOk: String) {
        when (result) {
            CoreActionResult.Accepted -> _state.update { it.copy(statusMessage = if (isKo()) koOk else enOk, errorMessage = null) }
            is CoreActionResult.QueuedOffline -> _state.update { it.copy(statusMessage = result.message, errorMessage = null) }
            is CoreActionResult.Unavailable -> setError(result.reason)
            is CoreActionResult.Rejected -> {
                if (result.reason == "local_ui_only") {
                    setError(if (isKo()) "이 작업은 호스트 데스크톱 앱에서만 실행할 수 있습니다." else "This action is only available on the host desktop app.")
                } else {
                    setError(result.message)
                }
            }
        }
    }

    private fun setError(message: String) {
        _state.update {
            it.copy(errorMessage = message.ifBlank { if (isKo()) "요청을 처리하지 못했습니다." else "Request failed." })
        }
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
                _state.update {
                    it.copy(activeOps = (it.activeOps - 1).coerceAtLeast(0), inFlightOps = it.inFlightOps - opKey)
                }
            }
        }
    }
}
