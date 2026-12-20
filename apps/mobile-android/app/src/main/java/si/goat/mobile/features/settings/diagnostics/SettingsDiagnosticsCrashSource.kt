package si.goat.mobile.features.settings.diagnostics

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Context
import android.os.Build
import androidx.annotation.RequiresApi
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.text.DateFormat
import java.util.Date
import java.util.Locale
import si.goat.mobile.features.settings.pages.info

/** RN keeps seven days of crash logs (SettingsDiagnosticsRouteScreen.tsx:31-32, expo-updates retention). */
internal const val CRASH_LOG_WINDOW_MILLIS: Long = 7L * 24 * 60 * 60 * 1000

/** One exit the system recorded for this app, in the fields the crash log needs. */
internal data class SettingsExitRecord(
    val timestampMillis: Long,
    val kind: SettingsExitKind,
    val description: String?,
)

internal enum class SettingsExitKind(val label: String) {
    CRASH("App crashed"),
    NATIVE_CRASH("Native crash"),
    NOT_RESPONDING("App not responding"),
}

/**
 * The crash log of this app on Android: the exits the system recorded as crashes, native crashes or ANRs in the
 * last seven days, newest first (ActivityManager.getHistoricalProcessExitReasons, API 30). It plays the part of
 * RN's expo-updates log plus fatal error file, so launch crashes are always kept. Before API 30 the history
 * cannot be read and the page shows "Crash log unavailable".
 */
class AndroidExitInfoCrashLogSource(private val context: Context) : SettingsCrashLogSource {
    override suspend fun load(nowMillis: Long): SettingsCrashLogSnapshot = withContext(Dispatchers.IO) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return@withContext UNREADABLE
        val exits = readExits() ?: return@withContext UNREADABLE
        settingsCrashLogOf(exits, nowMillis)
    }

    @RequiresApi(Build.VERSION_CODES.R)
    private fun readExits(): List<SettingsExitRecord>? {
        val manager = context.getSystemService(ActivityManager::class.java) ?: return null
        val infos = runCatching { manager.getHistoricalProcessExitReasons(context.packageName, 0, 0) }.getOrNull()
            ?: return null
        return infos.mapNotNull { info ->
            val kind = when (info.reason) {
                ApplicationExitInfo.REASON_CRASH -> SettingsExitKind.CRASH
                ApplicationExitInfo.REASON_CRASH_NATIVE -> SettingsExitKind.NATIVE_CRASH
                ApplicationExitInfo.REASON_ANR -> SettingsExitKind.NOT_RESPONDING
                else -> null
            } ?: return@mapNotNull null
            SettingsExitRecord(info.timestamp, kind, info.description)
        }
    }

    private companion object {
        val UNREADABLE = SettingsCrashLogSnapshot(startupLog = SettingsStartupCrashLogStatus.KEPT, recordedLog = false)
    }
}

/** The crash log for [exits]: inside the seven-day window, newest first. */
internal fun settingsCrashLogOf(
    exits: List<SettingsExitRecord>,
    nowMillis: Long,
    locale: Locale = Locale.getDefault(),
): SettingsCrashLogSnapshot {
    val formatter = DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT, locale)
    val records = exits
        .filter { nowMillis - it.timestampMillis in 0..CRASH_LOG_WINDOW_MILLIS }
        .sortedByDescending { it.timestampMillis }
        .map { exit ->
            val description = exit.description?.trim()?.takeIf { it.isNotEmpty() } ?: exit.kind.label
            SettingsCrashRecord(
                timestampMillis = exit.timestampMillis,
                timestampLabel = formatter.format(Date(exit.timestampMillis)),
                description = description,
                detail = if (description == exit.kind.label) description else "${exit.kind.label}: $description",
            )
        }
    return SettingsCrashLogSnapshot(records = records, startupLog = SettingsStartupCrashLogStatus.KEPT, recordedLog = true)
}
