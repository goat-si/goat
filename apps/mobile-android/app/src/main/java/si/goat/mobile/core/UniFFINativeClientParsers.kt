package si.goat.mobile.core

import si.goat.mobile.core.UniFFIReflectionSupport.constructRecord
import si.goat.mobile.core.UniFFIReflectionSupport.readBoolean
import si.goat.mobile.core.UniFFIReflectionSupport.readInt
import si.goat.mobile.core.UniFFIReflectionSupport.readLong
import si.goat.mobile.core.UniFFIReflectionSupport.readNullableInt
import si.goat.mobile.core.UniFFIReflectionSupport.readNullableLong
import si.goat.mobile.core.UniFFIReflectionSupport.readNullableString
import si.goat.mobile.core.UniFFIReflectionSupport.readProperty
import si.goat.mobile.core.UniFFIReflectionSupport.readString

/**
 * Pure DTO mappers translating generated `expo.modules.goatpenrs.core.*` UniFFI Kotlin records
 * into pure-Kotlin [NativeClientBridge] models.
 */
internal object UniFFINativeClientParsers {

    fun buildFfiClientSurface(surface: NativeClientSurface): Any = when (surface) {
        NativeClientSurface.Workspace ->
            Class.forName("${UniFFINativeClientBridge.PKG}.FfiClientSurface\$Workspace")
                .getField("INSTANCE")
                .get(null)!!

        NativeClientSurface.Background ->
            Class.forName("${UniFFINativeClientBridge.PKG}.FfiClientSurface\$Background")
                .getField("INSTANCE")
                .get(null)!!

        is NativeClientSurface.Thread ->
            constructRecord(
                Class.forName("${UniFFINativeClientBridge.PKG}.FfiClientSurface\$Thread"),
                surface.environmentId,
                surface.threadId,
            )

        is NativeClientSurface.Review ->
            constructRecord(
                Class.forName("${UniFFINativeClientBridge.PKG}.FfiClientSurface\$Review"),
                surface.environmentId,
                surface.threadId,
            )

        is NativeClientSurface.Terminal ->
            constructRecord(
                Class.forName("${UniFFINativeClientBridge.PKG}.FfiClientSurface\$Terminal"),
                surface.environmentId,
                surface.threadId,
                surface.sessionId,
            )

        is NativeClientSurface.Bot ->
            constructRecord(
                Class.forName("${UniFFINativeClientBridge.PKG}.FfiClientSurface\$Bot"),
                surface.environmentId,
                surface.botId,
            )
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
            val parsedErrorCodeLong = UniFFIReflectionSupport.toLongOrNull(rawErrorCode)
                ?: (rawErrorCode as? String)?.trim()?.toLongOrNull()
            val parsedErrorCodeText = (rawErrorCode as? String)?.trim()?.takeIf { it.isNotEmpty() }
                ?: parsedErrorCodeLong?.toString()
            NativeClientChange(
                kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                environmentId = readString(raw, "environmentId"),
                requestId = readString(raw, "requestId"),
                method = readString(raw, "method"),
                ok = readBoolean(raw, "ok", true),
                resultJson = readNullableString(raw, "resultJson"),
                errorCode = parsedErrorCodeLong,
                errorCodeText = parsedErrorCodeText,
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

    fun parseOutboxEntry(raw: Any): NativeOutboxEntryRecord {
        val statusName = readProperty(raw, "status")?.toString().orEmpty().uppercase()
        val status = when (statusName) {
            "IN_FLIGHT" -> OutboxStatus.SENDING
            "FAILED_PERMANENT" -> OutboxStatus.FAILED
            else -> OutboxStatus.QUEUED
        }
        val kindName = readProperty(raw, "kind")?.toString().orEmpty().uppercase()
        val kind = if (kindName == "OFFLINE_APPROVAL") {
            NativeOutboxKind.OFFLINE_APPROVAL
        } else {
            NativeOutboxKind.THREAD_MESSAGE
        }
        return NativeOutboxEntryRecord(
            entryId = readString(raw, "entryId"),
            clientRequestId = readString(raw, "clientRequestId"),
            environmentId = readString(raw, "environmentId"),
            threadId = readString(raw, "scopeId"),
            payloadJson = readString(raw, "payloadJson"),
            status = status,
            kind = kind,
            lastError = readNullableString(raw, "lastError"),
        )
    }

    fun parseActivityItem(raw: Any): NativeActivityItemRecord {
        val key = readProperty(raw, "key")
        val envId = key?.let { readString(it, "environmentId") }.orEmpty()
        val itemId = key?.let { readString(it, "itemId") }.orEmpty()
        val bucketName = readProperty(raw, "bucket")?.toString().orEmpty().uppercase()
        val bucket = when (bucketName) {
            "NEEDS_YOU" -> InboxBucket.NEEDS_YOU
            "RUNNING" -> InboxBucket.RUNNING
            "SNOOZED" -> InboxBucket.SNOOZED
            else -> InboxBucket.UNREAD_DONE
        }
        val reasons = (readProperty(raw, "needsYouReasons") as? List<*>)
            ?.map { it.toString().uppercase() }
            .orEmpty()
        val kind = when {
            "PENDING_APPROVAL" in reasons -> InboxItemKind.APPROVAL
            "PENDING_USER_INPUT" in reasons -> InboxItemKind.QUESTION
            "ACTIONABLE_PROPOSED_PLAN" in reasons -> InboxItemKind.DECISION
            "RUN_FAILED" in reasons || "RUNTIME_ERROR" in reasons -> InboxItemKind.FAILURE
            bucket == InboxBucket.RUNNING -> InboxItemKind.RUN_ACTIVE
            else -> InboxItemKind.RUN_DONE
        }
        return NativeActivityItemRecord(
            environmentId = envId,
            itemId = itemId,
            title = readString(raw, "title", "Attention needed"),
            bucket = bucket,
            kind = kind,
            requiresAction = bucket == InboxBucket.NEEDS_YOU,
            isUnread = readBoolean(raw, "isUnread", false),
            lastActivityAtMs = readLong(raw, "lastActivityAtMs", 0L),
        )
    }

    fun parseLifecycleReport(raw: Any?): NativeLifecycleReport {
        if (raw == null) return NativeLifecycleReport(0L)
        val gen = readNullableLong(raw, "lifecycleGeneration") ?: readLong(raw, "generation")
        return NativeLifecycleReport(lifecycleGeneration = gen)
    }

    fun parseQuiesceReport(raw: Any?): NativeQuiesceReport {
        if (raw == null) return NativeQuiesceReport(1, 0, false)
        val openAfter = readInt(raw, "totalOpenConnectionsAfter", 1)
        val activeAfter = readInt(raw, "totalActiveTransactionsAfter", 0)
        val safe = readBoolean(raw, "safeToSuspend", false)
        return NativeQuiesceReport(
            totalOpenConnectionsAfter = if (safe) openAfter else maxOf(1, openAfter),
            totalActiveTransactionsAfter = activeAfter,
            safeToSuspend = safe && openAfter == 0,
        )
    }

    fun extractMarkdownText(snapshot: Any?): String? {
        if (snapshot == null) return null
        if (readBoolean(snapshot, "finished", false)) return null
        val blocks = buildList {
            (readProperty(snapshot, "committedBlocks") as? List<*>)?.filterNotNull()?.let(::addAll)
            (readProperty(snapshot, "tailBlocks") as? List<*>)?.filterNotNull()?.let(::addAll)
        }
        if (blocks.isEmpty()) return null
        val sb = StringBuilder()
        for (block in blocks) {
            val nodes = readProperty(block, "nodes") as? List<*> ?: continue
            for (node in nodes.filterNotNull()) {
                val nodeKind = readProperty(node, "kind") ?: continue
                val extracted = extractMarkdownNodeKindText(nodeKind)
                if (!extracted.isNullOrEmpty()) {
                    if (sb.isNotEmpty()) sb.append('\n')
                    sb.append(extracted)
                }
            }
        }
        return sb.toString().ifEmpty { null }
    }

    private fun extractMarkdownNodeKindText(nodeKind: Any): String? {
        // FfiMarkdownNodeKind: Paragraph(text: FfiMarkdownRichText), Heading(..., text: FfiMarkdownRichText),
        // CodeBlock(..., code: String), ThematicBreak, Table, etc.
        val textField = readProperty(nodeKind, "text")
        val richText = when (textField) {
            is String -> textField
            null -> null
            else -> readNullableString(textField, "text")
        }
        if (!richText.isNullOrEmpty()) return richText
        return readNullableString(nodeKind, "code")
            ?: readNullableString(nodeKind, "raw")
    }
}
