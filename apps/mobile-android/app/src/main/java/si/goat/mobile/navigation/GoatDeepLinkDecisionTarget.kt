package si.goat.mobile.navigation

import si.goat.mobile.core.models.HostScopedThreadId

private const val MAX_TARGET_ID_LENGTH = 256

/**
 * The request a Decisions link or notification points at (RN `readDecisionRequestTarget`, decisionInbox.ts:65-101).
 * A push may know only part of it, so every field but one of [requestId] and [threadId] can be missing.
 */
data class GoatDecisionTarget(
    val requestId: String? = null,
    val threadId: String? = null,
    val environmentId: String? = null,
    val originEnvironmentId: String? = null,
    val originTaskId: String? = null,
    val originBotId: String? = null,
) {
    /** The task that asked: the bot conversation a link names, else the thread of the request. */
    val originRoute: GoatRoute?
        get() {
            if (originTaskId != null && originEnvironmentId != null) return GoatRoute.GoatBot(originBotId, originEnvironmentId)
            val scoped = threadId?.let { HostScopedThreadId.parse(it, environmentId.orEmpty()) } ?: return null
            if (scoped.environmentId.isBlank() || scoped.threadId.isBlank()) return null
            return GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(scoped.environmentId, scoped.threadId)))
        }

    companion object {
        fun from(query: Map<String, String>): GoatDecisionTarget? {
            fun id(key: String): String? = query[key]?.trim()?.takeIf { value ->
                value.isNotEmpty() && value.length <= MAX_TARGET_ID_LENGTH && value.none { it.isISOControl() }
            }
            return GoatDecisionTarget(
                requestId = id("requestId"),
                threadId = id("threadId"),
                environmentId = id("environmentId"),
                originEnvironmentId = id("originEnvironmentId"),
                originTaskId = id("originTaskId"),
                originBotId = id("originBotId"),
            ).takeIf { it.requestId != null || it.threadId != null }
        }
    }
}

/** The Decisions page opened for one request. It has the same name as [GoatRoute.Decisions], so the same screen draws it. */
data class DecisionTargetRoute(val target: GoatDecisionTarget) : GoatRoute(GoatRouteName.Decisions)
