package si.goat.mobile.features.threads.list

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.features.inbox.InboxUnreadableThreadsStore

/** The longest duration preset a host accepts (packages/contracts/src/snoozePresets.ts:4). */
private const val MAX_SNOOZE_PRESET_MINUTES = 30 * 24 * 60
private const val MAX_SNOOZE_PRESETS = 8
private val PRESET_TIME_REGEX = Regex("^([01]\\d|2[0-3]):([0-5]\\d)$")

/** Snooze menus from each host's `settings.snoozePresets` (RN `snoozePresetsByEnvironmentId`, thread-list-environments.ts:87-93). */
internal object HostSnoozePresetsStore {
    private val _presets = MutableStateFlow<Map<String, List<SnoozePresetSetting>>>(emptyMap())
    val presets: StateFlow<Map<String, List<SnoozePresetSetting>>> = _presets.asStateFlow()

    fun acceptFrame(environmentId: String, frame: JSONObject) {
        val settings = frame.optJSONObject("settings") ?: return
        val parsed = parseSnoozePresets(settings)
        // A host without the field is older than custom presets and uses the default menu.
        _presets.update { if (parsed == null) it - environmentId else it + (environmentId to parsed) }
    }

    fun clearForTesting() {
        _presets.value = emptyMap()
    }
}

/** Entries this version does not know, such as a newer host's day name, are left out. */
internal fun parseSnoozePresets(settings: JSONObject): List<SnoozePresetSetting>? {
    val rows = settings.optJSONArray("snoozePresets") ?: return null
    return (0 until rows.length()).mapNotNull { index ->
        val row = rows.optJSONObject(index) ?: return@mapNotNull null
        when (row.optString("kind")) {
            "after" -> row.optInt("minutes", 0).takeIf { it in 1..MAX_SNOOZE_PRESET_MINUTES }?.let(SnoozePresetSetting::After)
            "at" -> PRESET_TIME_REGEX.matchEntire(row.optString("time"))?.let { time ->
                SnoozePresetSetting.At(row.optString("day"), time.groupValues[1].toInt(), time.groupValues[2].toInt())
            }
            else -> null
        }
    }.take(MAX_SNOOZE_PRESETS)
}

/** The presets for a thread on [environmentId]: its own host's, else those of the paired host that relays it. */
internal fun Map<String, List<SnoozePresetSetting>>.snoozePresetsFor(
    environmentId: String,
    access: ThreadHostAccessSnapshot,
): List<SnoozePresetSetting> = this[environmentId]
    ?: access.routesTo(environmentId).firstNotNullOfOrNull { this[it.transportEnvironmentId] }
    ?: DEFAULT_SNOOZE_PRESETS

/**
 * Reads the host settings and inbox frames that lists show. Registered with a host's hello, the first frame of a
 * connection, so nothing the host sends once at connect is missed.
 */
internal object HostListFrames {
    private val listener: (String, JSONObject) -> Unit = { environmentId, frame ->
        when (frame.optString("type")) {
            "settings" -> HostSnoozePresetsStore.acceptFrame(environmentId, frame)
            "inbox" -> InboxUnreadableThreadsStore.acceptFrame(environmentId, frame)
        }
    }

    fun ensureRegistered() {
        HostLiveFeatureFrameBus.register(listener)
    }
}
