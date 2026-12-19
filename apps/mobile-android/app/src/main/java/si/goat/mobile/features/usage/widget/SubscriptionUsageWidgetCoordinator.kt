package si.goat.mobile.features.usage.widget

import android.content.Context
import android.os.Build
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import java.time.ZoneId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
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
 * App-scope coordinator mounted in [si.goat.mobile.MainActivity] (mirroring RN
 * `widgets/SubscriptionUsageCoordinator.tsx` in `App.tsx`) so the Android home-screen widget
 * publishes immediately on app start/resume, on workspace/theme changes, and every 5 minutes
 * while in the foreground without requiring the user to open `UsageScreen`.
 */
@Composable
fun SubscriptionUsageWidgetCoordinator(
    coreClient: GoatCoreClient,
    preferences: AppPreferences,
    darkTheme: Boolean,
    clock: () -> Long = { System.currentTimeMillis() },
    zoneId: ZoneId = ZoneId.systemDefault(),
) {
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()

    LaunchedEffect(
        coreClient,
        workspace.connectionState,
        workspace.hosts,
        preferences,
        darkTheme,
        lifecycleOwner,
    ) {
        lifecycleOwner.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (isActive) {
                runCatching {
                    publishUsageWidgetFromClient(
                        context = context,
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
