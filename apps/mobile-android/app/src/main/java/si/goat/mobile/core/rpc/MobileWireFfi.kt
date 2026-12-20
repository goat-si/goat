package si.goat.mobile.core.rpc

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIReflectionSupport
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ProviderApprovalDecision
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction
import java.util.Locale

/** Delivery state matching Rust `FfiFeedRowDeliveryState` (`RS-8`). */
internal enum class FeedRowDeliveryState(val rustEnumName: String) {
    QUEUED("QUEUED"),
    SENDING("SENDING"),
    SENT("SENT"),
    DELIVERED("DELIVERED"),
    READ("READ"),
    FAILED("FAILED"),
}

/** Row input matching Rust `FfiFeedReadReceiptRow` (`RS-8`). */
internal data class FeedReadReceiptRow(
    val id: String,
    val isUser: Boolean,
    val delivery: FeedRowDeliveryState,
)

/**
 * Rust `mobile_wire_ffi` (`LANE-RS-9`) + `mobile_ui_contracts_ffi` (`LANE-RS-8`) UniFFI bridge
 * with a deterministic JVM fallback seam when the native `.so` library is not loaded in unit tests.
 */
internal object MobileWireFfi {
    private const val PKG: String = UniFFINativeClientBridge.PKG
    private const val TOP_LEVEL_CLASS: String = "$PKG.Goat_client_coreKt"

    data class PairedHost(
        val environmentId: String,
        val penNodeId: String? = null,
        val displayName: String? = null,
    )

    data class WireMachineRef(val nodeId: String, val name: String)

    data class ParsedRemoteThreadId(val machineNodeId: String, val rawThreadId: String)

    data class ContractValidation(
        val valid: Boolean,
        val errorCode: String? = null,
        val reason: String? = null,
    )

    /** Injectable seam for verifying Rust FFI delegation in JVM unit tests without `.so`. */
    interface Adapter {
        fun isValidHostEnvironmentId(raw: String): Boolean? = null
        fun isValidPenNodeId(raw: String): Boolean? = null
        fun parseRemoteThreadId(threadId: String): ParsedRemoteThreadId? = null
        fun encodeRemoteThreadId(nodeId: String, rawThreadId: String): String? = null
        fun resolveMachineRef(targetEnvId: String, pairedHosts: List<PairedHost>): WireMachineRef? = null
        fun resolvePenRelays(relays: List<String>, directEndpoints: List<String>, defaultRelays: List<String>): List<String>? = null
        fun isAssistantMarkdownStream(streamKind: String?): Boolean? = null
        fun isNoReplySuppressed(text: String): Boolean? = null
        fun resolveLatestReadUserRowId(rows: List<FeedReadReceiptRow>): String? = null
        fun projectThreadCaughtUpJson(rawJson: String): String? = null
        fun projectBoardReadResultJson(rawJson: String): String? = null
        fun projectBoardUpdateJson(rawJson: String): String? = null
        fun validatePhoneClientFrame(method: String, paramsJson: String): ContractValidation? = null
    }

    @Volatile
    private var testAdapter: Adapter? = null

    fun setTestAdapter(adapter: Adapter?) {
        testAdapter = adapter
    }

    fun resetTestAdapter() {
        testAdapter = null
    }

    private fun topLevelClassOrNull(): Class<*>? {
        if (!UniFFINativeClientBridge.isAvailable()) return null
        return UniFFIReflectionSupport.loadClassOrNull(TOP_LEVEL_CLASS)
    }

    private inline fun <reified T> callTopLevel(method: String, vararg args: Any?): T? =
        topLevelClassOrNull()?.let { cls ->
            runCatching { UniFFIReflectionSupport.invokeStatic(cls, method, *args) as? T }.getOrNull()
        }

    private val UUID_REGEX = Regex(
        "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$",
    )
    private val PEN_NODE_ID_REGEX = Regex("^[A-Z2-7]{26}$")
    private val EXACT_SILENT_MARKERS = setOf("nothing_to_do", "[nothing_to_do]", "no_report", "no_reply")
    private val NO_REPLY_PHRASES = setOf(
        "no response", "no reply", "no final message", "no further response",
        "no response needed", "no reply needed", "응답 없음", "답변 없음",
    )
    private const val NO_REPLY_WRAPPING = "()[]<>\"'*_.!…-—–。`~“”‘’"

