package si.goat.mobile.features.settings

import java.util.concurrent.ConcurrentHashMap
import org.json.JSONObject
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.features.threads.list.ThreadHostAccessStore

/** What one computer lets this phone do. A null means the computer has not said. */
internal data class SettingsHostPermissions(
    val operate: Boolean? = null,
    val settingsWrite: Boolean? = null,
    val routineCrud: Boolean? = null,
) {
    /** The host checks every command itself, so an unknown permission is offered and a refused one is not. */
    val canOperate: Boolean get() = operate != false
    val canWriteSettings: Boolean get() = settingsWrite != false && canOperate
    val canEditRoutines: Boolean get() = routineCrud != false && canWriteSettings
}

/**
 * The phone's granted scopes (`phone_hello.scopes`, absent when the phone holds all of them) and the computer's
 * `host_status.mobileRoutineCrud`. Both arrive when the phone connects, so the settings service attaches this early.
 */
internal object SettingsHostPermissionStore {
    private const val OPERATE = "orchestration:operate"
    private const val SETTINGS_WRITE = "settings:write"
    private val latest = ConcurrentHashMap<String, SettingsHostPermissions>()
    private val listener: (String, JSONObject) -> Unit = listener@{ environmentId, frame ->
        if (!frame.isNull("machine")) return@listener
        when (frame.optString("type")) {
            "phone_hello" -> {
                val scopes = frame.optJSONArray("scopes")?.let { list -> (0 until list.length()).map(list::optString).toSet() }
                latest[environmentId] = SettingsHostPermissions(
                    operate = scopes == null || OPERATE in scopes,
                    settingsWrite = scopes == null || SETTINGS_WRITE in scopes,
                )
            }
            "host_status" -> latest.compute(environmentId) { _, known ->
                (known ?: SettingsHostPermissions()).copy(routineCrud = frame.optBoolean("mobileRoutineCrud", false))
            }
        }
    }

    fun attach() {
        HostLiveFeatureFrameBus.register(listener)
    }

    /** The thread list reads the operate scope from the same hello, which also covers a computer reached through another one. */
    fun current(environmentId: String): SettingsHostPermissions {
        val known = latest[environmentId] ?: SettingsHostPermissions()
        return known.copy(operate = known.operate ?: ThreadHostAccessStore.snapshot.value.accessFor(environmentId)?.canOperate)
    }
}
