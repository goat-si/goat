package si.goat.mobile

import android.content.Context
import android.os.Looper
import android.util.TypedValue
import android.view.LayoutInflater
import android.widget.FrameLayout
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.test.core.app.ApplicationProvider
import java.time.ZoneId
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.usage.UsageSnapshotData
import si.goat.mobile.features.usage.UsageWindowRequest
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.usage.widget.DEFAULT_ALLOWED_WIDGET_SCHEMES
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetProvider
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetStore
import si.goat.mobile.features.usage.widget.attachSubscriptionUsageWidgetCoordinator
import si.goat.mobile.features.usage.widget.publishUsageWidgetFromClient
import si.goat.mobile.features.usage.widget.sanitizeWidgetDeepLink

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AndroidTF5EWidgetRobolectricTest {

    private lateinit var context: Context
    private val utc: ZoneId = ZoneId.of("UTC")
    private val nowMs: Long = 1_797_645_300_000L

    @Before
    fun setUp() {
        context = ApplicationProvider.getApplicationContext()
        context.getSharedPreferences("goat_subscription_usage_widget", Context.MODE_PRIVATE).edit().clear().commit()
    }

    private fun workspace(
        connectionState: CoreConnectionState,
        isLoading: Boolean,
        hosts: List<HostConnectionSummary>,
    ): WorkspaceSnapshot = WorkspaceSnapshot(
        connectionState = connectionState,
        activeEnvironmentName = hosts.firstOrNull()?.name,
        accountInitial = "J",
        needsYouCount = 0,
        bots = emptyList(),
        threads = emptyList(),
        inboxItems = emptyList(),
        librarySections = emptyList(),
        hosts = hosts,
        isLoading = isLoading,
    )

    // ---- AND-P0-7: Prevent 231-RPC quadratic storm when 21 hosts connect sequentially ----

    @Test
    fun and_p0_7_coordinatorCoalesces21HostConnectBurstInsteadOfQuadraticStorm() = runTest {
        val preview = PreviewGoatCoreClient()
        val wsFlow = MutableStateFlow(
            workspace(
                connectionState = CoreConnectionState.Connecting("Connecting…"),
                isLoading = true,
                hosts = emptyList(),
            ),
        )
        val publishCount = AtomicInteger(0)
        val totalHostRpcCount = AtomicInteger(0)
        val burstClient = object : GoatCoreClient by preview {
            override val workspace: StateFlow<WorkspaceSnapshot> = wsFlow
            override suspend fun loadUsageSummary(
                window: UsageWindowRequest,
                environmentIds: Set<String>?,
                refresh: Boolean,
            ): CoreValueResult<UsageSnapshotData> {
                publishCount.incrementAndGet()
                val onlineCount = wsFlow.value.hosts.count { it.isOnline }.coerceAtLeast(1)
                totalHostRpcCount.addAndGet(onlineCount)
                return preview.loadUsageSummary(window, environmentIds, refresh)
            }
        }

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val job = attachSubscriptionUsageWidgetCoordinator(
                activity = controller.get(),
                coreClient = burstClient,
                clock = { nowMs },
                zoneId = utc,
                ioDispatcher = StandardTestDispatcher(testScheduler),
                connectivityDebounceMs = 400L,
                minConnectivityIntervalMs = 5_000L,
            )
            shadowOf(Looper.getMainLooper()).idle()
            // Cold-start Connecting state must NOT fire publish yet.
            assertEquals(0, publishCount.get())

            // Simulate 21 hosts coming online one by one during startup burst.
            val hosts = ArrayList<HostConnectionSummary>(21)
            for (i in 1..21) {
                hosts.add(
                    HostConnectionSummary(
                        id = "env-$i",
                        name = "Host $i",
                        routeKind = ConnectionRouteKind.PEN_RELAY,
                        endpointSummary = "wss://relay.example.com",
                        isActive = i == 1,
                        isOnline = true,
                    ),
                )
                wsFlow.value = workspace(
                    connectionState = CoreConnectionState.Connected("env-1", "Host 1", "Pen relay", ConnectionRouteKind.PEN_RELAY),
                    isLoading = false,
                    hosts = hosts.toList(),
                )
                shadowOf(Looper.getMainLooper()).idle()
            }

            // Advance the Robolectric main looper past the debounce/cooldown window (zero wall-clock sleep!).
            shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(5_200L))
            advanceTimeBy(5_500L)
            runCurrent()
            shadowOf(Looper.getMainLooper()).idle()

            assertTrue("Expected coalesced <= 2 publishes for 21-host burst, got ${publishCount.get()}", publishCount.get() in 1..2)
            assertTrue("Expected linear RPC count (<= 22), not 231-RPC quadratic storm, got ${totalHostRpcCount.get()}", totalHostRpcCount.get() <= 22)
            job.cancel()
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idle()
        }
    }

    // ---- AND-P0-7: Prevent cold-start unpaired wipe when cached snapshot exists ----

    @Test
    fun and_p0_7_coldStartConnectingUnavailableDoesNotWipeCachedWidgetSnapshot() = runTest {
        val prefs = AppPreferences()
        val seeded = publishUsageWidgetFromClient(
            context = context,
            coreClient = PreviewGoatCoreClient(),
            preferences = prefs,
            nowEpochMs = nowMs,
            zoneId = utc,
            sdkInt = 34,
        )
        assertNotNull(seeded.providers)

        val coldStartClient = object : GoatCoreClient by PreviewGoatCoreClient() {
            override val workspace: StateFlow<WorkspaceSnapshot> = MutableStateFlow(
                workspace(
                    connectionState = CoreConnectionState.Connecting("Connecting…"),
                    isLoading = true,
                    hosts = emptyList(),
                ),
            )
            override suspend fun loadUsageSummary(
                window: UsageWindowRequest,
                environmentIds: Set<String>?,
                refresh: Boolean,
            ): CoreValueResult<UsageSnapshotData> =
                CoreValueResult.Failure("Cutover still starting", isUnavailable = true)
        }

        val afterColdStart = publishUsageWidgetFromClient(
            context = context,
            coreClient = coldStartClient,
            preferences = prefs,
            nowEpochMs = nowMs + 1_000L,
            zoneId = utc,
            sdkInt = 34,
        )
        assertEquals("Cold-start Connecting must preserve cached providers", seeded.providers, afterColdStart.providers)
        assertEquals(seeded.providers, SubscriptionUsageWidgetStore.loadSnapshot(context)?.providers)
    }

    // ---- S10-08 & AND-P0-7: BuildConfig.APP_SCHEME & preview widget scheme allowlist ----

    @Test
    fun s10_08_widgetUsesBuildConfigAppSchemeAndAllowsPreviewScheme() {
        assertEquals(BuildConfig.APP_SCHEME, SubscriptionUsageWidgetProvider.defaultWidgetAppScheme())
        assertTrue("goat2-native-preview" in DEFAULT_ALLOWED_WIDGET_SCHEMES)
        assertEquals(
            "goat2-native-preview://settings/usage?tab=limits",
            sanitizeWidgetDeepLink("goat2-native-preview://settings/usage?tab=limits"),
        )
    }

    // ---- P0-13: All 5 XML widget TextViews must use >= 12sp typography ----

    @Test
    fun p0_13_allFiveWidgetXmlTextViewsUseAtLeast12spTypography() {
        val inflater = LayoutInflater.from(context)
        val parent = FrameLayout(context)
        val minPx = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 12f, context.resources.displayMetrics)

        val rootView = inflater.inflate(R.layout.widget_subscription_usage, parent, false)
        val footer = rootView.findViewById<TextView>(R.id.widget_footer)

        val msgView = inflater.inflate(R.layout.widget_subscription_usage_message_row, parent, false)
        val msgText = msgView.findViewById<TextView>(R.id.widget_message_text)

        val rowView = inflater.inflate(R.layout.widget_subscription_usage_row, parent, false)
        val rowHeader = rowView.findViewById<TextView>(R.id.widget_row_header)
        val rowAccounts = rowView.findViewById<TextView>(R.id.widget_row_accounts)
        val rowReset = rowView.findViewById<TextView>(R.id.widget_row_reset)

        val allFive = listOf(
            "widget_footer" to footer,
            "widget_message_text" to msgText,
            "widget_row_header" to rowHeader,
            "widget_row_accounts" to rowAccounts,
            "widget_row_reset" to rowReset,
        )
        assertEquals(5, allFive.size)
        for ((name, tv) in allFive) {
            assertNotNull("Missing TextView $name", tv)
            assertTrue("$name textSize (${tv.textSize}px) must be >= 12sp (${minPx}px)", tv.textSize >= minPx - 0.01f)
        }
    }
}
