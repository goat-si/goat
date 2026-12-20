package si.goat.mobile.features.usage.widget

import android.content.Context
import android.os.Build
import androidx.activity.ComponentActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import java.time.ZoneId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.core.AppPreferences
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.UsageRange
import si.goat.mobile.features.usage.usageRangeWindow

/** Foreground refresh cadence mirroring RN `widgets/useSubscriptionUsage.ts` (5 minutes). */
const val WIDGET_REFRESH_INTERVAL_MS: Long = 5L * 60_000L

/**
 * Executes widget SharedPreferences, AppWidgetManager, and AlarmManager IPC off the main thread
 * on Android devices while remaining synchronous under Robolectric's single-looper idle tests.
 */
internal fun defaultWidgetPublishDispatcher(
    fingerprint: String = Build.FINGERPRINT,
): CoroutineDispatcher =
    if (fingerprint.equals("robolectric", ignoreCase = true)) {
        Dispatchers.Main.immediate
    } else {
        Dispatchers.IO
    }

/**
 * Queries [coreClient] for current subscription limits, attaches the resolved [AppPreferences]
 * widget theme, and publishes the resulting snapshot to [SubscriptionUsageWidgetStore].
 *
 * Runs disk/Binder widget I/O on [ioDispatcher] so Frame 0 and UI frames never stall on
 * `SharedPreferences`, `AppWidgetManager`, or `AlarmManager`.
 *
 * Transient failures (`isUnavailable == false`) and unexpected runtime errors preserve any
 * cached snapshot and its scheduled expiry alarms instead of overwriting with the unpaired state.
 */
suspend fun publishUsageWidgetFromClient(
    context: Context,
    coreClient: GoatCoreClient,
    preferences: AppPreferences,
    nowEpochMs: Long = System.currentTimeMillis(),
    zoneId: ZoneId = ZoneId.systemDefault(),
    sdkInt: Int = Build.VERSION.SDK_INT,
    ioDispatcher: CoroutineDispatcher = defaultWidgetPublishDispatcher(),
): SubscriptionUsageWidgetSnapshot = withContext(ioDispatcher) {
    val deepLinkUrl = SubscriptionUsageWidgetProvider.defaultWidgetDeepLinkUrl()
    val theme = buildWidgetTheme(preferences = preferences, context = context, sdkInt = sdkInt)
    val window = usageRangeWindow(UsageRange.DAYS_7, nowEpochMs, zoneId)
    val cached = SubscriptionUsageWidgetStore.loadSnapshot(context)

    val nextSnapshot: SubscriptionUsageWidgetSnapshot? = try {
        when (val result = coreClient.loadUsageSummary(window = window, environmentIds = null, refresh = false)) {
            is CoreValueResult.Success -> buildWidgetSnapshot(
                environments = result.value.environments,
                nowEpochMs = nowEpochMs,
                deepLinkUrl = deepLinkUrl,
                zoneId = zoneId,
                theme = theme,
            )
            is CoreValueResult.Failure -> {
                if (result.isUnavailable) {
                    SubscriptionUsageWidgetSnapshot.unpaired(deepLinkUrl = deepLinkUrl, theme = theme)
                } else {
                    null
                }
            }
        }
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Throwable) {
        null
    }

    if (nextSnapshot != null) {
        SubscriptionUsageWidgetStore.publishSnapshot(
            context = context,
            snapshot = nextSnapshot,
            nowEpochMs = nowEpochMs,
        )
        return@withContext nextSnapshot
    }

    // Transient failure: keep cached providers/checkedAt/expiry alarms intact, updating only theme if changed.
    if (cached != null) {
        val themedCached = if (cached.theme == theme) cached else cached.copy(theme = theme)
        if (themedCached != cached) {
            SubscriptionUsageWidgetStore.publishSnapshot(
                context = context,
                snapshot = themedCached,
                nowEpochMs = nowEpochMs,
            )
        }
        return@withContext themedCached
    }

    SubscriptionUsageWidgetSnapshot.unpaired(deepLinkUrl = deepLinkUrl, theme = theme)
}

/**
 * Attaches an Activity-lifecycle-scoped coordinator to [activity] (mirroring RN
 * `widgets/SubscriptionUsageCoordinator.tsx` in `App.tsx`) so the Android home-screen widget
 * publishes off the main thread on start/resume, on connectivity or theme preference changes,
 * and every 5 minutes while in the foreground without requiring the user to open `UsageScreen`.
 */
fun attachSubscriptionUsageWidgetCoordinator(
    activity: ComponentActivity,
    coreClient: GoatCoreClient,
    clock: () -> Long = { System.currentTimeMillis() },
    zoneId: ZoneId = ZoneId.systemDefault(),
    ioDispatcher: CoroutineDispatcher = defaultWidgetPublishDispatcher(),
): Job = activity.lifecycleScope.launch {
    activity.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
        combine(
            coreClient.workspace
                .map { it.connectionState to it.hosts.map { h -> h.id to h.isOnline } }
                .distinctUntilChanged(),
            coreClient.preferences
                .map {
                    AppPreferences(
                        themeMode = it.themeMode,
                        themeId = it.themeId,
                        lightThemeId = it.lightThemeId,
                        darkThemeId = it.darkThemeId,
                        dynamicColorEnabled = it.dynamicColorEnabled,
                    )
                }
                .distinctUntilChanged(),
        ) { _, preferences -> preferences }
            .collectLatest { preferences ->
                while (isActive) {
                    runCatching {
                        publishUsageWidgetFromClient(
                            context = activity.applicationContext,
                            coreClient = coreClient,
                            preferences = preferences,
                            nowEpochMs = clock(),
                            zoneId = zoneId,
                            ioDispatcher = ioDispatcher,
                        )
                    }.onFailure { error ->
                        if (error is CancellationException) throw error
                    }
                    delay(WIDGET_REFRESH_INTERVAL_MS)
                }
            }
    }
}
