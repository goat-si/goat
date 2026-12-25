package si.goat.mobile.features.notes

import java.text.Normalizer
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.rpc.MobileWireFfi

/**
 * Pure JSON wire codecs, R-19A local-only target guard, and path validators for canonical RN
 * Notes Hub RPCs (`packages/contracts/src/notes.ts` & `notesRpc.ts`).
 */
internal object LiveNotesWireCodec {
    const val NOTES_SUBDIR = ".goat/notes"
    private const val MAX_NOTE_PATH_LENGTH = 300
    private const val MAX_NOTE_FOLDER_LENGTH = 120
    private val NOTE_ATTACHMENT_PATH_REGEX = Regex("""^\.attachments/[0-9a-f]{16}\.[a-z0-9]{1,10}$""")

    private data class ParsedNoteMeta(
        val path: String, val folder: String?, val title: String, val status: NoteStatus,
        val pinned: Boolean, val preview: String, val threads: List<NoteThreadLink>,
        val updatedBy: NoteAuthor?, val revision: String, val updatedAt: String, val size: Int,
    )

    /**
     * Validates that a Notes Hub RPC (`notes.*`) targets the local connected Hub (fail-closed via
     * R-19A `MobileWireFfi.classifyClientFrameMachineSupport` & Pen-node ID guard).
     * Returns `null` when allowed, or `(message, errorCode)` when blocked.
     */
    fun validateNotesRpcTarget(
        method: String,
        targetEnvironmentId: String,
        transportEnvironmentId: String,
    ): Pair<String, String>? {
        val target = targetEnvironmentId.trim()
        val transport = transportEnvironmentId.trim()
        if (!MobileWireFfi.isValidWireMachineId(target)) {
            return "Invalid Notes target environment." to "invalid_request"
        }
        if (transport.isNotEmpty() && !MobileWireFfi.isValidWireMachineId(transport)) {
            return "Invalid Notes transport environment." to "invalid_request"
        }
        val isLocalOnly = method.startsWith("notes.") || MobileWireFfi.classifyClientFrameMachineSupport(method) == "local_only"
        if (isLocalOnly && transport.isNotEmpty() && target != transport) {
            return "Notes require a direct connection to this computer." to "local_only"
        }
        return null
    }

    fun isAbsolutePath(path: String?): Boolean {
        val p = path?.trim().orEmpty()
        if (p.isEmpty() || p == ".") return false
        return p.startsWith("/") || (p.length >= 3 && p[0].isLetter() && p[1] == ':' && (p[2] == '\\' || p[2] == '/'))
    }

    fun noteRelativePath(notePath: String): String {
        val clean = notePath.trim().trimStart('/')
        return if (clean == NOTES_SUBDIR || clean.startsWith("$NOTES_SUBDIR/")) clean else "$NOTES_SUBDIR/$clean"
    }

    fun stripNotesPrefix(rawPath: String): String =
        rawPath.trim().trimStart('/').removePrefix("$NOTES_SUBDIR/")

    private fun isValidNoteSegment(segment: String): Boolean =
        segment.isNotEmpty() && !segment.startsWith(".") && segment.trim() == segment &&
            segment.none { ch -> ch.code <= 0x1f || ch.code == 0x7f || ch == '\\' || ch == '/' || ch == ':' }

    /** Validates and normalizes a hub note path (`NotePath` in `packages/contracts/src/notes.ts`). */
    fun canonicalNotePath(rawPath: String): String? {
        val trimmed = rawPath.trim()
        if (trimmed.isEmpty() || trimmed.startsWith("/") || trimmed.startsWith("\\")) return null
        val normalized = Normalizer.normalize(trimmed.removePrefix("$NOTES_SUBDIR/"), Normalizer.Form.NFC)
        if (normalized.isEmpty() || normalized.length > MAX_NOTE_PATH_LENGTH || !normalized.endsWith(".md")) return null
        val segments = normalized.split('/')
        if (segments.size > 2 || (segments.size == 2 && segments[0].length > MAX_NOTE_FOLDER_LENGTH)) return null
        if (segments.last().length <= ".md".length || !segments.all(::isValidNoteSegment)) return null
        return normalized
    }

    /** Validates a relative note file path for `assets.createUrl` (`note-file` resource). */
    fun canonicalNoteAssetPath(rawPath: String): String? {
        val trimmed = rawPath.trim()
        if (trimmed.isEmpty() || trimmed.startsWith("/") || trimmed.startsWith("\\")) return null
        val normalized = Normalizer.normalize(trimmed.removePrefix("$NOTES_SUBDIR/"), Normalizer.Form.NFC)
        return if (NOTE_ATTACHMENT_PATH_REGEX.matches(normalized)) normalized else canonicalNotePath(normalized)
    }

