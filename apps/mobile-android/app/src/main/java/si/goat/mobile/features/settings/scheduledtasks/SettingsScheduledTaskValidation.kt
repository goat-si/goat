package si.goat.mobile.features.settings.scheduledtasks

import kotlin.math.roundToLong

/**
 * Schedule and webhook validation rules for Scheduled Tasks
 * (RN features/settings/scheduledTaskDraft.ts:86-191,
 * packages/client-runtime/src/scheduledTaskWebhook.ts,
 * packages/contracts/src/scheduledTask.ts,
 * SettingsScheduledTasksRouteScreen.tsx:572-612).
 */

const val MAX_WEBHOOK_DELIVERY_AGE_MINUTES: Int = 24 * 60
const val MAX_WEBHOOK_FILTERS: Int = 16
const val DEFAULT_WEBHOOK_PROMPT: String = "Handle this webhook:\n{{body}}"
private const val JS_MAX_SAFE_INTEGER: Double = 9_007_199_254_740_991.0

private var nextFilterIdCounter = 0

fun nextWebhookFilterDraft(
    path: String = "",
    op: WebhookFilterOp = WebhookFilterOp.EQUALS,
    value: String = "",
): WebhookFilterDraft = WebhookFilterDraft(
    id = "filter-${++nextFilterIdCounter}",
    path = path,
    op = op,
    value = value,
)

fun webhookFilterDraftsFrom(filters: List<WebhookFilterValue>?): List<WebhookFilterDraft> =
    (filters ?: emptyList()).map { filter ->
        val textValue = when (filter) {
            is WebhookFilterValue.Exists -> ""
            is WebhookFilterValue.InList -> filter.values.joinToString(", ")
            is WebhookFilterValue.Text -> filter.value
        }
        nextWebhookFilterDraft(path = filter.path, op = filter.op, value = textValue)
    }

fun webhookFilterDraftsChanged(
    saved: List<WebhookFilterDraft>,
    current: List<WebhookFilterDraft>,
): Boolean {
    if (saved.size != current.size) return true
    return saved.indices.any { index ->
        val s = saved[index]
        val c = current[index]
        s.path != c.path || s.op != c.op || (s.op != WebhookFilterOp.EXISTS && s.value != c.value)
    }
}

private val DEDUPE_PLACEHOLDER_REGEX =
    Regex("""\{\{\s*(?:(?:body|headers|query)(?:\.[^{}.\s]+)*|request)\s*\}\}""")

/** Matches packages/contracts/src/scheduledTask.ts:78-83. */
fun isWebhookDedupeTemplate(template: String): Boolean {
    val hasMatch = DEDUPE_PLACEHOLDER_REGEX.containsMatchIn(template)
    val remainder = DEDUPE_PLACEHOLDER_REGEX.replace(template, "")
    return hasMatch && !remainder.contains("{{") && !remainder.contains("}}")
}

/** Matches packages/client-runtime/src/scheduledTaskWebhook.ts:20-26. */
fun parseMaxDeliveryAge(value: String): ParsedDeliveryAge {
    val trimmed = value.trim()
    if (trimmed.isEmpty()) return ParsedDeliveryAge.Valid(null)
    val minutes = trimmed.toIntOrNull()
    return if (minutes != null && minutes in 1..MAX_WEBHOOK_DELIVERY_AGE_MINUTES) {
        ParsedDeliveryAge.Valid(minutes)
    } else {
        ParsedDeliveryAge.Invalid
    }
}

private val FILTER_PATH_REGEX = Regex("""^(body|headers|query)(\.|$)""")
private val FILTER_LIST_VALUE_REGEX = Regex("""^[^,\s](?:[^,]*[^,\s])?$""")

