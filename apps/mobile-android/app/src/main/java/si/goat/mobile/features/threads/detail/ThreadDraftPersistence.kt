package si.goat.mobile.features.threads.detail

import android.content.SharedPreferences
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.rpc.QuotedReplies
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment

/** Durable on-disk draft payload persisted per thread (mirrors iOS `ComposerDraftRecord`). */
data class PersistedThreadDraft(
    val draftText: String,
    val attachments: List<ComposerAttachment> = emptyList(),
    val updatedAtMs: Long = 0L,
    val quote: QuotedMessage? = null,
) {
    val isEmpty: Boolean
        get() = draftText.isEmpty() && attachments.isEmpty() && quote == null
}

/** Persistence backend for [ThreadDraftStore] so unsent drafts survive app kill/relaunch. */
interface ThreadDraftPersistence {
    fun loadAll(): Map<String, PersistedThreadDraft>
    fun saveAll(drafts: Map<String, PersistedThreadDraft>)
}

/**
 * Schema-v1 JSON [SharedPreferences]-backed [ThreadDraftPersistence] (zero reflection, API 24-safe).
 */
class SharedPreferencesThreadDraftPersistence(
    private val preferences: SharedPreferences,
    private val key: String = PREFS_KEY_DRAFTS,
    /** Leaves out files that only this process may read; their private copy is saved as soon as it exists. */
    private val skipsTemporaryFiles: Boolean = false,
) : ThreadDraftPersistence {
    override fun loadAll(): Map<String, PersistedThreadDraft> {
        val raw = preferences.getString(key, null)?.trim().orEmpty()
        if (raw.isEmpty()) return emptyMap()
        return decodeDraftsJson(raw)
    }

    override fun saveAll(drafts: Map<String, PersistedThreadDraft>) {
        val kept = if (!skipsTemporaryFiles) drafts else {
            drafts.mapValues { (_, draft) -> draft.copy(attachments = draft.attachments.filterNot { it.hasTemporaryAddress }) }
        }
        if (kept.values.all { it.isEmpty }) {
            preferences.edit().remove(key).apply()
            return
        }
        preferences.edit().putString(key, encodeDraftsJson(kept)).apply()
    }

    companion object {
        const val SCHEMA_VERSION: Int = 1
        const val PREFS_NAME: String = "goat2_thread_drafts_v1"
        const val PREFS_KEY_DRAFTS: String = "drafts_v1"

        internal fun encodeDraftsJson(drafts: Map<String, PersistedThreadDraft>): String {
            val draftsObj = JSONObject()
            for ((threadId, record) in drafts) {
                if (record.isEmpty) continue
                val attArray = JSONArray()
                for (att in record.attachments) {
                    attArray.put(
                        JSONObject().apply {
                            put("id", att.id)
                            put("name", att.name)
                            put("kind", att.kind.name)
                            put("sizeLabel", att.sizeLabel)
                            att.mimeType?.let { put("mimeType", it) }
                            att.sizeBytes?.let { put("sizeBytes", it) }
                            att.uriString?.let { put("uriString", it) }
                        },
                    )
                }
                draftsObj.put(
                    threadId,
                    JSONObject().apply {
                        put("text", record.draftText)
                        put("attachments", attArray)
                        put("updatedAtMs", record.updatedAtMs)
                        record.quote?.let(QuotedReplies::json)?.let { put(QuotedReplies.FIELD, JSONObject(it)) }
                    },
                )
            }
            return JSONObject()
                .put("version", SCHEMA_VERSION)
                .put("drafts", draftsObj)
                .toString()
        }

        internal fun decodeDraftsJson(raw: String): Map<String, PersistedThreadDraft> {
            val root = runCatching { JSONObject(raw) }.getOrNull() ?: return emptyMap()
            val draftsObj = root.optJSONObject("drafts") ?: return emptyMap()
            val out = LinkedHashMap<String, PersistedThreadDraft>()
            val keys = draftsObj.keys()
            while (keys.hasNext()) {
                val threadId = keys.next()
                val obj = draftsObj.optJSONObject(threadId) ?: continue
                val text = obj.optString("text", "")
                val attArr = obj.optJSONArray("attachments")
                val attachments = buildList {
                    if (attArr != null) {
                        for (i in 0 until attArr.length()) {
                            val item = attArr.optJSONObject(i) ?: continue
                            val id = item.optString("id", "").trim()
                            val name = item.optString("name", "").trim()
                            if (name.isEmpty()) continue
                            val kind = runCatching {
                                AttachmentKind.valueOf(item.optString("kind", AttachmentKind.FILE.name))
                            }.getOrDefault(AttachmentKind.FILE)
                            add(
                                ComposerAttachment(
                                    id = id.ifEmpty { "att-${i + 1}" },
                                    name = name,
                                    kind = kind,
                                    sizeLabel = item.optString("sizeLabel", ""),
                                    mimeType = item.optString("mimeType", "").takeIf { it.isNotEmpty() },
                                    sizeBytes = if (item.has("sizeBytes") && !item.isNull("sizeBytes")) item.optLong("sizeBytes") else null,
                                    uriString = item.optString("uriString", "").takeIf { it.isNotEmpty() },
                                ),
                            )
                        }
                    }
                }
                val record = PersistedThreadDraft(
                    draftText = text,
                    attachments = attachments,
                    updatedAtMs = obj.optLong("updatedAtMs", 0L),
                    quote = QuotedReplies.of(obj),
                )
                if (!record.isEmpty) {
                    out[threadId] = record
                }
            }
            return out
        }
    }
}
