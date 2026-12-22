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
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ExtendedThreadOperationsClient
import si.goat.mobile.features.threads.WorktreeRemoveTarget

data class StorageCleanupReportSummary(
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
    val busy: Boolean = false,
    val statusMessage: String? = null,
    val errorMessage: String? = null,
)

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
        if (clean.isEmpty() || clean.length > MAX_PATH_LEN || clean.any(Char::isISOControl)) return null
        return JSONObject().put("workspaceRoot", clean)
    }

    fun parseStorageCleanupReportFrame(root: JSONObject): StorageCleanupReportSummary? {
        if (root.optString("type", "") != "storage_cleanup_report") return null
        val report = root.optJSONObject("report") ?: return null
        val counts = report.optJSONObject("counts") ?: JSONObject()
        return StorageCleanupReportSummary(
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

    fun parseStorageCleanupRunFrame(root: JSONObject): StorageCleanupRunSummary? {
        if (root.optString("type", "") != "storage_cleanup_run") return null
        val run = root.optJSONObject("run") ?: return null
        val runId = run.optString("runId", "").trim().ifEmpty { return null }
        return StorageCleanupRunSummary(
            runId = runId,
            number = run.optLong("number", 0L),
            state = run.optString("state", "running"),
            trigger = run.optString("trigger", "manual"),
            startedAt = run.optString("startedAt", ""),
            error = run.optString("error", "").trim().ifEmpty { null },
        )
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
 * `U-P1-6` (`import_from_dev`, `dismiss_dev_import_offer`, `open_project_folder`).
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

    private fun isKo(): Boolean = GoatTokens.isKoreanLocale(localeProvider())

    fun startSubscription() {
        val rpc = liveRpc ?: return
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
        val rpc = liveRpc ?: return
        cleanupSubId?.let { id ->
            rpc.unsubscribeLiveViewTopic(environmentId, id)
            cleanupSubId = null
        }
        _state.update { it.copy(subscribed = false) }
    }

    fun onHostFrame(root: JSONObject): Boolean {
        return when (root.optString("type", "")) {
            "storage_cleanup_report" -> {
                val report = HostStorageCleanupCodec.parseStorageCleanupReportFrame(root) ?: return false
                _state.update { it.copy(latestReport = report, errorMessage = null) }
                true
            }
            "storage_cleanup_run" -> {
                val run = HostStorageCleanupCodec.parseStorageCleanupRunFrame(root) ?: return false
                _state.update { it.copy(activeRun = run, errorMessage = run.error) }
                true
            }
            else -> false
        }
    }

    fun runCleanup(background: Boolean = false) {
        val ops = extendedOps ?: return
        runOp {
            when (val res = ops.runStorageCleanup(environmentId, background)) {
                is CoreValueResult.Success -> _state.update {
                    it.copy(
                        statusMessage = if (isKo()) "스토리지 정리를 시작했습니다." else "Storage cleanup started.",
                        errorMessage = null,
                    )
                }
                is CoreValueResult.Failure -> setError(res.message)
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
        runOp {
            when (val res = ops.removeWorktree(environmentId, target, force, deleteBranch, deleteUnsavedBranch)) {
                is CoreValueResult.Success -> _state.update {
                    it.copy(
                        statusMessage = if (isKo()) "워크트리를 제거했습니다." else "Worktree removed.",
                        errorMessage = null,
                    )
                }
                is CoreValueResult.Failure -> setError(res.message)
            }
        }
    }

    fun cancelProjectClone(cloneId: String) {
        val ops = extendedOps ?: return
        runOp { applyActionResult(ops.cancelProjectClone(environmentId, cloneId), "Project clone cancelled.", "프로젝트 복제를 취소했습니다.") }
    }

    fun openMachine(machineNodeId: String, machineName: String) {
        val ops = extendedOps ?: return
        runOp { applyActionResult(ops.openMachine(environmentId, machineNodeId, machineName), "Opened $machineName.", "$machineName 머신을 열었습니다.") }
    }

    fun importFromDev() {
        val rpc = liveRpc ?: return
        runOp {
            when (val res = rpc.performLiveViewRpc(environmentId, "import_from_dev", JSONObject(), "crq-${UUID.randomUUID()}")) {
                is CoreValueResult.Success -> {
                    val json = runCatching { JSONObject(res.value) }.getOrElse { JSONObject() }
                    val report = HostStorageCleanupCodec.parseDevImportReport(json)
                    _state.update {
                        it.copy(
                            devImportReport = report,
                            statusMessage = if (isKo()) "GOAT 2 (Dev) 설정을 가져왔습니다." else "Imported settings from GOAT 2 (Dev).",
                            errorMessage = null,
                        )
                    }
                }
                is CoreValueResult.Failure -> setError(res.message)
            }
        }
    }

    fun dismissDevImportOffer() {
        val rpc = liveRpc ?: return
        runOp {
            when (val res = rpc.performLiveViewRpc(environmentId, "dismiss_dev_import_offer", JSONObject(), "crq-${UUID.randomUUID()}")) {
                is CoreValueResult.Success -> _state.update {
                    it.copy(devImportDismissed = true, errorMessage = null)
                }
                is CoreValueResult.Failure -> setError(res.message)
            }
        }
    }

    fun openProjectFolder(workspaceRoot: String) {
        val rpc = liveRpc ?: return
        val params = HostStorageCleanupCodec.openProjectFolderParams(workspaceRoot) ?: run {
            setError(if (isKo()) "유효하지 않은 프로젝트 경로입니다." else "Invalid project folder path.")
            return
        }
        runOp {
            when (val res = rpc.performLiveViewRpc(environmentId, "open_project_folder", params, "crq-${UUID.randomUUID()}")) {
                is CoreValueResult.Success -> _state.update {
                    it.copy(
                        statusMessage = if (isKo()) "프로젝트 폴더를 열었습니다." else "Opened project folder.",
                        errorMessage = null,
                    )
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
