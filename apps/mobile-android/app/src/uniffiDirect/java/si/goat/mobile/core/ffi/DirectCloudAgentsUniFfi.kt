package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.cloudAgentRequestJson as nativeCloudAgentRequestJson
import expo.modules.goatpenrs.core.cloudAgentsAvailableJson as nativeCloudAgentsAvailableJson
import expo.modules.goatpenrs.core.cloudAgentsCostLimitCents as nativeCloudAgentsCostLimitCents
import expo.modules.goatpenrs.core.cloudAgentsRefusalIsDefinite as nativeCloudAgentsRefusalIsDefinite
import expo.modules.goatpenrs.core.projectCloudAgentsJson as nativeProjectCloudAgentsJson

/** The cloud agents rules of the shared core (goat2-client-core domains/cloud_agents). */
internal object DirectCloudAgentsUniFfi {
    fun isAvailable(hostStatusJson: String): Boolean = nativeCloudAgentsAvailableJson(hostStatusJson)

    fun project(answerJson: String, overviewJson: String): String = nativeProjectCloudAgentsJson(answerJson, overviewJson)

    fun request(stepJson: String): String = nativeCloudAgentRequestJson(stepJson)

    fun isDefinite(code: String?): Boolean = nativeCloudAgentsRefusalIsDefinite(code)

    fun limitCents(typed: String, currentCents: Int?): Int? =
        nativeCloudAgentsCostLimitCents(typed, currentCents?.coerceAtLeast(0)?.toUInt())?.toInt()
}