/** Matches packages/client-runtime/src/scheduledTaskWebhook.ts:34-79. */
fun parseWebhookFilterDrafts(drafts: List<WebhookFilterDraft>): ParsedWebhookFilters {
    if (drafts.size > MAX_WEBHOOK_FILTERS) {
        return ParsedWebhookFilters.Error("Use at most $MAX_WEBHOOK_FILTERS filters.")
    }
    val parsed = mutableListOf<WebhookFilterValue>()
    drafts.forEachIndexed { index, draft ->
        val path = draft.path.trim()
        val pathValid = path.isNotEmpty() && FILTER_PATH_REGEX.containsMatchIn(path)
        val filter: WebhookFilterValue? = if (!pathValid) {
            null
        } else when (draft.op) {
            WebhookFilterOp.EXISTS -> WebhookFilterValue.Exists(path)
            WebhookFilterOp.IN -> {
                val items = draft.value.split(",").map { it.trim() }.filter { it.isNotEmpty() }
                if (items.isNotEmpty() && items.all { FILTER_LIST_VALUE_REGEX.matches(it) }) {
                    WebhookFilterValue.InList(path, items)
                } else {
                    null
                }
            }
            WebhookFilterOp.EQUALS, WebhookFilterOp.NOT_EQUALS, WebhookFilterOp.STARTS_WITH ->
                WebhookFilterValue.Text(path, draft.op, draft.value)
        }
        if (filter == null) {
            val suffix = when (draft.op) {
                WebhookFilterOp.EXISTS -> "."
                WebhookFilterOp.IN -> ", and at least one value."
                else -> ", and a value."
            }
            return ParsedWebhookFilters.Error("Filter ${index + 1} needs a path under body, headers or query$suffix")
        }
        parsed += filter
    }
    return ParsedWebhookFilters.Valid(parsed)
}

private fun formatMinutes(minutes: Double): String {
    val asLong = minutes.toLong()
    return if (minutes == asLong.toDouble()) asLong.toString() else minutes.toString()
}

/** Matches RN features/settings/scheduledTaskDraft.ts:86-121. */
fun scheduleDraftForTask(schedule: ScheduledTaskSchedule): ScheduleDraft = when (schedule) {
    is ScheduledTaskSchedule.FixedTime -> DEFAULT_SCHEDULE_DRAFT.copy(
        mode = ScheduleMode.FIXED_TIME,
        timeOfDay = schedule.timeOfDay,
        weekdays = if (!schedule.weekdays.isNullOrEmpty()) {
            schedule.weekdays.distinct().sorted()
        } else {
            listOf(0, 1, 2, 3, 4, 5, 6)
        },
    )
    is ScheduledTaskSchedule.Interval -> DEFAULT_SCHEDULE_DRAFT.copy(
        mode = ScheduleMode.INTERVAL,
        intervalMinutes = formatMinutes(maxOf(1.0, schedule.everyMs / 60_000.0)),
    )
    is ScheduledTaskSchedule.Webhook -> {
        val rows = webhookFilterDraftsFrom(schedule.filters)
        DEFAULT_SCHEDULE_DRAFT.copy(
            mode = ScheduleMode.WEBHOOK,
            signature = schedule.signature,
            replayKey = schedule.replayKey.orEmpty(),
            coalesceKey = schedule.coalesceKey.orEmpty(),
            coalesceWindowSeconds = schedule.coalesceWindowSeconds?.toString().orEmpty(),
            maxDeliveryAgeMinutes = schedule.maxDeliveryAgeMinutes?.toString().orEmpty(),
            filters = rows,
            savedFilters = rows,
        )
    }
}

/** Matches RN features/settings/scheduledTaskDraft.ts:123-125 (replaces only first comma like JS String.replace). */
fun parseIntervalMinutes(value: String): Double {
    val trimmed = value.trim()
    if (trimmed.isEmpty()) return 0.0
    val normalized = trimmed.replaceFirst(",", ".")
    return normalized.toDoubleOrNull() ?: Double.NaN
}

private val TIME_OF_DAY_REGEX = Regex("""^([01]?\d|2[0-3]):[0-5]\d$""")

