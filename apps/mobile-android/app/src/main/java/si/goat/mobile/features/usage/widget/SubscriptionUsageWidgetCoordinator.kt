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
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.usage.UsageRange
import si.goat.mobile.features.usage.usageRangeWindow

/** Foreground refresh cadence mirroring RN `widgets/useSubscriptionUsage.ts` (5 minutes). */
const val WIDGET_REFRESH_INTERVAL_MS: Long = 5L * 60_000L

/**
 * Coalesces rapid multi-host connect bursts during cold start / reconnect (AND-P0-7) so N hosts
 * coming online sequentially trigger O(1) usage publish instead of an O(N^2) RPC storm.
 */
const val WIDGET_CONNECTIVITY_DEBOUNCE_MS: Long = 400L

/** Minimum spacing between connectivity-driven widget refreshes (theme changes bypass this). */
const val WIDGET_MIN_CONNECTIVITY_INTERVAL_MS: Long = 5_000L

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

    val ws = coreClient.workspace.value
    val isStartupOrConnecting = ws.isLoading || ws.connectionState is CoreConnectionState.Connecting
    val hasPairedHosts = ws.hosts.isNotEmpty()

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
                // AND-P0-7: Never wipe a cached widget snapshot to `unpaired` during cold-start
                // cutover/connecting or when paired hosts exist. Only publish `unpaired` when
                // the client is settled and genuinely has zero paired hosts.
                if (result.isUnavailable && !isStartupOrConnecting && !hasPairedHosts) {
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
    connectivityDebounceMs: Long = WIDGET_CONNECTIVITY_DEBOUNCE_MS,
    minConnectivityIntervalMs: Long = WIDGET_MIN_CONNECTIVITY_INTERVAL_MS,
): Job = activity.lifecycleScope.launch {
    var lastPublishMs = 0L
    var lastPublishedPrefs: AppPreferences? = null
    activity.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
        combine(
            coreClient.workspace
                .map { ws ->
                    Triple(
                        ws.isLoading || ws.connectionState is CoreConnectionState.Connecting,
                        ws.connectionState,
                        ws.hosts.map { h -> h.id to h.isOnline },
                    )
                }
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
        ) { connectivity, preferences -> connectivity to preferences }
            .collectLatest { (connectivity, preferences) ->
                val (isStarting, _, hosts) = connectivity
                val prefsChanged = lastPublishedPrefs != null && lastPublishedPrefs != preferences
                // AND-P0-7: Skip publishing while cold start is still loading/connecting with no online
                // hosts yet so we never wipe a cached snapshot to unpaired before hosts connect.
                if (isStarting && hosts.none { it.second } && !prefsChanged) {
                    return@collectLatest
                }
                // Leading-edge first publish (zero latency when already connected), followed by
                // debounced + cooldown-bounded coalescing on subsequent host-online bursts so N hosts
                // connecting sequentially trigger O(1) publishes instead of an O(N^2) RPC storm.
                if (!prefsChanged && lastPublishMs > 0L) {
                    val elapsed = (clock() - lastPublishMs).coerceAtLeast(0L)
                    val cooldownWait = if (elapsed < minConnectivityIntervalMs) {
                        minConnectivityIntervalMs - elapsed
                    } else {
                        0L
                    }
                    val waitMs = maxOf(connectivityDebounceMs.coerceAtLeast(0L), cooldownWait)
                    if (waitMs > 0L) delay(waitMs)
                }
                while (isActive) {
                    val now = clock()
                    runCatching {
                        publishUsageWidgetFromClient(
                            context = activity.applicationContext,
                            coreClient = coreClient,
                            preferences = preferences,
                            nowEpochMs = now,
                            zoneId = zoneId,
                            ioDispatcher = ioDispatcher,
                        )
                    }.onSuccess {
                        lastPublishMs = now
                        lastPublishedPrefs = preferences
                    }.onFailure { error ->
                        if (error is CancellationException) throw error
                    }
                    delay(WIDGET_REFRESH_INTERVAL_MS)
                }
            }
    }
}
