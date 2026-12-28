package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.cloudAgentRequestJson as nativeCloudAgentRequestJson
import expo.modules.goatpenrs.core.cloudAgentsAvailableJson as nativeCloudAgentsAvailableJson
import expo.modules.goatpenrs.core.cloudAgentsCostLimitCents as nativeCloudAgentsCostLimitCents
import expo.modules.goatpenrs.core.cloudAgentsRefreshSettles as nativeCloudAgentsRefreshSettles
import expo.modules.goatpenrs.core.cloudAgentsStartRetry as nativeCloudAgentsStartRetry
import expo.modules.goatpenrs.core.cloudAgentsStepOutcome as nativeCloudAgentsStepOutcome
import expo.modules.goatpenrs.core.cloudStartFormJson as nativeCloudStartFormJson
import expo.modules.goatpenrs.core.cloudStartRequestJson as nativeCloudStartRequestJson
import expo.modules.goatpenrs.core.projectCloudAgentsJson as nativeProjectCloudAgentsJson
import expo.modules.goatpenrs.core.projectCloudPreflightJson as nativeProjectCloudPreflightJson

/** The cloud agents rules of the shared core (goat2-client-core domains/cloud_agents). */
internal object DirectCloudAgentsUniFfi {
    fun isAvailable(hostStatusJson: String): Boolean = nativeCloudAgentsAvailableJson(hostStatusJson)

    fun project(answerJson: String, overviewJson: String): String = nativeProjectCloudAgentsJson(answerJson, overviewJson)

    fun request(stepJson: String): String = nativeCloudAgentRequestJson(stepJson)

    fun stepOutcome(action: String, code: String?, held: String?): String = nativeCloudAgentsStepOutcome(action, code, held)

    fun refreshSettles(outcome: String, waitedMs: Long): Boolean =
        nativeCloudAgentsRefreshSettles(outcome, waitedMs.coerceAtLeast(0).toULong())

    fun limitCents(typed: String, currentCents: Int?): Int? =
        nativeCloudAgentsCostLimitCents(typed, currentCents?.coerceAtLeast(0)?.toUInt())?.toInt()

    fun startForm(overviewJson: String, inputJson: String): String = nativeCloudStartFormJson(overviewJson, inputJson)

    fun startRequest(overviewJson: String, stepJson: String): String = nativeCloudStartRequestJson(overviewJson, stepJson)

    fun projectPreflight(answerJson: String): String = nativeProjectCloudPreflightJson(answerJson)

    fun startRetry(held: String?, isSame: Boolean): String = nativeCloudAgentsStartRetry(held, isSame)
}