    fun isValidHostEnvironmentId(raw: String): Boolean {
        testAdapter?.isValidHostEnvironmentId(raw)?.let { return it }
        callTopLevel<Boolean>("wireIsValidHostEnvironmentId", raw)?.let { return it }
        val trimmed = raw.trim()
        return trimmed.isNotEmpty() && !PEN_NODE_ID_REGEX.matches(trimmed) && UUID_REGEX.matches(trimmed)
    }

    fun isValidPenNodeId(raw: String): Boolean {
        testAdapter?.isValidPenNodeId(raw)?.let { return it }
        callTopLevel<Boolean>("wireIsValidPenNodeId", raw)?.let { return it }
        return PEN_NODE_ID_REGEX.matches(raw.trim())
    }

    fun parseRemoteThreadId(threadId: String): ParsedRemoteThreadId? {
        testAdapter?.parseRemoteThreadId(threadId)?.let { return it }
        topLevelClassOrNull()?.let { cls ->
            val call = runCatching {
                UniFFIReflectionSupport.invokeStatic(cls, "wireParseRemoteThreadId", threadId)?.let { raw ->
                    ParsedRemoteThreadId(
                        machineNodeId = UniFFIReflectionSupport.readString(raw, "machineNodeId"),
                        rawThreadId = UniFFIReflectionSupport.readString(raw, "rawThreadId"),
                    )
                }
            }
            if (call.isSuccess) return call.getOrNull()
        }
        if (!threadId.startsWith("goat2-remote:")) return null
        val rest = threadId.removePrefix("goat2-remote:")
        val sep = rest.indexOf(':')
        if (sep <= 0 || sep >= rest.lastIndex) return null
        val encodedNode = rest.substring(0, sep)
        val rawTid = rest.substring(sep + 1)
        val nodeId = decodeUriComponentStrict(encodedNode) ?: return null
        return if (nodeId.isNotEmpty() && rawTid.isNotEmpty()) ParsedRemoteThreadId(nodeId, rawTid) else null
    }

    fun encodeRemoteThreadId(nodeId: String, rawThreadId: String): String {
        testAdapter?.encodeRemoteThreadId(nodeId, rawThreadId)?.let { return it }
        callTopLevel<String>("wireEncodeRemoteThreadId", nodeId, rawThreadId)?.takeIf { it.isNotEmpty() }?.let { return it }
        return "goat2-remote:${encodeUriComponentStrict(nodeId)}:$rawThreadId"
    }

    fun resolveMachineRef(targetEnvId: String, pairedHosts: List<PairedHost>): WireMachineRef? {
        testAdapter?.resolveMachineRef(targetEnvId, pairedHosts)?.let { return it }
        topLevelClassOrNull()?.let { cls ->
            val hostClass = UniFFIReflectionSupport.loadClassOrNull("$PKG.FfiWirePairedHost")
            if (hostClass != null) {
                val ffiHosts = runCatching {
                    pairedHosts.map { h ->
                        UniFFIReflectionSupport.constructRecord(hostClass, h.environmentId, h.penNodeId, h.displayName)
                    }
                }.getOrNull()
                if (ffiHosts != null) {
                    val result = runCatching {
                        UniFFIReflectionSupport.invokeStatic(cls, "wireResolveMachineRef", targetEnvId, ffiHosts)
                    }
                    if (result.isSuccess) {
                        val raw = result.getOrNull() ?: return null
                        val nodeId = UniFFIReflectionSupport.readString(raw, "nodeId")
                        val name = UniFFIReflectionSupport.readString(raw, "name")
                        if (nodeId.isNotEmpty()) return WireMachineRef(nodeId, name.ifEmpty { nodeId })
                    } else if (result.exceptionOrNull() !is NoSuchMethodException) {
                        // Explicit Rust RoutingError::ConflatedPenNodeId / InvalidHostEnvironmentId fails closed.
                        return null
                    }
                }
            }
        }
        val trimmed = targetEnvId.trim()
        if (trimmed.isEmpty() || isValidPenNodeId(trimmed)) return null
        if (pairedHosts.any { it.penNodeId?.equals(trimmed, ignoreCase = false) == true && it.environmentId != trimmed }) {
            return null
        }
        val matched = pairedHosts.firstOrNull { it.environmentId == trimmed }
        val name = matched?.displayName?.trim()?.takeIf { it.isNotEmpty() } ?: trimmed
        return WireMachineRef(trimmed, name)
    }

