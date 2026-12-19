package si.goat.mobile.features.reviewdecisions

import java.text.DateFormat
import java.util.Date

/**
 * Decision inbox rows and copy.
 * Anchors: apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:24-240,
 * packages/contracts/src/decisions.ts:9-60.
 */
enum class DecisionStatus(val label: String) {
    OPEN("Open"),
    ANSWERED("Answered"),
    EXPIRED("Expired"),
    WITHDRAWN("Withdrawn"),
}

data class DecisionOption(val id: String, val label: String, val consequence: String? = null)
data class DecisionQuestionOption(val label: String, val description: String? = null)
data class DecisionPendingQuestion(val text: String, val options: List<DecisionQuestionOption>)

data class DecisionRecord(
    val id: String,
    val environmentId: String?,
    val host: String?,
    val title: String,
    val context: String?,
    val options: List<DecisionOption>,
    val recommended: String?,
    val requiredProfile: String,
    val expiresAtMs: Long?,
    val status: DecisionStatus,
    val answer: String?,
    val answeredBy: String?,
    val answeredByLabel: String? = null,
    val createdAtMs: Long,
    val updatedAtMs: Long,
    val humanRequired: Boolean,
    val pendingQuestions: List<DecisionPendingQuestion> = emptyList(),
)

/** Paired machines, including disconnected ones. Connected means ready for Settings queries.
 * apps/mobile/src/features/settings/settings-environment-filter.tsx:28-38,123-129.
 */
data class DecisionEnvironment(val environmentId: String, val label: String, val connected: Boolean = true)

/** apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:131-136.
 * A null status is omitted from the decision-list input.
 */
data class DecisionHistoryQuery(val environmentId: String, val status: String?, val limit: Int = 100) {
    companion object {
        fun of(environmentId: String, includeClosed: Boolean) =
            DecisionHistoryQuery(environmentId, status = if (includeClosed) null else "open")
    }
}

data class DecisionUnavailableHost(val host: String, val message: String)

data class DecisionHistoryPage(
    val items: List<DecisionRecord>,
    val truncated: Boolean = false,
    val unavailableHosts: List<DecisionUnavailableHost> = emptyList(),
)

data class DecisionHistorySection(
    val environment: DecisionEnvironment,
    val loading: Boolean = true,
    val page: DecisionHistoryPage? = null,
    val error: String? = null,
    internal val generation: Long = 0,
)

/** apps/mobile/src/features/settings/settings-environment-filter.logic.ts:3-19.
 * Null selects all, including future connections. An empty set explicitly selects none.
 */
data class DecisionHistoryUiState(
    val environments: List<DecisionEnvironment> = emptyList(),
    val selectedIds: Set<String>? = null,
    val includeClosed: Boolean = false,
    val sections: List<DecisionHistorySection> = emptyList(),
) {
    fun withTargets(
        machines: List<DecisionEnvironment> = environments,
        selection: Set<String>? = selectedIds,
    ): DecisionHistoryUiState {
        val previous = sections.associateBy { it.environment.environmentId }
        val targets = machines.filter { it.connected && (selection == null || it.environmentId in selection) }
        return copy(
            environments = machines,
            selectedIds = selection,
            sections = targets.map { machine ->
                previous[machine.environmentId]?.copy(environment = machine) ?: DecisionHistorySection(machine)
            },
        )
    }
}

object DecisionHistoryFormat {
    const val SCREEN_TITLE = "Decision inbox"
    const val CLOCK_ACCESSIBILITY_LABEL = "Decision history"
    const val INTRO = "Decisions your agents asked for. Answer open decisions in the Inbox tab."

    fun toggleLabel(includeClosed: Boolean): String =
        if (includeClosed) "Show open only" else "Show answered and expired"

    fun profileLabel(profile: String): String = when (profile.trim().lowercase()) {
        "owner" -> "Owner"
        "worker" -> "Worker"
        "operator" -> "Operator"
        "reviewer" -> "Reviewer"
        "admin" -> "Admin"
        "member" -> "Member"
        "maintainer" -> "Maintainer"
        "readonly", "read-only" -> "Read-only"
        else -> "Answer as: $profile"
    }

    fun metaLine(record: DecisionRecord): String = buildString {
        append(record.status.label)
        append(" \u00b7 ")
        append(profileLabel(record.requiredProfile))
        if (record.humanRequired) append(" \u00b7 Human response required")
        if (!record.host.isNullOrEmpty()) append(" \u00b7 ${record.host}")
    }

    fun optionLines(record: DecisionRecord): List<String> = record.options.map { option ->
        val label = if (record.recommended == option.id) "${option.label} (recommended)" else option.label
        if (option.consequence.isNullOrEmpty()) label else "$label: ${option.consequence}"
    }

    fun answerLine(record: DecisionRecord): String? {
        val answer = record.answer
        if (answer.isNullOrEmpty()) return null
        val label = record.options.firstOrNull { it.id == answer }?.label ?: answer
        val actor = record.answeredByLabel ?: record.answeredBy
        return if (actor.isNullOrEmpty()) "Answered: $label" else "Answered: $label \u00b7 $actor"
    }

    fun emptyTitle(includeClosed: Boolean): String =
        if (includeClosed) "No decisions yet." else "No open decisions."

    fun emptyBody(includeClosed: Boolean): String =
        if (includeClosed) "Decisions requested by agents on this machine will appear here."
        else "When an agent needs a choice or approval, it appears here and in the Inbox tab."

    fun expiresLine(record: DecisionRecord): String? {
        val at = record.expiresAtMs ?: return null
        val formatted = DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT).format(Date(at))
        return "Expires $formatted"
    }
}

interface ReviewDecisionsRepository {
    suspend fun loadDecisions(query: DecisionHistoryQuery): Result<DecisionHistoryPage>
}

class PreviewReviewDecisionsRepository(
    private val page: DecisionHistoryPage = samplePage(),
) : ReviewDecisionsRepository {
    override suspend fun loadDecisions(query: DecisionHistoryQuery): Result<DecisionHistoryPage> {
        val items = page.items.filter { record ->
            record.environmentId == query.environmentId &&
                (query.status == null || query.status.equals(record.status.name, ignoreCase = true))
        }
        return Result.success(
            page.copy(
                items = items.take(query.limit),
                truncated = page.truncated || items.size > query.limit,
            ),
        )
    }

    companion object {
        fun samplePage(): DecisionHistoryPage = DecisionHistoryPage(
            items = listOf(
                DecisionRecord(
                    id = "dec-ship",
                    environmentId = "env-studio",
                    host = "studio",
                    title = "Ship the release?",
                    context = "The release cut is ready for review.",
                    options = listOf(
                        DecisionOption("yes", "Yes", "Starts the release"),
                        DecisionOption("no", "No", "Keeps the cut open"),
                    ),
                    recommended = "yes",
                    requiredProfile = "owner",
                    expiresAtMs = null,
                    status = DecisionStatus.OPEN,
                    answer = null,
                    answeredBy = null,
                    createdAtMs = 1_700_000_000_000,
                    updatedAtMs = 1_700_000_100_000,
                    humanRequired = true,
                ),
            ),
        )
    }
}
