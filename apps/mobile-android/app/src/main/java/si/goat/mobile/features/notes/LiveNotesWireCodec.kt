package si.goat.mobile.features.notes

import java.text.Normalizer
import org.json.JSONArray
import org.json.JSONObject

/**
 * Pure JSON wire codecs and path validators for canonical RN Notes Hub RPCs
 * (`packages/contracts/src/notes.ts` & `notesRpc.ts`) shared by [LiveNotesHostCalls]
 * and [LiveNotesOutboxBridge].
 */
internal object LiveNotesWireCodec {
    const val NOTES_SUBDIR = ".goat/notes"
    private const val MAX_NOTE_PATH_LENGTH = 300
    private const val MAX_NOTE_FOLDER_LENGTH = 120
    private val NOTE_ATTACHMENT_PATH_REGEX = Regex("""^\.attachments/[0-9a-f]{16}\.[a-z0-9]{1,10}$""")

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

    private fun isValidNoteSegment(segment: String): Boolean {
        if (segment.isEmpty() || segment.startsWith(".") || segment.trim() != segment) return false
        return segment.none { ch -> ch.code <= 0x1f || ch.code == 0x7f || ch == '\\' || ch == '/' || ch == ':' }
    }

    /**
     * Validates and normalizes a hub note path (`NotePath` in `packages/contracts/src/notes.ts:39-57`):
     * relative NFC `.md` path with at most one top-level folder and no traversal or hidden segments.
     */
    fun canonicalNotePath(rawPath: String): String? {
        val trimmed = rawPath.trim()
        if (trimmed.isEmpty() || trimmed.startsWith("/") || trimmed.startsWith("\\")) return null
        val normalized = Normalizer.normalize(trimmed.removePrefix("$NOTES_SUBDIR/"), Normalizer.Form.NFC)
        if (normalized.isEmpty() || normalized.length > MAX_NOTE_PATH_LENGTH || !normalized.endsWith(".md")) return null
        val segments = normalized.split('/')
        if (segments.size > 2) return null
        if (segments.size == 2 && segments[0].length > MAX_NOTE_FOLDER_LENGTH) return null
        val file = segments.last()
        if (file.length <= ".md".length) return null
        if (!segments.all(::isValidNoteSegment)) return null
        return normalized
    }

    /**
     * Validates a relative note file path for `assets.createUrl` (`note-file` resource):
     * allows `.attachments/<16-hex>.<ext>` (`NoteAttachmentPath` in `notes.ts:249`) or a valid
     * canonical `.md` note path, rejecting absolute paths, hidden files (`.env`), and traversal.
     */
    fun canonicalNoteAssetPath(rawPath: String): String? {
        val trimmed = rawPath.trim()
        if (trimmed.isEmpty() || trimmed.startsWith("/") || trimmed.startsWith("\\")) return null
        val normalized = Normalizer.normalize(trimmed.removePrefix("$NOTES_SUBDIR/"), Normalizer.Form.NFC)
        if (NOTE_ATTACHMENT_PATH_REGEX.matches(normalized)) return normalized
        return canonicalNotePath(normalized)
    }

    fun serializeNoteDocument(doc: NoteDocumentItem): String = JSONObject().apply {
        put("path", doc.path)
        doc.folder?.let { put("folder", it) }
        put("title", doc.title)
        put("status", doc.status.wireName)
        put("pinned", doc.pinned)
        put("preview", doc.preview)
        doc.updatedBy?.let { put("updatedBy", it.wireName) }
        put("revision", doc.revision)
        put("updatedAt", doc.updatedAt)
        put("size", doc.size)
        put("body", doc.body)
        if (doc.threads.isNotEmpty()) {
            put(
                "threads",
                JSONArray().apply {
                    for (link in doc.threads) {
                        put(
                            JSONObject().apply {
                                put("threadId", link.threadId)
                                link.host?.let { put("host", it) }
                                link.lastResult?.let { lr ->
                                    put(
                                        "lastResult",
                                        JSONObject().apply {
                                            put("runStatus", lr.runStatus)
                                            lr.outcome?.let { put("outcome", it) }
                                            lr.summary?.let { put("summary", it) }
                                        },
                                    )
                                }
                            },
                        )
                    }
                },
            )
        }
    }.toString()

    fun deserializeNoteDocument(path: String, rawJson: String): NoteDocumentItem? {
        val obj = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
        if (obj.length() == 0) return null
        return parseNoteDocument(path, rawJson)
    }

