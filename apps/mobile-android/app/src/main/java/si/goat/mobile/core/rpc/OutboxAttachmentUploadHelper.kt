package si.goat.mobile.core.rpc

import android.net.Uri
import kotlinx.coroutines.CancellationException
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.media.LiveAttachmentUpload
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.detail.DurableAttachmentCopies
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import java.io.File

/**
 * Offline attachment queuing, path rebasing, and lazy reconnect upload helper for Android outbox
 * parity with iOS `LiveGoatCoreClient+PendingOutbox.swift:153-185` (`S2-P0-1`).
 */
internal object OutboxAttachmentUploadHelper {
    const val KEY_PENDING_ATTACHMENTS = "pendingAttachments"
    const val UPLOAD_FAILED_MESSAGE = "Attachment upload failed. Retry to send this message."

    data class EncodedOfflineAttachments(
        val uploadedWire: JSONArray,
        val pendingLocal: JSONArray,
    )

    /**
     * Separates already-uploaded wire attachments from local picker attachments (`uriString != null`)
     * so offline sends can persist into the Rust outbox and upload lazily once the host reconnects. A file another app
     * lent is copied first: its address ends with this process.
     */
    suspend fun encodeOfflineAttachments(
        attachments: List<ComposerAttachment>,
    ): CoreValueResult<EncodedOfflineAttachments> {
        val uploaded = JSONArray()
        val pending = JSONArray()
        for (att in DurableAttachmentCopies.forOutbox(attachments)) {
            val uri = att.uriString?.trim()?.takeIf { it.isNotEmpty() }
            if (uri != null) {
                val parsedUri = runCatching { Uri.parse(uri) }.getOrNull()
                val scheme = parsedUri?.scheme?.lowercase().orEmpty()
                if (scheme != "content" && scheme != "file") {
                    return CoreValueResult.Failure("Unsupported attachment URI scheme.")
                }
                val name = att.name.trim()
                val mime = att.mimeType?.trim().orEmpty()
                if (name.isEmpty() || mime.isEmpty()) {
                    return CoreValueResult.Failure("Attachment is missing name or MIME type.")
                }
                pending.put(
                    JSONObject()
                        .put("id", att.id.ifBlank { "local-${pending.length() + 1}" })
                        .put("name", name)
                        .put("kind", att.kind.name)
                        .put("mimeType", mime)
                        .put("uriString", uri)
                        .apply {
                            att.sizeBytes?.let { put("sizeBytes", it) }
                            if (att.sizeLabel.isNotBlank()) put("sizeLabel", att.sizeLabel)
                        },
                )
            } else {
                val wire = LiveGoatCoreClientUsageAndCatalog.encodeAttachmentWire(att)
                    ?: return CoreValueResult.Failure("Attachment is missing uploaded metadata.")
                uploaded.put(wire)
            }
        }
        return CoreValueResult.Success(EncodedOfflineAttachments(uploaded, pending))
    }

