package si.goat.mobile.features.usage

import java.util.Locale
import si.goat.mobile.core.ffi.Wave2DirectRichAndMediaUniFfi

data class RustUsageQueueEnvelope(val schemaVersion: Int, val kind: String, val payloadJson: String)
data class RustUsageResetCountdown(
    val delayMs: Long,
    val isExpired: Boolean,
    val durationLabel: String,
    val quotaResetSuffix: String,
    val evenPaceRemainingPct: Int? = null,
)

/** Provider names, reset times and widget links of the shared core. */
object RustWave2UsageQueueAdapter {
    /** Without the core only the ids themselves are known. */
    fun normalizeProviderKind(raw: String): String? {
        val (nativeAvailable, normalized) = Wave2DirectRichAndMediaUniFfi.usageNormalizeProviderKind(raw)
        return if (nativeAvailable) normalized else raw.trim().lowercase(Locale.US)
    }

    fun calculateResetCountdown(resetsAtEpochMs: Long, nowEpochMs: Long, windowDurationMins: Int? = null): RustUsageResetCountdown? =
        Wave2DirectRichAndMediaUniFfi.usageCalculateResetCountdown(null, resetsAtEpochMs, nowEpochMs, null, windowDurationMins)

    /** Empty for a link the widget may not open, and for every link without the core. */
    fun sanitizeWidgetDeepLink(url: String?): String = url?.let(Wave2DirectRichAndMediaUniFfi::usageSanitizeWidgetDeepLink).orEmpty()
}
