package si.goat.mobile.features.threads.list

import java.time.DayOfWeek
import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.LocalTime
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale

/** RN `CustomSnoozeSheet.android.tsx:49-52`. */
enum class CustomSnoozeMode(val label: String) {
    DATE("Date and time"),
    DURATION("Duration"),
}

/** RN `CustomSnoozeSheet.android.tsx:53-57` and `snoozePresets.ts:195`. */
enum class SnoozeDurationUnit(val label: String, val unitMillis: Long) {
    MINUTES("Minutes", 60_000L),
    HOURS("Hours", 3_600_000L),
    DAYS("Days", 24L * 3_600_000L),
}

data class ResolvedSnoozePreset(
    val id: String,
    val label: String,
    val whenLabel: String,
    val snoozedUntilEpochMs: Long,
)

sealed interface CustomSnoozeInput {
    data class DateTime(val date: String, val time: String) : CustomSnoozeInput
    data class Duration(val amount: String, val unit: SnoozeDurationUnit) : CustomSnoozeInput
}

data class CustomSnoozeValidation(
    val wakeEpochMs: Long?,
    val errorMessage: String?,
)

/** One entry of a host's snooze menu (`packages/contracts-rs/src/generated/SnoozePreset.ts`). */
sealed interface SnoozePresetSetting {
    data class After(val minutes: Int) : SnoozePresetSetting
    data class At(val day: String, val hour: Int, val minute: Int) : SnoozePresetSetting
}

/** RN `DEFAULT_HOST_SETTINGS.snoozePresets` (`packages/goat2-client/src/settings.ts:67-73`). */
internal val DEFAULT_SNOOZE_PRESETS: List<SnoozePresetSetting> = listOf(
    SnoozePresetSetting.After(60),
    SnoozePresetSetting.After(180),
    SnoozePresetSetting.At("today", 18, 0),
    SnoozePresetSetting.At("tomorrow", 9, 0),
    SnoozePresetSetting.At("monday", 9, 0),
)

private val DATE_REGEX = Regex("""^\d{4}-\d{2}-\d{2}$""")
private val TIME_REGEX = Regex("""^\d{2}:\d{2}$""")

/** The menu of a host that has no presets of its own. */
fun resolveDefaultSnoozePresets(
    nowEpochMs: Long,
    zoneId: ZoneId = ZoneId.systemDefault(),
    locale: Locale = Locale.getDefault(),
    is24Hour: Boolean = false,
): List<ResolvedSnoozePreset> = resolveSnoozePresets(DEFAULT_SNOOZE_PRESETS, nowEpochMs, zoneId, locale, is24Hour)

/**
 * Resolves snooze presets to sorted, deduplicated future instants
 * (`packages/goat2-client/src/shared/snoozePresets.ts:94-148`).
 */