    /** Parses pending local attachments persisted inside an offline outbox payload. */
    fun parsePendingAttachments(arr: JSONArray?): List<ComposerAttachment> {
        if (arr == null || arr.length() == 0) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val uri = obj.optString("uriString", "").trim().takeIf { it.isNotEmpty() && !obj.isNull("uriString") }
                    ?: continue
                val name = obj.optString("name", "").trim().ifEmpty { "attachment" }
                val mime = obj.optString("mimeType", "").trim().takeIf { it.isNotEmpty() && !obj.isNull("mimeType") }
                val kind = runCatching {
                    AttachmentKind.valueOf(obj.optString("kind", AttachmentKind.FILE.name))
                }.getOrDefault(
                    if (mime?.startsWith("image/", ignoreCase = true) == true) AttachmentKind.IMAGE else AttachmentKind.FILE,
                )
                add(
                    ComposerAttachment(
                        id = obj.optString("id", "local-${i + 1}").ifBlank { "local-${i + 1}" },
                        name = name,
                        kind = kind,
                        sizeLabel = obj.optString("sizeLabel", ""),
                        mimeType = mime,
                        sizeBytes = if (obj.has("sizeBytes") && !obj.isNull("sizeBytes")) obj.optLong("sizeBytes") else null,
                        uriString = uri,
                    ),
                )
            }
        }
    }

    /**
     * Rebases a `file://` attachment URI if the app's private data directory moved across launches
     * (analogous to iOS `rebaseOutboxAttachments`), leaving `content://` and existing paths intact.
     */
    fun rebaseFileUriIfMoved(uriString: String, currentAppDirs: List<File> = emptyList()): String {
        val uri = runCatching { Uri.parse(uriString) }.getOrNull() ?: return uriString
        if (!uri.scheme.equals("file", ignoreCase = true)) return uriString
        val path = uri.path?.takeIf { it.isNotBlank() } ?: return uriString
        if (File(path).exists() || currentAppDirs.isEmpty()) return uriString
        val fileName = File(path).name.takeIf { it.isNotBlank() } ?: return uriString
        for (dir in currentAppDirs) {
            val candidate = File(dir, fileName)
            if (candidate.exists()) return Uri.fromFile(candidate).toString()
        }
        return uriString
    }

    /**
     * Lazily uploads any `pendingAttachments` in a queued `send_input` payload once the host socket
     * reconnects, merging uploaded wire descriptors into `params.attachments`.
     */
    suspend fun prepareParamsForDispatch(
        parsedEntry: JSONObject,
        baseParams: JSONObject,
        transportEnvId: String,
        logicalEnvId: String,
        rawThreadId: String,
        socketId: String,
        isSocketStillAttached: () -> Boolean,
        uploader: ((String) -> LiveAttachmentUpload)?,
        onAttachmentBoundToLogicalEnv: ((String, String, String, String) -> Unit)?,
        currentAppDirs: List<File> = emptyList(),
    ): CoreValueResult<JSONObject> {
        val pendingArr = parsedEntry.optJSONArray(KEY_PENDING_ATTACHMENTS)
            ?: baseParams.optJSONArray(KEY_PENDING_ATTACHMENTS)
            ?: return CoreValueResult.Success(baseParams)
        val pendingList = parsePendingAttachments(pendingArr)
        if (pendingList.isEmpty()) {
            val cleaned = JSONObject(baseParams.toString()).apply { remove(KEY_PENDING_ATTACHMENTS) }
            return CoreValueResult.Success(cleaned)
        }
        val factory = uploader
            ?: return CoreValueResult.Failure(UPLOAD_FAILED_MESSAGE, isUnavailable = false)
        val remoteMachine = baseParams.optJSONObject("machine")?.let { m ->
            m.optString("nodeId", "").trim().takeIf { it.isNotEmpty() }?.let { nid ->
                nid to m.optString("name", nid).ifBlank { nid }
            }
        }
        val mergedAttachments = JSONArray().apply {
            val existing = baseParams.optJSONArray("attachments")
            if (existing != null) {
                for (i in 0 until existing.length()) {
                    existing.optJSONObject(i)?.let(::put)
                }
            }
        }
        // A file is bound to the thread it goes up with, so one for another bot goes up without a thread (GoatBotTriggerEngine.kt).
        val records = baseParams.optJSONArray("contextRecords")
        val isRouted = records != null && (0 until records.length()).any { records.optJSONObject(it)?.optString("kind") == "bot" }
        val uploadThreadId = if (isRouted) "" else rawThreadId
        for (att in pendingList) {
            if (!isSocketStillAttached()) {
                return CoreValueResult.Failure("Host disconnected during attachment upload.", isUnavailable = true)
            }
            val rebased = att.uriString?.let { rebaseFileUriIfMoved(it, currentAppDirs) }
            val effectiveAtt = if (rebased != null && rebased != att.uriString) att.copy(uriString = rebased) else att
            val wire = try {
                factory(socketId).upload(
                    environmentId = transportEnvId,
                    threadId = uploadThreadId,
                    attachment = effectiveAtt,
                    remoteMachine = remoteMachine,
                )
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                return if (!isSocketStillAttached()) {
                    CoreValueResult.Failure("Host disconnected during attachment upload.", isUnavailable = true)
                } else {
                    CoreValueResult.Failure(UPLOAD_FAILED_MESSAGE, isUnavailable = false)
                }
            }
            if (!isSocketStillAttached()) {
                return CoreValueResult.Failure("Host changed during attachment upload.", isUnavailable = true)
            }
            val uploadedId = wire.optString("id", "").trim()
            if (uploadedId.isNotEmpty()) {
                onAttachmentBoundToLogicalEnv?.invoke(logicalEnvId, transportEnvId, rawThreadId, uploadedId)
            }
            mergedAttachments.put(wire)
        }
        val readyParams = JSONObject(baseParams.toString()).apply {
            remove(KEY_PENDING_ATTACHMENTS)
            put("attachments", mergedAttachments)
        }
        return CoreValueResult.Success(readyParams)
    }

    /** Uploads attachments synchronously when the target socket is currently attached. */
    suspend fun uploadOnlineAttachments(
        attachments: List<ComposerAttachment>,
        logicalEnvId: String,
        transportEnvId: String,
        rawThreadId: String,
        socketId: String,
        remoteMachine: Pair<String, String>?,
        isSocketStillAttached: () -> Boolean,
        uploader: ((String) -> LiveAttachmentUpload)?,
        onAttachmentBoundToLogicalEnv: ((String, String, String, String) -> Unit)?,
    ): CoreValueResult<JSONArray> {
        val arr = JSONArray()
        for (attachment in attachments) {
            val wire = if (attachment.uriString != null) {
                try {
                    checkNotNull(uploader)(socketId).upload(
                        environmentId = transportEnvId,
                        threadId = rawThreadId,
                        attachment = attachment,
                        remoteMachine = remoteMachine,
                    )
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    return CoreValueResult.Failure("Attachment upload failed. Try again.")
                }
            } else {
                LiveGoatCoreClientUsageAndCatalog.encodeAttachmentWire(attachment)
                    ?: return CoreValueResult.Failure("Attachment is missing uploaded metadata.")
            }
            if (!isSocketStillAttached()) {
                return CoreValueResult.Failure("Computer changed during upload. Try again.", isUnavailable = true)
            }
            val uploadedId = wire.optString("id", "").trim()
            if (uploadedId.isNotEmpty()) {
                onAttachmentBoundToLogicalEnv?.invoke(logicalEnvId, transportEnvId, rawThreadId, uploadedId)
            }
            arr.put(wire)
        }
        return CoreValueResult.Success(arr)
    }

    /** Hydrates offline `pendingAttachments` onto projected [si.goat.mobile.features.threads.OutboxMessageItem]s. */
    fun hydratePendingOutboxAttachments(
        items: List<si.goat.mobile.features.threads.OutboxMessageItem>,
        rawEntries: List<si.goat.mobile.core.ffi.NativeOutboxEntryRecord>,
    ): List<si.goat.mobile.features.threads.OutboxMessageItem> {
        if (items.isEmpty() || rawEntries.isEmpty()) return items
        val byEntryId = rawEntries.associateBy { it.entryId }
        return items.map { item ->
            val raw = byEntryId[item.id] ?: return@map item
            val payload = runCatching { JSONObject(raw.payloadJson) }.getOrNull() ?: return@map item
            val pending = parsePendingAttachments(payload.optJSONArray(KEY_PENDING_ATTACHMENTS))
            if (pending.isEmpty()) item else item.copy(attachments = item.attachments + pending)
        }
    }
}