    fun parseNotesFeed(raw: String): NotesFeedSnapshot {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return NotesFeedSnapshot(emptyList())
        val payload = root.optJSONObject("notesList")
            ?: root.optJSONObject("workspaceListing")
            ?: root.optJSONObject("value")
            ?: root
        val entries = payload.optJSONArray("notes") ?: payload.optJSONArray("entries") ?: JSONArray()
        val notes = buildList(entries.length()) {
            for (i in 0 until entries.length()) {
                val item = entries.optJSONObject(i) ?: continue
                if (item.optNonNullString("kind").equals("directory", ignoreCase = true)) continue
                val rawPath = item.optNonNullString("path").ifBlank { item.optNonNullString("relativePath") }
                val path = stripNotesPrefix(rawPath)
                if (path.isBlank()) continue
                val folder = item.optNullableString("folder")
                    ?: path.substringBefore("/", "").takeIf { path.contains("/") && it.isNotEmpty() }
                val statusStr = item.optNonNullString("status").ifBlank { "idea" }.lowercase()
                val status = NoteStatus.entries.firstOrNull { it.wireName == statusStr } ?: NoteStatus.IDEA
                add(
                    NoteSummaryItem(
                        path = path,
                        folder = folder,
                        title = item.optNonNullString("title").ifBlank { path.substringAfterLast('/').removeSuffix(".md") },
                        status = status,
                        pinned = item.optBoolean("pinned", false),
                        preview = item.optNonNullString("preview"),
                        threads = parseThreadLinks(item.optJSONArray("threads")),
                        updatedBy = parseAuthor(item.optNullableString("updatedBy")),
                        revision = item.optNonNullString("revision").ifBlank { item.optNonNullString("version") },
                        updatedAt = item.optNonNullString("updatedAt"),
                        size = item.optInt("size", 0),
                    ),
                )
            }
        }
        val explicitFolders = buildList {
            val arr = payload.optJSONArray("folders")
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val f = arr.optString(i, "").trim()
                    if (f.isNotEmpty()) add(f)
                }
            }
        }
        val folders = (explicitFolders + notes.mapNotNull { it.folder }).distinct().sorted()
        return NotesFeedSnapshot(notes = notes, folders = folders, truncated = payload.optBoolean("truncated", false))
    }

    fun parseNoteDocument(
        path: String,
        raw: String,
        fallbackBody: String = "",
        fallbackStatus: NoteStatus? = null,
    ): NoteDocumentItem {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val payload = root.optJSONObject("note")
            ?: root.optJSONObject("noteDocument")
            ?: root.optJSONObject("workspaceFile")
            ?: root.optJSONObject("workspaceFileWritten")
            ?: root.optJSONObject("value")
            ?: root
        val body = payload.optRawNonNullString("body")
            .ifEmpty { payload.optRawNonNullString("contents") }
            .ifEmpty { fallbackBody }
        val statusStr = payload.optNonNullString("status").lowercase()
        val status = NoteStatus.entries.firstOrNull { it.wireName == statusStr } ?: fallbackStatus ?: NoteStatus.IDEA
        val resolvedPath = stripNotesPrefix(
            payload.optNonNullString("path")
                .ifBlank { payload.optNonNullString("relativePath") }
                .ifBlank { path },
        )
        val folder = payload.optNullableString("folder")
            ?: resolvedPath.substringBefore("/", "").takeIf { resolvedPath.contains("/") && it.isNotEmpty() }
        val byteLen = when {
            payload.has("size") && !payload.isNull("size") -> payload.optInt("size", 0)
            payload.has("byteLength") && !payload.isNull("byteLength") -> payload.optInt("byteLength", 0)
            else -> body.toByteArray(Charsets.UTF_8).size
        }
        return NoteDocumentItem(
            path = resolvedPath,
            folder = folder,
            title = payload.optNonNullString("title").ifBlank { resolvedPath.substringAfterLast('/').removeSuffix(".md") },
            status = status,
            pinned = payload.optBoolean("pinned", false),
            preview = payload.optNonNullString("preview")
                .ifBlank { body.lineSequence().firstOrNull { it.isNotBlank() }?.take(140).orEmpty() },
            threads = parseThreadLinks(payload.optJSONArray("threads")),
            updatedBy = parseAuthor(payload.optNullableString("updatedBy")),
            revision = payload.optNonNullString("revision").ifBlank { payload.optNonNullString("version") },
            updatedAt = payload.optNonNullString("updatedAt"),
            size = byteLen,
            body = body,
        )
    }

    fun parseWorkTargets(raw: String): NoteWorkTargetsSnapshot {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val payload = root.optJSONObject("workTargets")
            ?: root.optJSONObject("value")
            ?: root
        val hubProjectsArr = payload.optJSONObject("hub")?.optJSONArray("projects")
            ?: payload.optJSONArray("hubProjects")
            ?: JSONArray()
        val hubProjects = buildList(hubProjectsArr.length()) {
            for (i in 0 until hubProjectsArr.length()) {
                val obj = hubProjectsArr.optJSONObject(i) ?: continue
                val id = obj.optNonNullString("projectId").ifBlank { obj.optNonNullString("id") }
                val rootPath = obj.optNonNullString("workspaceRoot").ifBlank { obj.optNonNullString("path") }
                val title = obj.optNonNullString("title").ifBlank { rootPath.substringAfterLast('/') }
                if (id.isNotBlank() && rootPath.isNotBlank()) {
                    add(NoteHubProject(projectId = id, title = title, workspaceRoot = rootPath))
                }
            }
        }
        val hostsArr = payload.optJSONArray("hosts") ?: JSONArray()
        val hosts = buildList(hostsArr.length()) {
            for (i in 0 until hostsArr.length()) {
                val obj = hostsArr.optJSONObject(i) ?: continue
                val host = obj.optNonNullString("host").ifBlank { obj.optNonNullString("id") }
                if (host.isBlank()) continue
                val label = obj.optNonNullString("label").ifBlank { host }
                val kind = if (obj.optNonNullString("kind").equals("ssh", ignoreCase = true)) {
                    NoteRemoteHostKind.SSH
                } else {
                    NoteRemoteHostKind.LINKED
                }
                add(NoteRemoteHost(host = host, label = label, kind = kind))
            }
        }
        return NoteWorkTargetsSnapshot(hubProjects = hubProjects, hosts = hosts)
    }

    fun parseWorkTargetProjects(raw: String): List<NoteRemoteProject> {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val payload = root.optJSONObject("workTargetProjects")
            ?: root.optJSONObject("machineNewThreadOptions")
            ?: root.optJSONObject("value")
            ?: root
        val arr = payload.optJSONArray("projects") ?: JSONArray()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val path = obj.optNonNullString("path").ifBlank { obj.optNonNullString("workspaceRoot") }
                val title = obj.optNonNullString("title").ifBlank { path.substringAfterLast('/') }
                if (path.isNotBlank()) add(NoteRemoteProject(title = title, path = path))
            }
        }
    }

    /**
     * Extracts a structured `NoteError` / `NoteConflictError` / `{ "error": ... }` envelope returned
     * inside a transport-success JSON payload (`packages/contracts/src/notes.ts:280-296`, iOS Build 19
     * `aa0aa67d21` parity), returning `(message, errorCode)` or `null` for valid non-error payloads.
     */
    fun parseNotesErrorEnvelope(raw: String, defaultMessage: String): Pair<String, String?>? {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        val candidates = listOfNotNull(
            root,
            root.optJSONObject("value"),
            root.optJSONObject("result"),
            root.optJSONObject("note"),
            root.optJSONObject("notesList"),
        )
        for (obj in candidates) {
            val tag = obj.optNonNullString("_tag")
            val errStr = if (obj.opt("error") is String) obj.optNonNullString("error") else ""
            val errObj = obj.optJSONObject("error")
            val isNoteError = tag.equals("NoteError", ignoreCase = true) ||
                tag.equals("NoteConflictError", ignoreCase = true) ||
                errStr.equals("NoteError", ignoreCase = true) ||
                errStr.equals("NoteConflictError", ignoreCase = true) ||
                errObj != null
            if (!isNoteError) continue
            val source = errObj ?: obj
            val code = source.optNonNullString("reason")
                .ifBlank { source.optNonNullString("code") }
                .ifBlank { tag.takeIf { it.isNotEmpty() } ?: errStr }
                .takeIf { it.isNotBlank() }
            val msg = source.optNonNullString("message")
                .ifBlank { obj.optNonNullString("message") }
                .ifBlank {
                    if (!code.isNullOrBlank()) "$defaultMessage ($code)." else defaultMessage
                }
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

    private fun parseAuthor(raw: String?): NoteAuthor? =
        raw?.let { value -> NoteAuthor.entries.firstOrNull { it.wireName.equals(value, ignoreCase = true) } }

    private fun parseThreadLinks(arr: JSONArray?): List<NoteThreadLink> {
        if (arr == null || arr.length() == 0) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val t = arr.optJSONObject(i) ?: continue
                val tid = t.optNonNullString("threadId")
                if (tid.isEmpty()) continue
                val host = t.optNullableString("host")
                val lrObj = t.optJSONObject("lastResult")
                val lr = lrObj?.let {
                    NoteThreadResult(
                        runStatus = it.optNonNullString("runStatus"),
                        outcome = it.optNullableString("outcome"),
                        summary = it.optNullableString("summary"),
                    )
                }
                add(NoteThreadLink(threadId = tid, host = host, lastResult = lr))
            }
        }
    }

    private fun JSONObject.optRawNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "").trim()

    private fun JSONObject.optNullableString(key: String): String? =
        if (isNull(key)) null else optString(key, "").trim().takeIf { it.isNotEmpty() }
}
