package si.goat.mobile.features.settings.memory

import android.content.Context
import android.content.SharedPreferences
import org.json.JSONException
import org.json.JSONObject

/**
 * [SharedPreferences]-backed [MemoryUndoNoticeStore] so a queued or interrupted memory undo survives
 * process restarts (RN `apps/mobile/src/features/settings/memoryUndoQueue.ts:4-59`).
 *
 * Storage contract:
 * - Preferences file: [PREFS_NAME] (`Context.MODE_PRIVATE`)
 * - Key: [KEY_MEMORY_UNDO_QUEUE] (`"memory-undo-queue"`, matching RN `MEMORY_UNDO_KEY`)
 * - JSON schema (version 1):
 *   ```json
 *   {
 *     "v": 1,
 *     "name": "<file display name>",
 *     "deviceId": "<paired host device id>",
 *     "machine": "<paired host display label>"
 *   }
 *   ```
 *   Reads accept payloads with `"v": 1` or without `"v"` (RN 3-field payload), validate that `name`,
 *   `deviceId` and `machine` are JSON strings with non-blank `name` and `deviceId`, and return `null`
 *   without throwing on corrupt JSON, wrong value types, missing fields, or unsupported future versions.
 */
class SharedPreferencesMemoryUndoNoticeStore(
    private val prefs: SharedPreferences,
    private val key: String = KEY_MEMORY_UNDO_QUEUE,
) : MemoryUndoNoticeStore {
    constructor(context: Context) : this(
        context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE),
    )

    override fun save(notice: MemoryInterruptedUndoNotice) {
        val payload = JSONObject()
            .put(FIELD_VERSION, SCHEMA_VERSION)
            .put(FIELD_NAME, notice.name)
            .put(FIELD_DEVICE_ID, notice.deviceId)
            .put(FIELD_MACHINE, notice.machine)
            .toString()
        prefs.edit().putString(key, payload).apply()
    }

    override fun read(): MemoryInterruptedUndoNotice? {
        val raw = try {
            prefs.getString(key, null)
        } catch (_: ClassCastException) {
            return null
        } ?: return null
        return parseNotice(raw)
    }

    override fun clear() {
        prefs.edit().remove(key).apply()
    }

    private fun parseNotice(raw: String): MemoryInterruptedUndoNotice? {
        val obj = try {
            JSONObject(raw)
        } catch (_: JSONException) {
            return null
        }
        if (obj.has(FIELD_VERSION)) {
            val version = obj.opt(FIELD_VERSION)
            if (version !is Int || version != SCHEMA_VERSION) return null
        }
        val name = obj.opt(FIELD_NAME) as? String ?: return null
        val deviceId = obj.opt(FIELD_DEVICE_ID) as? String ?: return null
        val machine = obj.opt(FIELD_MACHINE) as? String ?: return null
        if (name.isBlank() || deviceId.isBlank()) return null
        return MemoryInterruptedUndoNotice(name = name, deviceId = deviceId, machine = machine)
    }

    companion object {
        const val PREFS_NAME = "goat_settings_memory_undo"
        const val KEY_MEMORY_UNDO_QUEUE = "memory-undo-queue"
        const val SCHEMA_VERSION = 1

        private const val FIELD_VERSION = "v"
        private const val FIELD_NAME = "name"
        private const val FIELD_DEVICE_ID = "deviceId"
        private const val FIELD_MACHINE = "machine"
    }
}