fun resolveSnoozePresets(
    settings: List<SnoozePresetSetting>,
    nowEpochMs: Long,
    zoneId: ZoneId = ZoneId.systemDefault(),
    locale: Locale = Locale.getDefault(),
    is24Hour: Boolean = false,
): List<ResolvedSnoozePreset> {
    val nowZdt = Instant.ofEpochMilli(nowEpochMs).atZone(zoneId)
    val timeFormatter = DateTimeFormatter.ofPattern(if (is24Hour) "H:mm" else "h:mm a", locale)
    val weekdayFormatter = DateTimeFormatter.ofPattern("EEE", locale)

    val resolved = settings.mapNotNull { setting ->
        when (setting) {
            is SnoozePresetSetting.After -> {
                val wakeMs = nowEpochMs + setting.minutes * 60_000L
                val wakeZdt = Instant.ofEpochMilli(wakeMs).atZone(zoneId)
                ResolvedSnoozePreset(
                    id = "after:${setting.minutes}",
                    label = "In ${formatSnoozeDurationWords(setting.minutes)}",
                    whenLabel = timeFormatter.format(wakeZdt).let { time ->
                        if (wakeZdt.toLocalDate() == nowZdt.toLocalDate()) time else "${weekdayFormatter.format(wakeZdt)}, $time"
                    },
                    snoozedUntilEpochMs = wakeMs,
                )
            }

            is SnoozePresetSetting.At -> {
                val daysAhead = resolveDaysAhead(setting.day, nowZdt.dayOfWeek) ?: return@mapNotNull null
                val targetDate = nowZdt.toLocalDate().plusDays(daysAhead.toLong())
                val targetZdt = targetDate.atTime(setting.hour, setting.minute).atZone(zoneId)
                val wakeMs = targetZdt.toInstant().toEpochMilli()
                if (wakeMs <= nowEpochMs) return@mapNotNull null
                val label = when {
                    daysAhead == 0 -> when {
                        setting.hour < 12 -> "This morning"
                        setting.hour < 17 -> "This afternoon"
                        else -> "This evening"
                    }
                    daysAhead == 1 -> "Tomorrow"
                    setting.day == "monday" -> "Next week"
                    else -> setting.day.replaceFirstChar { it.uppercase(Locale.US) }.let { if (daysAhead == 7) "Next $it" else it }
                }
                val timeText = timeFormatter.format(targetZdt)
                val whenLabel = if (daysAhead > 1 && setting.day == "monday") "${weekdayFormatter.format(targetZdt)}, $timeText" else timeText
                val timeKey = "%02d:%02d".format(Locale.US, setting.hour, setting.minute)
                ResolvedSnoozePreset(
                    id = "at:${setting.day}:$timeKey",
                    label = label,
                    whenLabel = whenLabel,
                    snoozedUntilEpochMs = wakeMs,
                )
            }
        }
    }

    val seenMinutes = HashSet<Long>()
    return resolved
        .sortedBy { it.snoozedUntilEpochMs / 60_000L }
        .filter { preset -> seenMinutes.add(preset.snoozedUntilEpochMs / 60_000L) }
}

/**
 * Pure port of RN `resolveCustomSnooze` (`packages/goat2-client/src/shared/snoozePresets.ts:190-206`,
 * `CustomSnoozeSheet.android.tsx:73-86`).
 */
fun resolveCustomSnooze(
    input: CustomSnoozeInput,
    nowEpochMs: Long,
    zoneId: ZoneId = ZoneId.systemDefault(),
): CustomSnoozeValidation = when (input) {
    is CustomSnoozeInput.Duration -> {
        val amount = input.amount.trim().toDoubleOrNull()
        if (amount == null || !amount.isFinite() || amount <= 0.0) {
            CustomSnoozeValidation(wakeEpochMs = null, errorMessage = "Enter a positive duration.")
        } else {
            val wakeMs = nowEpochMs + (amount * input.unit.unitMillis).toLong()
            if (wakeMs > nowEpochMs) {
                CustomSnoozeValidation(wakeEpochMs = wakeMs, errorMessage = null)
            } else {
                CustomSnoozeValidation(wakeEpochMs = null, errorMessage = "Enter a positive duration.")
            }
        }
    }

    is CustomSnoozeInput.DateTime -> {
        val wakeMs = parseStrictLocalDateTimeEpochMs(input.date, input.time, zoneId)
        if (wakeMs != null && wakeMs > nowEpochMs) {
            CustomSnoozeValidation(wakeEpochMs = wakeMs, errorMessage = null)
        } else {
            CustomSnoozeValidation(wakeEpochMs = null, errorMessage = "Choose a date and time in the future.")
        }
    }
}

/** RN `localSnoozeDate` (`snoozePresets.ts:208-210`). */
fun localSnoozeDate(epochMs: Long, zoneId: ZoneId = ZoneId.systemDefault()): String {
    val date = Instant.ofEpochMilli(epochMs).atZone(zoneId).toLocalDate()
    return "%04d-%02d-%02d".format(Locale.US, date.year, date.monthValue, date.dayOfMonth)
}