    fun resolvePenRelays(
        relays: List<String>,
        directEndpoints: List<String>,
        defaultRelays: List<String>,
    ): List<String> {
        testAdapter?.resolvePenRelays(relays, directEndpoints, defaultRelays)?.let { return it }
        @Suppress("UNCHECKED_CAST")
        callTopLevel<List<String>>("wireResolvePenRelays", relays, directEndpoints, defaultRelays)?.let { return it }
        val cleanRelays = relays.map { it.trim() }.filter { it.isNotEmpty() }
        if (cleanRelays.isNotEmpty()) return cleanRelays
        val hasDirect = directEndpoints.any { it.trim().isNotEmpty() }
        return if (hasDirect) emptyList() else defaultRelays.map { it.trim() }.filter { it.isNotEmpty() }
    }

    fun isAssistantMarkdownStream(streamKind: String?): Boolean {
        testAdapter?.isAssistantMarkdownStream(streamKind)?.let { return it }
        callTopLevel<Boolean>("wireIsAssistantMarkdownStream", streamKind)?.let { return it }
        val trimmed = streamKind?.trim().orEmpty()
        return trimmed.isEmpty() || trimmed == "assistant_text"
    }

    fun isNoReplySuppressed(text: String): Boolean {
        testAdapter?.isNoReplySuppressed(text)?.let { return it }
        callTopLevel<Boolean>("isNoReplySuppressed", text)?.let { return it }
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return false
        val lower = trimmed.lowercase(Locale.US)
        if (lower in EXACT_SILENT_MARKERS) return true
        if (lower.startsWith("[silent]") && (lower.length == 8 || lower[8].isWhitespace())) return true
        val stripped = trimmed.trim { it.isWhitespace() || it in NO_REPLY_WRAPPING }.lowercase(Locale.US)
        return stripped in EXACT_SILENT_MARKERS || stripped in NO_REPLY_PHRASES
    }

    fun resolveLatestReadUserRowId(rows: List<FeedReadReceiptRow>): String? {
        testAdapter?.resolveLatestReadUserRowId(rows)?.let { return it }
        topLevelClassOrNull()?.let { cls ->
            val rowClass = UniFFIReflectionSupport.loadClassOrNull("$PKG.FfiFeedReadReceiptRow")
            if (rowClass != null) {
                val callResult = runCatching {
                    val ffiRows = rows.map { r ->
                        val ffiState = UniFFIReflectionSupport.enumConstant(
                            "$PKG.FfiFeedRowDeliveryState",
                            r.delivery.rustEnumName,
                        )
                        UniFFIReflectionSupport.constructRecord(rowClass, r.id, r.isUser, ffiState)
                    }
                    UniFFIReflectionSupport.invokeStatic(cls, "resolveLatestReadUserRowId", ffiRows) as? String
                }
                if (callResult.isSuccess) return callResult.getOrNull()
            }
        }
        for (i in rows.lastIndex downTo 0) {
            val row = rows[i]
            if (row.isUser && row.delivery == FeedRowDeliveryState.READ && row.id.isNotBlank()) {
                return row.id
            }
        }
        return null
    }

    fun projectThreadCaughtUpJson(rawJson: String): String? {
        testAdapter?.projectThreadCaughtUpJson(rawJson)?.let { return it }
        return callTopLevel<String>("wireProjectThreadCaughtUpJson", rawJson)?.takeIf { it.isNotBlank() }
    }

    fun projectBoardReadResultJson(rawJson: String): String? {
        testAdapter?.projectBoardReadResultJson(rawJson)?.let { return it }
        return callTopLevel<String>("wireProjectBoardReadResultJson", rawJson)?.takeIf { it.isNotBlank() }
    }

    fun projectBoardUpdateJson(rawJson: String): String? {
        testAdapter?.projectBoardUpdateJson(rawJson)?.let { return it }
        return callTopLevel<String>("wireProjectBoardUpdateJson", rawJson)?.takeIf { it.isNotBlank() }
    }

