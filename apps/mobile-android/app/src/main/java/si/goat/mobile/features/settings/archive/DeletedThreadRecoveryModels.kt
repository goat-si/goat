package si.goat.mobile.features.settings.archive

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.time.Instant
import java.time.temporal.ChronoUnit
import java.util.Locale
import java.util.UUID
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc

/** Wire summary of a 7-day soft-delete recovery receipt (`crates/goat2-contracts/src/delete_receipt.rs`). */
data class DeletedThreadReceipt(
    val receiptId: String,
    val threadId: String,
    val title: String?,
    val projectId: String?,
    val branch: String?,
    val deletedAt: String,
    val expiresAt: String,
    val restoredAt: String? = null,
) {
    /** Whole days remaining before permanent expiry relative to [now], or null if unparseable. */
    fun remainingDays(now: Instant = Instant.now()): Long? = runCatching {
        val exp = Instant.parse(expiresAt)
        ChronoUnit.DAYS.between(now, exp).coerceAtLeast(0L)
    }.getOrNull()
}

enum class PendingReceiptAction { RESTORE, PURGE }

data class PendingReceiptOp(
    val receiptId: String,
    val action: PendingReceiptAction,
)

data class DeletedThreadRecoveryUiState(
    val receipts: List<DeletedThreadReceipt> = emptyList(),
    val isLoading: Boolean = false,
    val hasLoaded: Boolean = false,
    val pendingOp: PendingReceiptOp? = null,
    val errorMessage: String? = null,
    val statusMessage: String? = null,
)

/**
 * Pure fail-closed JSON codec for `list_delete_receipts`, `restore_deleted_thread`, and
 * `purge_delete_receipt` (`crates/goat2-contracts/src/subscribe/client_frame_thread_lifecycle.rs:509-555`,
 * `phone_policy.rs:347-349`).
 */
object DeletedThreadRecoveryCodec {
    private const val MAX_ID_LEN = 256

    fun validReceiptId(raw: String?): String? {
        val trimmed = raw?.trim().orEmpty()
        if (trimmed.isEmpty() || trimmed.length > MAX_ID_LEN) return null
        if (trimmed.any { it.isISOControl() || it.isWhitespace() || it == '\u2028' || it == '\u2029' }) return null
        return trimmed
    }

    fun listReceiptsParams(): JSONObject = JSONObject()

    fun receiptActionParams(receiptId: String): JSONObject? {
        val clean = validReceiptId(receiptId) ?: return null
        return JSONObject().put("receiptId", clean)
    }

    fun parseDeleteReceipts(root: JSONObject): List<DeletedThreadReceipt> {
        val container = root.optJSONObject("value") ?: root
        val arr: JSONArray = container.optJSONArray("deleteReceipts") ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val receiptId = validReceiptId(obj.optStringOrNull("receiptId")) ?: continue
                val threadId = obj.optStringOrNull("threadId")?.trim()?.takeIf { it.isNotEmpty() } ?: continue
                val restoredAt = obj.optStringOrNull("restoredAt")?.trim()?.takeIf { it.isNotEmpty() }
                if (restoredAt != null) continue
                val deletedAt = obj.optStringOrNull("deletedAt").orEmpty()
                val expiresAt = obj.optStringOrNull("expiresAt").orEmpty()
                add(
                    DeletedThreadReceipt(
                        receiptId = receiptId,
                        threadId = threadId,
                        title = obj.optStringOrNull("title")?.trim()?.takeIf { it.isNotEmpty() },
                        projectId = obj.optStringOrNull("projectId")?.trim()?.takeIf { it.isNotEmpty() },
                        branch = obj.optStringOrNull("branch")?.trim()?.takeIf { it.isNotEmpty() },
                        deletedAt = deletedAt,
                        expiresAt = expiresAt,
                        restoredAt = null,
                    ),
                )
            }
        }
    }

    private fun JSONObject.optStringOrNull(key: String): String? =
        if (has(key) && !isNull(key)) optString(key, "").takeIf { it.isNotEmpty() } else null
}

