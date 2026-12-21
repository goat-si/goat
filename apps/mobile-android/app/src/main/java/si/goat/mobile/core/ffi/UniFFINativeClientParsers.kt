package si.goat.mobile.core.ffi

import si.goat.mobile.core.ffi.UniFFIReflectionSupport.constructRecord
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readBoolean
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readInt
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readLong
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readNullableInt
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readNullableLong
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readNullableString
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readObjectInstance
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readProperty
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readString
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.requireClass
import si.goat.mobile.core.models.InboxBucket
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.features.threads.OutboxStatus

/**
 * Pure DTO mappers translating dynamically linked `expo.modules.goatpenrs.core.*` UniFFI Kotlin
 * records into pure-Kotlin [NativeClientBridge] models. All class, singleton, and property lookups
 * route through [UniFFIReflectionSupport]'s lock-free caches (zero repeated `Class.forName` scans).
 */
internal object UniFFINativeClientParsers {

    private fun surfaceClass(variant: String): Class<*> =
        requireClass("${UniFFINativeClientBridge.PKG}.FfiClientSurface\$$variant")

    fun buildFfiClientSurface(surface: NativeClientSurface): Any = when (surface) {
        NativeClientSurface.Workspace -> readObjectInstance("${UniFFINativeClientBridge.PKG}.FfiClientSurface\$Workspace")
        NativeClientSurface.Background -> readObjectInstance("${UniFFINativeClientBridge.PKG}.FfiClientSurface\$Background")
        is NativeClientSurface.Thread -> constructRecord(surfaceClass("Thread"), surface.environmentId, surface.threadId)
        is NativeClientSurface.Review -> constructRecord(surfaceClass("Review"), surface.environmentId, surface.threadId)
        is NativeClientSurface.Terminal -> constructRecord(surfaceClass("Terminal"), surface.environmentId, surface.threadId, surface.sessionId)
        is NativeClientSurface.Bot -> constructRecord(surfaceClass("Bot"), surface.environmentId, surface.botId)
    }

    fun parseOutboundFrame(raw: Any): NativeRpcOutboundFrame = NativeRpcOutboundFrame(
        environmentId = readString(raw, "environmentId"),
        socketId = readString(raw, "socketId"),
        attachmentEpoch = readLong(raw, "attachmentEpoch"),
        requestId = readNullableString(raw, "requestId"),
        clientRequestId = readNullableString(raw, "clientRequestId"),
        subscriptionId = readNullableString(raw, "subscriptionId"),
        payloadJson = readString(raw, "payloadJson"),
    )

    fun parseClientChange(raw: Any): NativeClientChange = when (raw.javaClass.simpleName) {
        "VisibleThreadDelta" -> NativeClientChange(
            kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
            environmentId = readString(raw, "environmentId"),
            threadId = readString(raw, "threadId"),
            itemId = readString(raw, "itemId"),
            text = readString(raw, "text"),
            isFinal = readBoolean(raw, "isFinal"),
            streamKind = readNullableString(raw, "streamKind")?.takeIf { it.isNotBlank() },
            replace = readBoolean(raw, "replace", false),
            machineNodeId = readNullableString(raw, "machineNodeId")?.takeIf { it.isNotBlank() },
            revision = readLong(raw, "revision"),
        )

        "InboxSummaryUpdated" -> NativeClientChange(
            kind = NativeChangeKind.INBOX_SUMMARY_UPDATED,
            needsYouCount = readInt(raw, "needsYouCount"),
            runningCount = readInt(raw, "runningCount"),
            unreadDoneCount = readInt(raw, "unreadDoneCount"),
            totalUnreadCount = readInt(raw, "totalUnreadCount"),
            revision = readLong(raw, "revision"),
        )

        "WorkspaceInvalidated" -> NativeClientChange(
            kind = NativeChangeKind.WORKSPACE_INVALIDATED,
            environmentId = readString(raw, "environmentId"),
            revision = readLong(raw, "revision"),
        )

        "SocketStateChanged" -> NativeClientChange(
            kind = NativeChangeKind.SOCKET_STATE_CHANGED,
            environmentId = readString(raw, "environmentId"),
            socketId = readString(raw, "socketId"),
            connected = readBoolean(raw, "connected"),
            attachmentEpoch = readLong(raw, "attachmentEpoch"),
            closeCode = readNullableInt(raw, "closeCode"),
            revision = readLong(raw, "revision"),
        )

        "RpcResponseReceived" -> {
            val rawErrorCode = readProperty(raw, "errorCode")
            val numericCode = UniFFIReflectionSupport.toLongOrNull(rawErrorCode)
                ?: (rawErrorCode as? String)?.trim()?.toLongOrNull()
            val textCode = (rawErrorCode as? String)?.trim()?.takeIf { it.isNotEmpty() } ?: numericCode?.toString()
            NativeClientChange(
                kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                environmentId = readString(raw, "environmentId"),
                requestId = readString(raw, "requestId"),
                method = readString(raw, "method"),
                ok = readBoolean(raw, "ok", true),
                resultJson = readNullableString(raw, "resultJson"),
                errorCode = numericCode,
                errorCodeText = textCode,
                errorMessage = readNullableString(raw, "errorMessage")?.takeIf { it.isNotBlank() },
                revision = readLong(raw, "revision"),
            )
        }

        "RpcProgressReceived" -> NativeClientChange(
            kind = NativeChangeKind.RPC_PROGRESS_RECEIVED,
            environmentId = readString(raw, "environmentId"),
            requestId = readString(raw, "requestId"),
            method = readString(raw, "method"),
            revision = readLong(raw, "revision"),
        )

        "OutboxDelivered" -> NativeClientChange(
            kind = NativeChangeKind.OUTBOX_DELIVERED,
            clientRequestId = readString(raw, "clientRequestId"),
            revision = readLong(raw, "revision"),
        )

        "ResyncRequested" -> NativeClientChange(
            kind = NativeChangeKind.RESYNC_REQUESTED,
            environmentId = readString(raw, "environmentId"),
            threadId = readString(raw, "threadId"),
            itemId = readString(raw, "itemId"),
            revision = readLong(raw, "revision"),
        )

        else -> NativeClientChange(kind = NativeChangeKind.UNKNOWN)
    }

