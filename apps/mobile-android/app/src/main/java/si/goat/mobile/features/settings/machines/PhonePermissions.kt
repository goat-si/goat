package si.goat.mobile.features.settings.machines

import java.util.concurrent.ConcurrentHashMap
import org.json.JSONObject
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus

/** What a computer can let a phone do, in the order the machine page lists it (goat2-contracts phone.rs scopes). */
enum class PhonePermission(val wire: String, val label: String) {
    READ("orchestration:read", "Read threads & status"),
    OPERATE("orchestration:operate", "Run & approve agents"),
    SETTINGS_WRITE("settings:write", "Change phone-safe settings"),
    FILES_READ("filesystem:read", "Browse files"),
    FILES_WRITE("filesystem:write", "Edit files"),
    TERMINAL_READ("terminal:read", "View terminals"),
    TERMINAL_OPERATE("terminal:operate", "Control terminals"),
    DIAGNOSTICS_READ("diagnostics:read", "Read usage & diagnostics"),
}

/** The permissions of this phone on each computer it connects to directly, from phone_hello. */
internal object PhonePermissionStore {
    private val latest = ConcurrentHashMap<String, Set<PhonePermission>>()
    private val listener: (String, JSONObject) -> Unit = listener@{ environmentId, frame ->
        if (frame.optString("type") != "phone_hello" || !frame.isNull("machine")) return@listener
        // The computer leaves the list out for a phone that holds every permission.
        val granted = frame.optJSONArray("scopes")?.let { list -> List(list.length(), list::optString).toSet() }
        latest[environmentId] = PhonePermission.entries.filter { granted == null || it.wire in granted }.toSet()
    }

    fun attach() {
        HostLiveFeatureFrameBus.register(listener)
    }

    /** Null while the computer has not said, for example one that is reached through another computer. */
    fun current(environmentId: String): Set<PhonePermission>? = latest[environmentId]
}