/**
 * State controller for 7-day deleted thread recovery (`U-P0-12`, mirroring Web `ArchivedThreadsPage.tsx:55-248`).
 * Serializes per-receipt actions, discards stale load responses via generation numbers, and emits EN/KO feedback.
 */
internal class DeletedThreadRecoveryController(
    private val rpc: LiveViewHostRpc?,
    private val environmentId: String?,
    private val scope: CoroutineScope,
    private val onRestored: ((receiptId: String, threadId: String?) -> Unit)? = null,
    private val onPurged: ((receiptId: String) -> Unit)? = null,
    private val localeProvider: () -> Locale = { Locale.getDefault() },
) {
    private val _state = MutableStateFlow(DeletedThreadRecoveryUiState())
    val state: StateFlow<DeletedThreadRecoveryUiState> = _state.asStateFlow()
    private var loadGeneration: Long = 0L
    private var loadJob: Job? = null
    private var opJob: Job? = null

    private fun isKo(): Boolean = GoatTokens.isKoreanLocale(localeProvider())

    fun cancel() {
        loadGeneration += 1
        loadJob?.cancel()
        loadJob = null
        opJob?.cancel()
        opJob = null
        _state.update { it.copy(isLoading = false, pendingOp = null) }
    }

    fun load() {
        val live = rpc ?: run {
            _state.update {
                it.copy(
                    isLoading = false,
                    hasLoaded = true,
                    errorMessage = null,
                    receipts = emptyList(),
                )
            }
            return
        }
        val gen = ++loadGeneration
        loadJob?.cancel()
        _state.update { current ->
            current.copy(
                isLoading = !current.hasLoaded,
                errorMessage = null,
            )
        }
        loadJob = scope.launch {
            try {
                val res = live.performLiveViewRpc(
                    environmentId = environmentId,
                    method = "list_delete_receipts",
                    params = DeletedThreadRecoveryCodec.listReceiptsParams(),
                    clientRequestId = "crq-${UUID.randomUUID()}",
                )
                if (gen != loadGeneration) return@launch
                when (res) {
                    is CoreValueResult.Success -> {
                        val json = runCatching { JSONObject(res.value) }.getOrNull()
                        if (json == null) {
                            _state.update {
                                it.copy(
                                    hasLoaded = true,
                                    errorMessage = if (isKo()) {
                                        "삭제된 스레드 응답을 파싱하지 못했습니다."
                                    } else {
                                        "Malformed delete receipts response."
                                    },
                                )
                            }
                            return@launch
                        }
                        val receipts = DeletedThreadRecoveryCodec.parseDeleteReceipts(json)
                        _state.update {
                            it.copy(
                                receipts = receipts,
                                hasLoaded = true,
                                errorMessage = null,
                            )
                        }
                    }
                    is CoreValueResult.Failure -> {
                        val msg = res.message.ifBlank {
                            if (isKo()) "삭제된 스레드 목록을 불러오지 못했습니다." else "Could not load recently deleted threads."
                        }
                        _state.update {
                            it.copy(
                                hasLoaded = true,
                                errorMessage = msg,
                            )
                        }
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                if (gen == loadGeneration) {
                    _state.update {
                        it.copy(
                            hasLoaded = true,
                            errorMessage = if (isKo()) {
                                "삭제된 스레드 목록을 불러오지 못했습니다."
                            } else {
                                "Could not load recently deleted threads."
                            },
                        )
                    }
                }
            } finally {
                if (gen == loadGeneration) _state.update { it.copy(isLoading = false) }
            }
        }
    }

    fun restore(receiptId: String) {
        val live = rpc ?: return
        if (_state.value.pendingOp != null) return
        val params = DeletedThreadRecoveryCodec.receiptActionParams(receiptId) ?: run {
            _state.update {
                it.copy(
                    errorMessage = if (isKo()) "유효하지 않은 복구 영수증 ID입니다." else "Invalid recovery receipt ID.",
                )
            }
            return
        }
        _state.update {
            it.copy(
                pendingOp = PendingReceiptOp(receiptId, PendingReceiptAction.RESTORE),
                errorMessage = null,
                statusMessage = null,
            )
        }
        opJob = scope.launch {
            try {
                val res = live.performLiveViewRpc(
                    environmentId = environmentId,
                    method = "restore_deleted_thread",
                    params = params,
                    clientRequestId = "crq-${UUID.randomUUID()}",
                )
                when (res) {
                    is CoreValueResult.Success -> {
                        loadGeneration += 1
                        val restoredThreadId = runCatching {
                            val root = JSONObject(res.value)
                            val container = root.optJSONObject("value") ?: root
                            container.optString("threadId", "").takeIf { it.isNotBlank() }
                        }.getOrNull()
                        _state.update { current ->
                            current.copy(
                                receipts = current.receipts.filterNot { it.receiptId == receiptId },
                                errorMessage = null,
                                statusMessage = if (isKo()) "스레드를 복원했습니다." else "Thread restored.",
                            )
                        }
                        onRestored?.invoke(receiptId, restoredThreadId)
                    }
                    is CoreValueResult.Failure -> {
                        _state.update {
                            it.copy(
                                errorMessage = res.message.ifBlank {
                                    if (isKo()) "스레드를 복원하지 못했습니다." else "Could not restore deleted thread."
                                },
                            )
                        }
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                _state.update {
                    it.copy(
                        errorMessage = if (isKo()) "스레드를 복원하지 못했습니다." else "Could not restore deleted thread.",
                    )
                }
            } finally {
                _state.update { cur -> if (cur.pendingOp?.receiptId == receiptId) cur.copy(pendingOp = null) else cur }
            }
        }
    }

    fun purge(receiptId: String) {
        val live = rpc ?: return
        if (_state.value.pendingOp != null) return
        val params = DeletedThreadRecoveryCodec.receiptActionParams(receiptId) ?: run {
            _state.update {
                it.copy(
                    errorMessage = if (isKo()) "유효하지 않은 삭제 영수증 ID입니다." else "Invalid delete receipt ID.",
                )
            }
            return
        }
        _state.update {
            it.copy(
                pendingOp = PendingReceiptOp(receiptId, PendingReceiptAction.PURGE),
                errorMessage = null,
                statusMessage = null,
            )
        }
        opJob = scope.launch {
            try {
                val res = live.performLiveViewRpc(
                    environmentId = environmentId,
                    method = "purge_delete_receipt",
                    params = params,
                    clientRequestId = "crq-${UUID.randomUUID()}",
                )
                when (res) {
                    is CoreValueResult.Success -> {
                        loadGeneration += 1
                        _state.update { current ->
                            current.copy(
                                receipts = current.receipts.filterNot { it.receiptId == receiptId },
                                errorMessage = null,
                                statusMessage = if (isKo()) "복구 항목을 영구 삭제했습니다." else "Deleted permanently.",
                            )
                        }
                        onPurged?.invoke(receiptId)
                    }
                    is CoreValueResult.Failure -> {
                        _state.update {
                            it.copy(
                                errorMessage = res.message.ifBlank {
                                    if (isKo()) "영구 삭제하지 못했습니다." else "Could not permanently delete thread."
                                },
                            )
                        }
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                _state.update {
                    it.copy(
                        errorMessage = if (isKo()) "영구 삭제하지 못했습니다." else "Could not permanently delete thread.",
                    )
                }
            } finally {
                _state.update { cur -> if (cur.pendingOp?.receiptId == receiptId) cur.copy(pendingOp = null) else cur }
            }
        }
    }

    fun dismissError() = _state.update { it.copy(errorMessage = null) }
}