    fun serializeNoteDocument(doc: NoteDocumentItem): String = JSONObject().apply {
        put("path", doc.path); doc.folder?.let { put("folder", it) }; put("title", doc.title)
        put("status", doc.status.wireName); put("pinned", doc.pinned); put("preview", doc.preview)
        doc.updatedBy?.let { put("updatedBy", it.wireName) }; put("revision", doc.revision)
        put("updatedAt", doc.updatedAt); put("size", doc.size); put("body", doc.body)
        if (doc.threads.isNotEmpty()) {
            put("threads", JSONArray().apply {
                doc.threads.forEach { link ->
                    put(JSONObject().put("threadId", link.threadId).apply {
                        link.host?.let { put("host", it) }
                        link.lastResult?.let { lr ->
                            put("lastResult", JSONObject().put("runStatus", lr.runStatus).apply {
                                lr.outcome?.let { put("outcome", it) }; lr.summary?.let { put("summary", it) }
                            })
                        }
                    })
                }
            })
        }
    }.toString()

    fun deserializeNoteDocument(path: String, rawJson: String): NoteDocumentItem? =
        runCatching { JSONObject(rawJson) }.getOrNull()?.takeIf { it.length() > 0 }?.let { parseNoteDocument(path, rawJson) }

    fun parseNotesFeed(raw: String): NotesFeedSnapshot {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return NotesFeedSnapshot(emptyList())
        val payload = root.optJSONObject("notesList") ?: root.optJSONObject("workspaceListing") ?: root.optJSONObject("value") ?: root
        val notes = (payload.optJSONArray("notes") ?: payload.optJSONArray("entries")).mapObj { item ->
            if (item.optNonNullString("kind").equals("directory", ignoreCase = true)) return@mapObj null
            val rawPath = item.optNonNullString("path").ifBlank { item.optNonNullString("relativePath") }
            val path = stripNotesPrefix(rawPath).ifBlank { return@mapObj null }
            val meta = parseNoteCommon(item, path, fallbackBody = "", fallbackStatus = NoteStatus.IDEA)
            NoteSummaryItem(meta.path, meta.folder, meta.title, meta.status, meta.pinned, meta.preview, meta.threads, meta.updatedBy, meta.revision, meta.updatedAt, meta.size)
        }
        val explicitFolders = buildList {
            val arr = payload.optJSONArray("folders") ?: return@buildList
            for (i in 0 until arr.length()) arr.optString(i, "").trim().takeIf { it.isNotEmpty() }?.let(::add)
        }
        return NotesFeedSnapshot(notes, (explicitFolders + notes.mapNotNull { it.folder }).distinct().sorted(), payload.optBoolean("truncated", false))
    }

    fun parseNoteDocument(path: String, raw: String, fallbackBody: String = "", fallbackStatus: NoteStatus? = null): NoteDocumentItem {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val payload = root.optJSONObject("note") ?: root.optJSONObject("noteDocument")
            ?: root.optJSONObject("workspaceFile") ?: root.optJSONObject("workspaceFileWritten")
            ?: root.optJSONObject("value") ?: root
        val body = payload.optRawNonNullString("body").ifEmpty { payload.optRawNonNullString("contents") }.ifEmpty { fallbackBody }
        val resolvedPath = stripNotesPrefix(payload.optNonNullString("path").ifBlank { payload.optNonNullString("relativePath") }.ifBlank { path })
        val meta = parseNoteCommon(payload, resolvedPath, fallbackBody = body, fallbackStatus = fallbackStatus ?: NoteStatus.IDEA)
        return NoteDocumentItem(meta.path, meta.folder, meta.title, meta.status, meta.pinned, meta.preview, meta.threads, meta.updatedBy, meta.revision, meta.updatedAt, meta.size, body)
    }

    fun parseWorkTargets(raw: String): NoteWorkTargetsSnapshot {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val payload = root.optJSONObject("workTargets") ?: root.optJSONObject("value") ?: root
        val hubArr = payload.optJSONObject("hub")?.optJSONArray("projects") ?: payload.optJSONArray("hubProjects")
        val hubProjects = hubArr.mapObj { obj ->
            val id = obj.optNonNullString("projectId").ifBlank { obj.optNonNullString("id") }
            val rootPath = obj.optNonNullString("workspaceRoot").ifBlank { obj.optNonNullString("path") }
            if (id.isBlank() || rootPath.isBlank()) null
            else NoteHubProject(id, obj.optNonNullString("title").ifBlank { rootPath.substringAfterLast('/') }, rootPath)
        }
        val hosts = payload.optJSONArray("hosts").mapObj { obj ->
            val host = obj.optNonNullString("host").ifBlank { obj.optNonNullString("id") }.ifBlank { return@mapObj null }
            val kind = if (obj.optNonNullString("kind").equals("ssh", true)) NoteRemoteHostKind.SSH else NoteRemoteHostKind.LINKED
            NoteRemoteHost(host, obj.optNonNullString("label").ifBlank { host }, kind)
        }
        return NoteWorkTargetsSnapshot(hubProjects, hosts)
    }