/** Matches RN features/settings/scheduledTaskDraft.ts:127-191. */
fun scheduleFromDraft(draft: ScheduleDraft): ScheduledTaskSchedule? {
    when (draft.mode) {
        ScheduleMode.WEBHOOK -> {
            val age = parseMaxDeliveryAge(draft.maxDeliveryAgeMinutes)
            if (age !is ParsedDeliveryAge.Valid) return null
            val replayKey = draft.replayKey.trim()
            val coalesceKey = draft.coalesceKey.trim()
            if ((replayKey.isNotEmpty() && !isWebhookDedupeTemplate(replayKey)) ||
                (coalesceKey.isNotEmpty() && !isWebhookDedupeTemplate(coalesceKey))
            ) {
                return null
            }
            val windowTrimmed = draft.coalesceWindowSeconds.trim()
            val coalesceWindowSeconds = if (windowTrimmed.isEmpty()) {
                null
            } else {
                val parsedWindow = windowTrimmed.toIntOrNull()
                if (parsedWindow == null || parsedWindow !in 10..3600) return null
                parsedWindow
            }
            val parsedFilters = parseWebhookFilterDrafts(draft.filters)
            if (parsedFilters !is ParsedWebhookFilters.Valid) return null
            return ScheduledTaskSchedule.Webhook(
                signature = draft.signature?.let {
                    WebhookSignatureConfig(header = it.header, encoding = it.encoding, prefix = it.prefix)
                },
                maxDeliveryAgeMinutes = age.minutes,
                replayKey = replayKey.ifEmpty { null },
                coalesceKey = coalesceKey.ifEmpty { null },
                coalesceWindowSeconds = coalesceWindowSeconds,
                filters = if (webhookFilterDraftsChanged(draft.savedFilters, draft.filters)) {
                    parsedFilters.filters
                } else {
                    null
                },
            )
        }
        ScheduleMode.INTERVAL -> {
            val minutes = parseIntervalMinutes(draft.intervalMinutes)
            if (!minutes.isFinite() || minutes < 1.0) return null
            val rawMs = minutes * 60_000.0
            if (!rawMs.isFinite() || rawMs > JS_MAX_SAFE_INTEGER) return null
            return ScheduledTaskSchedule.Interval(everyMs = rawMs.roundToLong())
        }
        ScheduleMode.FIXED_TIME -> {
            val weekdays = draft.weekdays.distinct().sorted()
            if (!TIME_OF_DAY_REGEX.matches(draft.timeOfDay) ||
                weekdays.isEmpty() ||
                weekdays.any { it !in 0..6 }
            ) {
                return null
            }
            return ScheduledTaskSchedule.FixedTime(
                timeOfDay = draft.timeOfDay,
                weekdays = if (weekdays.size == 7) null else weekdays,
            )
        }
    }
}

/** Matches RN SettingsScheduledTasksRouteScreen.tsx:572-612 validation order and copy. */
fun validateScheduledTaskSave(
    draft: ScheduledTaskDraft,
    availableProjectIds: List<String>,
    resolvedBaseRef: String,
): ScheduledTaskValidationError? {
    if (draft.schedule.mode == ScheduleMode.WEBHOOK &&
        parseMaxDeliveryAge(draft.schedule.maxDeliveryAgeMinutes) is ParsedDeliveryAge.Invalid
    ) {
        return ScheduledTaskValidationError(
            title = "Invalid age limit",
            message = "Enter whole minutes from 1 to $MAX_WEBHOOK_DELIVERY_AGE_MINUTES, or leave it blank.",
        )
    }
    if (draft.schedule.mode == ScheduleMode.WEBHOOK) {
        val parsedFilters = parseWebhookFilterDrafts(draft.schedule.filters)
        if (parsedFilters is ParsedWebhookFilters.Error) {
            return ScheduledTaskValidationError(title = "Invalid filter", message = parsedFilters.message)
        }
    }
    val schedule = scheduleFromDraft(draft.schedule)
    if (draft.schedule.mode == ScheduleMode.WEBHOOK && schedule == null) {
        return ScheduledTaskValidationError(
            title = "Invalid webhook settings",
            message = "Each dedupe key must contain a valid request placeholder. The coalesce window must be whole seconds from 10 to 3600, or blank.",
        )
    }
    val context = scheduledTaskContextFields(draft.copy(baseRef = resolvedBaseRef), availableProjectIds)
    if (draft.title.trim().isEmpty() ||
        draft.prompt.trim().isEmpty() ||
        schedule == null ||
        context is ScheduledTaskContextFields.Incomplete
    ) {
        return ScheduledTaskValidationError(
            title = "Incomplete task",
            message = "Add a name, prompt, project, model, valid schedule, and checkout path if needed.",
        )
    }
    if (context is ScheduledTaskContextFields.ProjectUnavailable) {
        return ScheduledTaskValidationError(
            title = "Project unavailable",
            message = "Choose a project in this environment.",
        )
    }
    return null
}