/** RN `localSnoozeTime` (`snoozePresets.ts:212-214`). */
fun localSnoozeTime(epochMs: Long, zoneId: ZoneId = ZoneId.systemDefault()): String {
    val time = Instant.ofEpochMilli(epochMs).atZone(zoneId).toLocalTime()
    return "%02d:%02d".format(Locale.US, time.hour, time.minute)
}

/** RN `snoozeWakeLabel` (`snoozePresets.ts:170-180`). */
fun formatSnoozeWakeShortLabel(wakeEpochMs: Long, nowEpochMs: Long): String {
    if (wakeEpochMs <= nowEpochMs) return "now"
    val minutes = ((wakeEpochMs / 60_000L) - (nowEpochMs / 60_000L)).coerceAtLeast(1L)
    return when {
        minutes < 60L -> "${minutes}m"
        minutes < 24L * 60L -> "${(minutes + 59L) / 60L}h"
        else -> "${(minutes + 24L * 60L - 1L) / (24L * 60L)}d"
    }
}

/** RN `snoozePickerLabels` (`features/threads/customSnoozeDate.ts:19-28`). */
fun formatSnoozePickerLabels(
    epochMs: Long,
    zoneId: ZoneId = ZoneId.systemDefault(),
    locale: Locale = Locale.getDefault(),
    is24Hour: Boolean = false,
): Pair<String, String> {
    val zdt = Instant.ofEpochMilli(epochMs).atZone(zoneId)
    val dateText = DateTimeFormatter.ofPattern("MMM d", locale).format(zdt)
    val timeText = DateTimeFormatter.ofPattern(if (is24Hour) "H:mm" else "h:mm a", locale).format(zdt)
    return dateText to timeText
}

private fun parseStrictLocalDateTimeEpochMs(dateStr: String, timeStr: String, zoneId: ZoneId): Long? {
    if (!DATE_REGEX.matches(dateStr) || !TIME_REGEX.matches(timeStr)) return null
    val dParts = dateStr.split("-")
    val tParts = timeStr.split(":")
    val year = dParts[0].toIntOrNull() ?: return null
    val month = dParts[1].toIntOrNull() ?: return null
    val day = dParts[2].toIntOrNull() ?: return null
    val hour = tParts[0].toIntOrNull() ?: return null
    val minute = tParts[1].toIntOrNull() ?: return null
    val localDateTime = runCatching {
        LocalDateTime.of(LocalDate.of(year, month, day), LocalTime.of(hour, minute))
    }.getOrNull() ?: return null
    val zdt = localDateTime.atZone(zoneId)
    // Reject DST gap shifts where local fields do not round-trip (`snoozePresets.ts:200-201`).
    if (zdt.toLocalDate() != localDateTime.toLocalDate() ||
        zdt.hour != hour ||
        zdt.minute != minute
    ) {
        return null
    }
    return zdt.toInstant().toEpochMilli()
}

private fun resolveDaysAhead(day: String, current: DayOfWeek): Int? = when (day) {
    "today" -> 0
    "tomorrow" -> 1
    // A weekday is its next occurrence after today. A day this version does not know is left out.
    else -> DayOfWeek.entries.firstOrNull { it.name.equals(day, ignoreCase = true) }
        ?.let { ((it.value - current.value + 7) % 7).let { days -> if (days == 0) 7 else days } }
}

private fun formatSnoozeDurationWords(minutes: Int): String = when {
    minutes % (24 * 60) == 0 -> {
        val days = minutes / (24 * 60)
        "$days ${if (days == 1) "day" else "days"}"
    }
    minutes % 60 == 0 -> {
        val hours = minutes / 60
        "$hours ${if (hours == 1) "hour" else "hours"}"
    }
    else -> "$minutes ${if (minutes == 1) "minute" else "minutes"}"
}
