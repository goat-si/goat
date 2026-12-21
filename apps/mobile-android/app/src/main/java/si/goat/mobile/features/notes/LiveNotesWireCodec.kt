package si.goat.mobile.features.notes

import org.json.JSONArray
import org.json.JSONObject

/**
 * Pure JSON wire codecs and workspace path helpers shared by [LiveNotesHostCalls] and
 * [LiveNotesOutboxBridge].
 */
internal object LiveNotesWireCodec {
    const val NOTES_SUBDIR = ".goat/notes"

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
        val doc = parseNoteDocument(path, rawJson)
        val updatedBy = NoteAuthor.entries.firstOrNull {
            it.wireName.equals(obj.optString("updatedBy"), ignoreCase = true)
        }
        val threadsArr = obj.optJSONArray("threads")
        val threads = if (threadsArr == null) {
            emptyList()
        } else {
            buildList(threadsArr.length()) {
                for (i in 0 until threadsArr.length()) {
                    val t = threadsArr.optJSONObject(i) ?: continue
                    val tid = t.optString("threadId").trim()
                    if (tid.isEmpty()) continue
                    val host = if (t.isNull("host")) null else t.optString("host").takeIf { it.isNotBlank() }
                    val lrObj = t.optJSONObject("lastResult")
                    val lr = lrObj?.let {
                        NoteThreadResult(
                            runStatus = it.optString("runStatus"),
                            outcome = if (it.isNull("outcome")) null else it.optString("outcome").takeIf { s -> s.isNotBlank() },
                            summary = if (it.isNull("summary")) null else it.optString("summary").takeIf { s -> s.isNotBlank() },
                        )
                    }
                    add(NoteThreadLink(threadId = tid, host = host, lastResult = lr))
                }
            }
        }
        return doc.copy(updatedBy = updatedBy, threads = threads)
    }

    fun parseNotesFeed(raw: String): NotesFeedSnapshot {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return NotesFeedSnapshot(emptyList())
        val payload = root.optJSONObject("workspaceListing") ?: root
        val entries = payload.optJSONArray("notes") ?: payload.optJSONArray("entries") ?: JSONArray()
        val notes = buildList(entries.length()) {
            for (i in 0 until entries.length()) {
                val item = entries.optJSONObject(i) ?: continue
                if (item.optString("kind").equals("directory", ignoreCase = true)) continue
                val rawPath = item.optString("path").ifBlank { item.optString("relativePath") }
                val path = stripNotesPrefix(rawPath)
                if (path.isBlank()) continue
                val folder = path.substringBefore("/", "").takeIf { path.contains("/") && it.isNotEmpty() }
                val statusStr = item.optString("status", "idea").lowercase()
                val status = NoteStatus.entries.firstOrNull { it.wireName == statusStr } ?: NoteStatus.IDEA
                add(
                    NoteSummaryItem(
                        path = path,
                        folder = folder,
                        title = item.optString("title").ifBlank { path.substringAfterLast('/').removeSuffix(".md") },
                        status = status,
                        pinned = item.optBoolean("pinned", false),
                        preview = item.optString("preview"),
                        revision = item.optString("revision").ifBlank { item.optString("version") },
                        updatedAt = item.optString("updatedAt"),
                        size = item.optInt("size", 0),
                    ),
                )
            }
        }
        val folders = notes.mapNotNull { it.folder }.distinct().sorted()
        return NotesFeedSnapshot(notes = notes, folders = folders, truncated = payload.optBoolean("truncated", false))
    }

    fun parseNoteDocument(
        path: String,
        raw: String,
        fallbackBody: String = "",
        fallbackStatus: NoteStatus? = null,
    ): NoteDocumentItem {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val payload = root.optJSONObject("workspaceFile")
            ?: root.optJSONObject("workspaceFileWritten")
            ?: root
        val body = payload.optString("body").ifBlank { payload.optString("contents").ifBlank { fallbackBody } }
        val statusStr = payload.optString("status").lowercase()
        val status = NoteStatus.entries.firstOrNull { it.wireName == statusStr } ?: fallbackStatus ?: NoteStatus.IDEA
        val resolvedPath = stripNotesPrefix(
            payload.optString("relativePath").ifBlank { payload.optString("path").ifBlank { path } },
        )
        val folder = resolvedPath.substringBefore("/", "").takeIf { resolvedPath.contains("/") && it.isNotEmpty() }
        val byteLen = if (payload.has("byteLength")) {
            payload.optInt("byteLength")
        } else {
            payload.optInt("size", body.toByteArray(Charsets.UTF_8).size)
        }
        return NoteDocumentItem(
            path = resolvedPath,
            folder = folder,
            title = payload.optString("title").ifBlank { resolvedPath.substringAfterLast('/').removeSuffix(".md") },
            status = status,
            pinned = payload.optBoolean("pinned", false),
            preview = payload.optString("preview").ifBlank { body.lineSequence().firstOrNull { it.isNotBlank() }?.take(140).orEmpty() },
            revision = payload.optString("revision").ifBlank { payload.optString("version") },
            updatedAt = payload.optString("updatedAt"),
            size = byteLen,
            body = body,
        )
    }
}
