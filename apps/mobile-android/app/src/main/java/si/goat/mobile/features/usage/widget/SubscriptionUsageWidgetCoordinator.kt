package si.goat.mobile.features.usage.widget

import android.content.Context
import android.os.Build
import androidx.activity.ComponentActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import java.time.ZoneId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import si.goat.mobile.core.AppPreferences
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.UsageRange
import si.goat.mobile.features.usage.usageRangeWindow

/** Foreground refresh cadence mirroring RN `widgets/useSubscriptionUsage.ts` (5 minutes). */
const val WIDGET_REFRESH_INTERVAL_MS: Long = 5L * 60_000L

/**
 * Queries [coreClient] for current subscription limits, attaches the resolved [AppPreferences]
 * widget theme, and publishes the resulting snapshot (including the unpaired state when no
 * environments are connected or the client is unattached) to [SubscriptionUsageWidgetStore].
 */
suspend fun publishUsageWidgetFromClient(
    context: Context,
    coreClient: GoatCoreClient,
    preferences: AppPreferences,
    nowEpochMs: Long = System.currentTimeMillis(),
    zoneId: ZoneId = ZoneId.systemDefault(),
    sdkInt: Int = Build.VERSION.SDK_INT,
): SubscriptionUsageWidgetSnapshot {
    val deepLinkUrl = SubscriptionUsageWidgetProvider.defaultWidgetDeepLinkUrl()
    val theme = buildWidgetTheme(preferences = preferences, context = context, sdkInt = sdkInt)
    val window = usageRangeWindow(UsageRange.DAYS_7, nowEpochMs, zoneId)
    val snapshot = try {
        when (val result = coreClient.loadUsageSummary(window = window, environmentIds = null, refresh = false)) {
            is CoreValueResult.Success -> buildWidgetSnapshot(
                environments = result.value.environments,
                nowEpochMs = nowEpochMs,
                deepLinkUrl = deepLinkUrl,
                zoneId = zoneId,
                theme = theme,
            )
            is CoreValueResult.Failure -> SubscriptionUsageWidgetSnapshot.unpaired(
                deepLinkUrl = deepLinkUrl,
                theme = theme,
            )
        }
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Throwable) {
        SubscriptionUsageWidgetSnapshot.unpaired(
            deepLinkUrl = deepLinkUrl,
            theme = theme,
        )
    }
    SubscriptionUsageWidgetStore.publishSnapshot(
        context = context,
        snapshot = snapshot,
        nowEpochMs = nowEpochMs,
    )
    return snapshot
}

/**
 * Attaches an Activity-lifecycle-scoped coordinator to [activity] (mirroring RN
 * `widgets/SubscriptionUsageCoordinator.tsx` in `App.tsx`) so the Android home-screen widget
 * publishes immediately on start/resume, on workspace or theme preference changes, and every
 * 5 minutes while in the foreground without requiring the user to open `UsageScreen`.
 */
fun attachSubscriptionUsageWidgetCoordinator(
    activity: ComponentActivity,
    coreClient: GoatCoreClient,
    clock: () -> Long = { System.currentTimeMillis() },
    zoneId: ZoneId = ZoneId.systemDefault(),
): Job = activity.lifecycleScope.launch {
    activity.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
        combine(
            coreClient.workspace.map { it.connectionState to it.hosts }.distinctUntilChanged(),
            coreClient.preferences,
        ) { _, preferences -> preferences }
            .collectLatest { preferences ->
                while (isActive) {
                    runCatching {
                        publishUsageWidgetFromClient(
                            context = activity,
                            coreClient = coreClient,
                            preferences = preferences,
                            nowEpochMs = clock(),
                            zoneId = zoneId,
                        )
                    }.onFailure { error ->
                        if (error is CancellationException) throw error
                    }
                    delay(WIDGET_REFRESH_INTERVAL_MS)
                }
            }
    }
}
