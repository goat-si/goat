package si.goat.mobile.features.reviewdecisions

import java.text.DateFormat
import java.util.Date

/**
 * Decision inbox rows, Settings environment/project filter state, and error formatting.
 *
 * RN truth:
 * - apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:24-245
 * - apps/mobile/src/features/settings/components/SettingsEnvironmentFilterHeader.tsx:128-229
 * - apps/mobile/src/features/settings/components/settingsErrorCopy.ts:9-39
 * - apps/mobile/src/features/settings/settings-environment-filter.tsx:28-38,123-159
 * - packages/contracts/src/decisions.ts:9-60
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

/**
 * Project group selectable in the Settings scope filter submenu.
 * apps/mobile/src/features/settings/settings-environment-filter.tsx:131-139,
 * apps/mobile/src/features/settings/components/SettingsEnvironmentFilterHeader.tsx:175-190,226-229.
 */
data class DecisionProjectScope(
    val key: String,
    val label: String,
    val environmentIds: Set<String>,
    val archived: Boolean = false,
)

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

/** apps/mobile/src/features/settings/settings-environment-filter.logic.ts:3-19,
 * settings-environment-filter.tsx:131-159, SettingsEnvironmentFilterHeader.tsx:140-191.
 * Null selects all, including future connections. An empty set explicitly selects none.
 */
data class DecisionHistoryUiState(
    val environments: List<DecisionEnvironment> = emptyList(),
    val selectedIds: Set<String>? = null,
    val projects: List<DecisionProjectScope> = emptyList(),
    val selectedProjectKey: String? = null,
    val includeClosed: Boolean = false,
    val sections: List<DecisionHistorySection> = emptyList(),
) {
    val selectedTargets: List<DecisionEnvironment>
        get() = environments.filter { it.connected && (selectedIds == null || it.environmentId in selectedIds) }

    val selectableProjects: List<DecisionProjectScope>
        get() {
            val activeIds = selectedTargets.map { it.environmentId }.toSet()
            return projects.filter { group -> group.environmentIds.any { it in activeIds } }
        }

    /** RN: SettingsEnvironmentFilterHeader.tsx:140-143. */
    val hasActiveFilter: Boolean
        get() = selectedIds != null || selectedProjectKey != null

    /** RN: SettingsEnvironmentFilterHeader.tsx:147-152. */
    val environmentSummary: String
        get() = when {
            selectedIds == null -> "All environments"
            selectedTargets.size == 1 -> "1 environment"
            else -> "${selectedTargets.size} environments"
        }

    /** RN: SettingsEnvironmentFilterHeader.tsx:144-146. */
    val selectedProjectLabel: String
        get() = selectableProjects.firstOrNull { it.key == selectedProjectKey }?.label
            ?: if (selectedProjectKey == null) "All projects" else "Unavailable project"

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
    const val LOAD_ERROR_FALLBACK = "Could not load decisions. Try Refresh."

    private val rawTechnicalDumpPattern = Regex(
        """(?:^|\b)(?:TypeError|ReferenceError|SyntaxError|RangeError|URIError|AbortError|FetchError):|(?:JSON\s+Parse\s+error|Unexpected\s+token\s+.+\s+in\s+JSON|Unexpected\s+end\s+of\s+JSON|ECONNREFUSED|ECONNRESET|ENOTFOUND|ETIMEDOUT|EAI_AGAIN|Network\s+request\s+failed|Failed\s+to\s+fetch|Load\s+failed|Malformed\s+[\w\s-]+\s+response\s+from\s+host)|<!doctype\s+html|<html[\s>]""",
        RegexOption.IGNORE_CASE,
    )
    private val stackFrameLinePattern = Regex("""^\s*at\s+\S+\s+\(.+:\d+:\d+\)""", RegexOption.MULTILINE)
    private val rawObjectStringPattern = Regex("""^\[object\s+\w+]$""")

    /**
     * Ports RN `formatSettingsError` (apps/mobile/src/features/settings/components/settingsErrorCopy.ts:16-39):
     * keeps clean server/domain error sentences and replaces raw technical dumps with [fallback].
     */
    fun formatSettingsError(error: Throwable?, fallback: String = LOAD_ERROR_FALLBACK): String =
        formatSettingsError(error?.message, fallback)

    fun formatSettingsError(raw: String?, fallback: String = LOAD_ERROR_FALLBACK): String {
        val trimmed = raw?.trim().orEmpty()
        if (trimmed.isEmpty()) return fallback
        if (rawObjectStringPattern.matches(trimmed)) return fallback
        val candidate = if (stackFrameLinePattern.containsMatchIn(trimmed)) {
            trimmed.split(Regex("\r?\n")).firstOrNull()?.trim().orEmpty()
        } else {
            trimmed
        }
        if (candidate.isEmpty()) return fallback
        if (stackFrameLinePattern.containsMatchIn(candidate)) return fallback
        if (rawTechnicalDumpPattern.containsMatchIn(candidate)) return fallback
        return candidate
    }

    /** RN: SettingsEnvironmentFilterHeader.tsx:226-229. */
    fun projectMenuLabel(project: DecisionProjectScope): String =
        if (project.archived) "${project.label} \u00b7 Archived" else project.label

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
