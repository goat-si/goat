package si.goat.mobile.features.pullrequests.data

import java.util.Calendar
import java.util.TimeZone

/** ISO timestamps and RN's relativeTime (apps/mobile/src/lib/time.ts:13-30). Works on minSdk 24 without java.time. */
object PullRequestTime {
    private val ISO = Regex("""^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d+))?(Z|[+-]\d{2}:?\d{2})?$""")

    /** Date.parse for the contract's IsoDateTime; null when unreadable. */
    fun epochMillisOrNull(iso: String): Long? {
        val match = ISO.matchEntire(iso.trim()) ?: return null
        val g = match.groupValues
        val calendar = Calendar.getInstance(TimeZone.getTimeZone("UTC")).apply {
            clear()
            set(g[1].toInt(), g[2].toInt() - 1, g[3].toInt(), g[4].toInt(), g[5].toInt(), g[6].toInt())
        }
        val millis = g[7].takeIf { it.isNotEmpty() }?.padEnd(3, '0')?.take(3)?.toInt() ?: 0
        val zone = g[8]
        val offsetMinutes = if (zone.isEmpty() || zone == "Z") {
            0
        } else {
            val digits = zone.drop(1).replace(":", "")
            val minutes = digits.take(2).toInt() * 60 + digits.drop(2).toInt()
            if (zone.startsWith("-")) -minutes else minutes
        }
        return calendar.timeInMillis + millis - offsetMinutes * 60_000L
    }

    /** An unreadable timestamp sorts first. */
    fun epochMillis(iso: String): Long = epochMillisOrNull(iso) ?: 0L

    /** "<1m", "5m", "3h", "2d" (lib/time.ts:13-30). */
    fun relative(iso: String, nowMs: Long = System.currentTimeMillis()): String {
        val timestamp = epochMillisOrNull(iso) ?: return "<1m"
        val seconds = maxOf(0L, (nowMs - timestamp) / 1000)
        if (seconds < 60) return "<1m"
        val minutes = seconds / 60
        if (minutes < 60) return "${minutes}m"
        val hours = minutes / 60
        if (hours < 24) return "${hours}h"
        return "${hours / 24}d"
    }
}