    fun validatePhoneClientFrame(method: String, paramsJson: String): ContractValidation {
        testAdapter?.validatePhoneClientFrame(method, paramsJson)?.let { return it }
        topLevelClassOrNull()?.let { cls ->
            runCatching {
                UniFFIReflectionSupport.invokeStatic(cls, "wireValidatePhoneClientFrame", method, paramsJson)?.let { raw ->
                    ContractValidation(
                        valid = UniFFIReflectionSupport.readBoolean(raw, "valid", true),
                        errorCode = UniFFIReflectionSupport.readNullableString(raw, "errorCode"),
                        reason = UniFFIReflectionSupport.readNullableString(raw, "reason"),
                    )
                }
            }.getOrNull()?.let { return it }
        }
        return ContractValidation(valid = true)
    }

    private fun encodeUriComponentStrict(value: String): String {
        val bytes = value.toByteArray(Charsets.UTF_8)
        val hex = "0123456789ABCDEF"
        val out = StringBuilder(bytes.size)
        for (byte in bytes) {
            val code = byte.toInt() and 0xFF
            val unescaped = code in 'A'.code..'Z'.code ||
                code in 'a'.code..'z'.code ||
                code in '0'.code..'9'.code ||
                code == '-'.code || code == '_'.code || code == '.'.code ||
                code == '!'.code || code == '~'.code || code == '*'.code ||
                code == '\''.code || code == '('.code || code == ')'.code
            if (unescaped) out.append(code.toChar())
            else out.append('%').append(hex[code ushr 4]).append(hex[code and 0x0F])
        }
        return out.toString()
    }

    private fun decodeUriComponentStrict(encoded: String): String? {
        val bytes = ByteArrayOutputStream()
        var i = 0
        while (i < encoded.length) {
            if (encoded[i] == '%') {
                if (i + 2 >= encoded.length) return null
                val parsed = encoded.substring(i + 1, i + 3).toIntOrNull(16) ?: return null
                bytes.write(parsed)
                i += 3
            } else {
                val cp = encoded.codePointAt(i)
                bytes.write(String(Character.toChars(cp)).toByteArray(Charsets.UTF_8))
                i += Character.charCount(cp)
            }
        }
        return runCatching {
            Charsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
                .decode(ByteBuffer.wrap(bytes.toByteArray()))
                .toString()
        }.getOrNull()
    }
}

/**
 * Compact Rust-validated `resolve_request` wire builder replacing deleted `LiveRequestWire.kt`.
 */
internal object LiveRequestWire {
    private fun validated(threadId: String, requestId: String, outcome: String, block: JSONObject.() -> Unit = {}): JSONObject =
        JSONObject().apply {
            put("threadId", threadId)
            put("requestId", requestId)
            put("outcome", outcome)
            block()
        }.also { payload ->
            val check = MobileWireFfi.validatePhoneClientFrame("resolve_request", payload.toString())
            if (!check.valid) {
                GoatCoreLog.w(
                    "resolve_request contract validation failed code=${check.errorCode ?: "unknown"} " +
                        "reason=${check.reason ?: ""}",
                )
            }
        }

    fun approval(threadId: String, requestId: String, decision: ProviderApprovalDecision): JSONObject =
        validated(threadId, requestId, when (decision) {
            ProviderApprovalDecision.ACCEPT -> "accept"
            ProviderApprovalDecision.ACCEPT_FOR_SESSION -> "acceptForSession"
            ProviderApprovalDecision.DECLINE -> "decline"
            ProviderApprovalDecision.CANCEL -> "cancel"
        })

    fun answers(threadId: String, requestId: String, answers: Map<String, List<String>>): JSONObject =
        validated(threadId, requestId, "answered") {
            put("answers", JSONObject().apply { answers.forEach { (q, v) -> put(q, JSONArray(v)) } })
        }

    fun dismiss(threadId: String, requestId: String): JSONObject = validated(threadId, requestId, "cancel")

    fun hasAttachments(attachments: Map<String, List<ComposerAttachment>>): Boolean =
        attachments.values.any { it.isNotEmpty() }
}