    fun parseWorkTargetProjects(raw: String): List<NoteRemoteProject> {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val payload = root.optJSONObject("workTargetProjects") ?: root.optJSONObject("machineNewThreadOptions") ?: root.optJSONObject("value") ?: root
        return payload.optJSONArray("projects").mapObj { obj ->
            val path = obj.optNonNullString("path").ifBlank { obj.optNonNullString("workspaceRoot") }.ifBlank { return@mapObj null }
            NoteRemoteProject(obj.optNonNullString("title").ifBlank { path.substringAfterLast('/') }, path)
        }
    }

    /** Extracts structured `NoteError` / `NoteConflictError` / `{ "error": ... }` envelopes. */
    fun parseNotesErrorEnvelope(raw: String, defaultMessage: String): Pair<String, String?>? {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        val candidates = listOfNotNull(root, root.optJSONObject("value"), root.optJSONObject("result"), root.optJSONObject("note"), root.optJSONObject("notesList"))
        for (obj in candidates) {
            val tag = obj.optNonNullString("_tag")
            val errStr = if (obj.opt("error") is String) obj.optNonNullString("error") else ""
            val errObj = obj.optJSONObject("error")
            val isErr = tag.equals("NoteError", true) || tag.equals("NoteConflictError", true) ||
                errStr.equals("NoteError", true) || errStr.equals("NoteConflictError", true) || errObj != null
            if (!isErr) continue
            val src = errObj ?: obj
            val code = src.optNonNullString("reason").ifBlank { src.optNonNullString("code") }
                .ifBlank { tag.ifEmpty { errStr } }.takeIf { it.isNotBlank() }
            val msg = src.optNonNullString("message").ifBlank { obj.optNonNullString("message") }
                .ifBlank { if (!code.isNullOrBlank()) "$defaultMessage ($code)." else defaultMessage }
            return msg to code
        }
        return null
    }

    fun parseConflictCurrent(path: String, raw: String): NoteDocumentItem? {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        val current = root.optJSONObject("current")
            ?: root.optJSONObject("result")?.optJSONObject("current")
            ?: root.optJSONObject("value")?.optJSONObject("current")
            ?: root.optJSONObject("error")?.optJSONObject("current")
            ?: root.optJSONObject("details")?.optJSONObject("current")
            ?: return null
        return parseNoteDocument(path, current.toString())
    }

    private fun parseNoteCommon(obj: JSONObject, resolvedPath: String, fallbackBody: String, fallbackStatus: NoteStatus): ParsedNoteMeta {
        val statusStr = obj.optNonNullString("status").lowercase()
        val status = NoteStatus.entries.firstOrNull { it.wireName == statusStr } ?: fallbackStatus
        val folder = obj.optNullableString("folder")
            ?: resolvedPath.substringBefore("/", "").takeIf { resolvedPath.contains("/") && it.isNotEmpty() }
        val size = when {
            obj.has("size") && !obj.isNull("size") -> obj.optInt("size", 0)
            obj.has("byteLength") && !obj.isNull("byteLength") -> obj.optInt("byteLength", 0)
            fallbackBody.isNotEmpty() -> fallbackBody.toByteArray(Charsets.UTF_8).size
            else -> 0
        }
        val preview = obj.optNonNullString("preview")
            .ifBlank { fallbackBody.lineSequence().firstOrNull { it.isNotBlank() }?.take(140).orEmpty() }
        return ParsedNoteMeta(
            path = resolvedPath, folder = folder,
            title = obj.optNonNullString("title").ifBlank { resolvedPath.substringAfterLast('/').removeSuffix(".md") },
            status = status, pinned = obj.optBoolean("pinned", false), preview = preview,
            threads = parseThreadLinks(obj.optJSONArray("threads")),
            updatedBy = obj.optNullableString("updatedBy")?.let { v -> NoteAuthor.entries.firstOrNull { it.wireName.equals(v, true) } },
            revision = obj.optNonNullString("revision").ifBlank { obj.optNonNullString("version") },
            updatedAt = obj.optNonNullString("updatedAt"), size = size,
        )
    }

    private fun parseThreadLinks(arr: JSONArray?): List<NoteThreadLink> = arr.mapObj { t ->
        val tid = t.optNonNullString("threadId").ifEmpty { return@mapObj null }
        val lr = t.optJSONObject("lastResult")?.let {
            NoteThreadResult(it.optNonNullString("runStatus"), it.optNullableString("outcome"), it.optNullableString("summary"))
        }
        NoteThreadLink(tid, t.optNullableString("host"), lr)
    }

    private inline fun <T> JSONArray?.mapObj(transform: (JSONObject) -> T?): List<T> {
        if (this == null || length() == 0) return emptyList()
        return buildList(length()) { for (i in 0 until length()) optJSONObject(i)?.let(transform)?.let(::add) }
    }

    private fun JSONObject.optRawNonNullString(key: String): String = if (isNull(key)) "" else optString(key, "")
    private fun JSONObject.optNonNullString(key: String): String = if (isNull(key)) "" else optString(key, "").trim()
    private fun JSONObject.optNullableString(key: String): String? = if (isNull(key)) null else optString(key, "").trim().ifEmpty { null }
}
