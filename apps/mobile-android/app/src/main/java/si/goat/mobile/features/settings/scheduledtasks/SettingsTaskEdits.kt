package si.goat.mobile.features.settings.scheduledtasks

/** Paired phones send only edited fields. The host owns the project, model and workspace on update. */
data class SettingsTaskPatch(
    val title: String? = null,
    val prompt: String? = null,
    val schedule: ScheduledTaskSchedule? = null,
    val enabled: Boolean? = null,
    val notificationPolicy: String? = null,
) {
    fun applyTo(latest: ScheduledTaskRecord) = latest.copy(
        title = title ?: latest.title,
        prompt = prompt ?: latest.prompt,
        schedule = schedule ?: latest.schedule,
        enabled = enabled ?: latest.enabled,
        notificationPolicy = notificationPolicy ?: latest.notificationPolicy,
    )
}

internal const val TEAM_REDACTION = "[team routine definition available on desktop]"

internal fun ScheduledTaskUpsertRequest.delta(base: ScheduledTaskRecord) = SettingsTaskPatch(
    title.takeUnless { it == base.title.trim() },
    prompt.takeUnless { it == base.prompt.trim() || it == TEAM_REDACTION || base.prompt == TEAM_REDACTION },
    schedule.takeUnless { it == base.schedule },
    enabled.takeUnless { it == base.enabled },
    notificationPolicy?.takeUnless { it == base.notificationPolicy },
)