    fun parseOutboxEntry(raw: Any): NativeOutboxEntryRecord = NativeOutboxEntryRecord(
        entryId = readString(raw, "entryId"),
        clientRequestId = readString(raw, "clientRequestId"),
        environmentId = readString(raw, "environmentId"),
        threadId = readString(raw, "scopeId"),
        payloadJson = readString(raw, "payloadJson"),
        status = when (readProperty(raw, "status")?.toString().orEmpty().uppercase()) {
            "IN_FLIGHT" -> OutboxStatus.SENDING
            "FAILED_PERMANENT" -> OutboxStatus.FAILED
            else -> OutboxStatus.QUEUED
        },
        kind = if (readProperty(raw, "kind")?.toString().orEmpty().uppercase() == "OFFLINE_APPROVAL") {
            NativeOutboxKind.OFFLINE_APPROVAL
        } else {
            NativeOutboxKind.THREAD_MESSAGE
        },
        lastError = readNullableString(raw, "lastError"),
    )

    fun parseActivityItem(raw: Any): NativeActivityItemRecord {
        val key = readProperty(raw, "key")
        val bucket = when (readProperty(raw, "bucket")?.toString().orEmpty().uppercase()) {
            "NEEDS_YOU" -> InboxBucket.NEEDS_YOU
            "RUNNING" -> InboxBucket.RUNNING
            "SNOOZED" -> InboxBucket.SNOOZED
            else -> InboxBucket.UNREAD_DONE
        }
        val reasons = (readProperty(raw, "needsYouReasons") as? List<*>)?.map { it.toString().uppercase() }.orEmpty()
        val kind = when {
            "PENDING_APPROVAL" in reasons -> InboxItemKind.APPROVAL
            "PENDING_USER_INPUT" in reasons -> InboxItemKind.QUESTION
            "ACTIONABLE_PROPOSED_PLAN" in reasons -> InboxItemKind.DECISION
            "RUN_FAILED" in reasons || "RUNTIME_ERROR" in reasons -> InboxItemKind.FAILURE
            bucket == InboxBucket.RUNNING -> InboxItemKind.RUN_ACTIVE
            else -> InboxItemKind.RUN_DONE
        }
        return NativeActivityItemRecord(
            environmentId = key?.let { readString(it, "environmentId") }.orEmpty(),
            itemId = key?.let { readString(it, "itemId") }.orEmpty(),
            title = readString(raw, "title", "Attention needed"),
            bucket = bucket,
            kind = kind,
            requiresAction = bucket == InboxBucket.NEEDS_YOU,
            isUnread = readBoolean(raw, "isUnread", false),
            lastActivityAtMs = readLong(raw, "lastActivityAtMs", 0L),
        )
    }

    fun parseLifecycleReport(raw: Any?): NativeLifecycleReport =
        NativeLifecycleReport(
            lifecycleGeneration = raw?.let { readNullableLong(it, "lifecycleGeneration") ?: readLong(it, "generation") } ?: 0L,
        )

    fun parseQuiesceReport(raw: Any?): NativeQuiesceReport {
        if (raw == null) return NativeQuiesceReport(1, 0, false)
        val openAfter = readInt(raw, "totalOpenConnectionsAfter", 1)
        val safe = readBoolean(raw, "safeToSuspend", false)
        return NativeQuiesceReport(
            totalOpenConnectionsAfter = if (safe) openAfter else maxOf(1, openAfter),
            totalActiveTransactionsAfter = readInt(raw, "totalActiveTransactionsAfter", 0),
            safeToSuspend = safe && openAfter == 0,
        )
    }

    fun extractMarkdownText(snapshot: Any?): String? {
        if (snapshot == null || readBoolean(snapshot, "finished", false)) return null
        val sb = StringBuilder()
        val lists = listOf(
            readProperty(snapshot, "committedBlocks") as? List<*>,
            readProperty(snapshot, "tailBlocks") as? List<*>,
        )
        for (blocks in lists) {
            if (blocks == null) continue
            for (block in blocks) {
                val nodes = (block?.let { readProperty(it, "nodes") } as? List<*>) ?: continue
                for (node in nodes) {
                    val nodeKind = node?.let { readProperty(it, "kind") } ?: continue
                    val extracted = extractMarkdownNodeKindText(nodeKind)
                    if (!extracted.isNullOrEmpty()) {
                        if (sb.isNotEmpty()) sb.append('\n')
                        sb.append(extracted)
                    }
                }
            }
        }
        return sb.toString().ifEmpty { null }
    }

    private fun extractMarkdownNodeKindText(nodeKind: Any): String? {
        val textField = readProperty(nodeKind, "text")
        val richText = when (textField) {
            is String -> textField
            null -> null
            else -> readNullableString(textField, "text")
        }
        return richText?.takeIf { it.isNotEmpty() }
            ?: readNullableString(nodeKind, "code")
            ?: readNullableString(nodeKind, "raw")
    }
}
