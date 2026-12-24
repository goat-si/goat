package si.goat.mobile.features.settings.machines

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.rpc.optNullableString

/** Why a machine could not be checked (crates/goat2-contracts/src/fleet_update.rs FleetHostErrorReason). */
enum class EnvironmentUpdateProblemReason(val wire: String) {
    HOST_TOO_OLD("host_too_old"),
    RELAY_SLOW("relay_slow"),
    NO_ANSWER("no_answer"),
    STILL_CHECKING("still_checking"),
    UNREACHABLE("unreachable"),
    UPDATE_ON_MACHINE("update_on_machine"),
}

/** [message] is the computer's own English text, shown when this phone does not know [reason]. */
data class EnvironmentUpdateProblem(val reason: EnvironmentUpdateProblemReason?, val message: String? = null)

/** What one `fleet_update_check` said about one machine: GOAT itself, its runtimes, and what could not be checked. */
data class EnvironmentUpdateReport(
    val currentVersion: String? = null,
    val availableVersion: String? = null,
    val platform: String? = null,
    /** Names of the runtimes with an update, with the version when the computer names one. */
    val runtimeUpdates: List<String> = emptyList(),
    val uncheckedRuntimes: List<String> = emptyList(),
    val problem: EnvironmentUpdateProblem? = null,
) {
    /** True only when the computer checked everything and found nothing. */
    val isUpToDate: Boolean
        get() = problem == null && availableVersion == null && runtimeUpdates.isEmpty() && uncheckedRuntimes.isEmpty()

    companion object {
        private val VERSION_UNKNOWN = Regex("latest_version_unknown|unable to determine", RegexOption.IGNORE_CASE)

        /** Reasons about the rest of the fleet. This phone asks only about the computer itself. */
        private val OTHER_MACHINE_REASONS = setOf("hub_unreachable", "hub_too_old")

        fun parse(raw: String, environmentId: String): EnvironmentUpdateReport {
            val root = runCatching { JSONObject(raw) }.getOrNull() ?: return unknown()
            val payload = root.optJSONObject("fleetUpdateCheck") ?: root
            val servers = payload.optJSONArray("appAndServers").objects()
            val own = servers.firstOrNull { it.isOwn(environmentId) } ?: servers.singleOrNull()
            val ownHosts = setOfNotNull("local", environmentId, own?.optNullableString("host"), own?.optNullableString("id"))
            val available = own?.takeIf { it.optBoolean("updateAvailable", false) }?.optNullableString("availableVersion")
                ?: servers.firstOrNull { it.optBoolean("updateAvailable", false) }?.optNullableString("availableVersion")
                ?: payload.optNullableString("targetVersion")
            val runtimes = payload.optJSONArray("runtimes").objects().filter { row ->
                row.optNullableString("host")?.let { it in ownHosts } ?: true
            }
            return EnvironmentUpdateReport(
                currentVersion = own?.optNullableString("currentVersion"),
                availableVersion = available,
                platform = own?.optNullableString("platform"),
                runtimeUpdates = runtimes.filter { it.optBoolean("updateAvailable", false) }.map { row ->
                    listOfNotNull(row.runtimeName(), row.optNullableString("availableVersion")).joinToString(" ")
                },
                uncheckedRuntimes = runtimes.filter { !it.optBoolean("updateAvailable", false) && it.versionUnknown() }.map { it.runtimeName() },
                problem = problemOf(payload, own, ownHosts, available),
            )
        }

        private fun unknown() = EnvironmentUpdateReport(problem = EnvironmentUpdateProblem(null))

        private fun problemOf(payload: JSONObject, own: JSONObject?, ownHosts: Set<String>, available: String?): EnvironmentUpdateProblem? {
            val error = payload.optJSONArray("errors").objects().firstOrNull { entry ->
                entry.optNullableString("reason") !in OTHER_MACHINE_REASONS && (entry.optNullableString("host") ?: "local") in ownHosts
            }
            if (error != null) {
                val reason = EnvironmentUpdateProblemReason.entries.firstOrNull { it.wire == error.optNullableString("reason") }
                return EnvironmentUpdateProblem(reason, error.optNullableString("error"))
            }
            val timedOut = payload.optJSONArray("timedOutHosts").let { hosts ->
                (0 until (hosts?.length() ?: 0)).any { hosts?.optString(it) in ownHosts }
            }
            return when {
                timedOut -> EnvironmentUpdateProblem(EnvironmentUpdateProblemReason.NO_ANSWER)
                payload.optBoolean("checkingMore", false) -> EnvironmentUpdateProblem(EnvironmentUpdateProblemReason.STILL_CHECKING)
                available == null && (own == null || own.versionUnknown()) -> EnvironmentUpdateProblem(null)
                else -> null
            }
        }

        private fun JSONObject.isOwn(environmentId: String): Boolean =
            optBoolean("isLocal", false) || optNullableString("id") == environmentId || optNullableString("nodeId") == environmentId

        private fun JSONObject.runtimeName(): String = optNullableString("runtime") ?: optNullableString("id").orEmpty()

        private fun JSONObject.versionUnknown(): Boolean = optNullableString("reason")?.let(VERSION_UNKNOWN::containsMatchIn) == true

        private fun JSONArray?.objects(): List<JSONObject> =
            if (this == null) emptyList() else (0 until length()).mapNotNull(::optJSONObject)
    }
}
