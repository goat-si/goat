package si.goat.mobile.features.usage

import android.app.AlarmManager
import android.appwidget.AppWidgetManager
import android.content.Context
import android.content.Intent
import android.content.res.Configuration
import android.os.Looper
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import androidx.test.core.app.ApplicationProvider
import java.time.Instant
import java.time.ZoneId
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.DemoLaunch
import si.goat.mobile.MainActivity
import si.goat.mobile.R
import si.goat.mobile.core.AppPreferences
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.UnboundGoatCoreClient
import si.goat.mobile.core.UsageEnvironmentSummary
import si.goat.mobile.core.UsageLimitAccount
import si.goat.mobile.core.UsageLimitGroup
import si.goat.mobile.core.UsageLimitOriginKind
import si.goat.mobile.core.UsageLimitWindow
import si.goat.mobile.core.UsageLimitWindowKind
import si.goat.mobile.core.UsageProviderKind
import si.goat.mobile.core.UsageSnapshotData
import si.goat.mobile.core.UsageWindowRequest
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetPalette
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetProvider
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetSnapshot
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetStore
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetTheme
import si.goat.mobile.features.usage.widget.buildWidgetSnapshot
import si.goat.mobile.features.usage.widget.buildWidgetTheme
import si.goat.mobile.features.usage.widget.parseWidgetHexColor
import si.goat.mobile.features.usage.widget.publishUsageWidgetFromClient

/**
 * Pass-5 N6-104 verification: app-scope widget publishing (without opening UsageScreen),
 * unpaired snapshot publication, and active theme palette / Material You colors in snapshots
 * and RemoteViews.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SubscriptionUsageWidgetCoordinatorAndThemeTest {

    private lateinit var context: Context
    private val utc: ZoneId = ZoneId.of("UTC")
    private val nowMs: Long = Instant.parse("2026-12-19T12:00:00Z").toEpochMilli()

    @Before
    fun setUp() {
        Dispatchers.resetMain()
        context = ApplicationProvider.getApplicationContext()
        SubscriptionUsageWidgetStore.clear(context)
    }

    @After
    fun tearDown() {
        SubscriptionUsageWidgetStore.clear(context)
    }

    @Test
    fun widgetThemeSnapshotJsonRoundTripsAndRespectsModeOverride() {
        val theme = SubscriptionUsageWidgetTheme(
            mode = "dark",
            light = SubscriptionUsageWidgetPalette(
                background = "#ECF2EE",
                foreground = "#15171B",
                secondary = "#363E49",
                accent = "#126847",
                track = "#C9D0CE",
                danger = "#B51D2B",
            ),
            dark = SubscriptionUsageWidgetPalette(
                background = "#222924",
                foreground = "#F1F2F5",
                secondary = "#BCC2CF",
                accent = "#80D6A1",
                track = "#434A45",
                danger = "#FF7B86",
            ),
        )
        val snapshot = SubscriptionUsageWidgetSnapshot(
            url = "goat2-native://settings/usage?tab=limits",
            checkedAt = nowMs,
            providers = emptyList(),
            theme = theme,
        )
        val decoded = SubscriptionUsageWidgetSnapshot.fromJson(snapshot.toJson())
        assertEquals(snapshot, decoded)
        assertEquals(theme.dark, theme.resolvePalette(systemDarkTheme = false))
        assertEquals(theme.dark, theme.resolvePalette(systemDarkTheme = true))

        val systemTheme = theme.copy(mode = "system")
        assertEquals(theme.light, systemTheme.resolvePalette(systemDarkTheme = false))
        assertEquals(theme.dark, systemTheme.resolvePalette(systemDarkTheme = true))
    }

    @Test
    fun buildWidgetThemeMapsCuratedPalettesPerAppearanceAndAppliesToRemoteViews() {
        val prefs = AppPreferences(
            themeMode = AppThemeMode.SYSTEM,
            lightThemeId = "grove",
            darkThemeId = "ember",
        )
        val widgetTheme = buildWidgetTheme(prefs, context, sdkInt = 34)
        assertEquals("system", widgetTheme.mode)
        assertEquals("#FCFEFD", widgetTheme.light.background)
        assertEquals("#126847", widgetTheme.light.accent)
        assertEquals("#2B2521", widgetTheme.dark.background)
        assertNotEquals(widgetTheme.light.background, widgetTheme.dark.background)

        val env = UsageEnvironmentSummary(
            environmentId = "env-1",
            label = "Studio",
            connected = true,
            limitGroups = listOf(
                UsageLimitGroup(
                    id = "group-codex",
                    provider = UsageProviderKind.CODEX,
                    origin = UsageLimitOriginKind.LOGIN,
                    title = "Codex",
                    accounts = listOf(
                        UsageLimitAccount(
                            key = "codex-1",
                            accountId = "codex-1",
                            environmentId = "env-1",
                            provider = UsageProviderKind.CODEX,
                            displayName = "Alex",
                            observedAtEpochMs = nowMs,
                            windows = listOf(
                                UsageLimitWindow("s1", "5-hour", UsageLimitWindowKind.SESSION, 35.0, nowMs + 600_000L),
                            ),
                        ),
                    ),
                ),
            ),
            configuredWidgetProviders = setOf(UsageProviderKind.CODEX),
        )
        val themedSnapshot = buildWidgetSnapshot(
            environments = listOf(env),
            nowEpochMs = nowMs,
            deepLinkUrl = SubscriptionUsageWidgetProvider.defaultWidgetDeepLinkUrl(),
            zoneId = utc,
            theme = widgetTheme.copy(mode = "dark"),
        )

        val lightConfig = Configuration(context.resources.configuration).apply {
            uiMode = (uiMode and Configuration.UI_MODE_NIGHT_MASK.inv()) or Configuration.UI_MODE_NIGHT_NO
        }
        val lightContext = context.createConfigurationContext(lightConfig)
        val inflated = SubscriptionUsageWidgetProvider.buildRemoteViews(
            context = lightContext,
            snapshot = themedSnapshot,
            widthDp = 280,
            heightDp = 180,
            nowEpochMs = nowMs,
            zoneId = utc,
        ).apply(lightContext, FrameLayout(lightContext))

        // Theme mode "dark" overrides light system appearance and applies dark Ember ink & surface.
        val expectedDarkSurface = parseWidgetHexColor(widgetTheme.dark.background)!!
        val expectedDarkFg = parseWidgetHexColor(widgetTheme.dark.foreground)!!
        val expectedDarkMuted = parseWidgetHexColor(widgetTheme.dark.secondary)!!
        val expectedDarkAccent = parseWidgetHexColor(widgetTheme.dark.accent)!!

        val root = inflated.findViewById<LinearLayout>(R.id.widget_root)
        assertEquals(expectedDarkSurface, root.backgroundTintList?.defaultColor)

        val row = inflated.findViewById<LinearLayout>(R.id.widget_rows_container).getChildAt(0)
        assertEquals(expectedDarkFg, row.findViewById<TextView>(R.id.widget_row_header).currentTextColor)
        assertEquals(expectedDarkMuted, row.findViewById<TextView>(R.id.widget_row_reset).currentTextColor)
        assertEquals(expectedDarkMuted, inflated.findViewById<TextView>(R.id.widget_footer).currentTextColor)
        assertEquals(
            expectedDarkAccent,
            row.findViewById<ProgressBar>(R.id.widget_row_progress_normal).progressTintList?.defaultColor,
        )
    }

    @Test
    fun appScopePublisherPublishesConnectedPreviewAndUnpairedSnapshotsWithoutUsageScreen() = runTest {
        val prefs = AppPreferences(themeMode = AppThemeMode.LIGHT, lightThemeId = "ocean", darkThemeId = "iris")

        // 1. Connected client publishes populated provider snapshot + theme immediately from app scope.
        val previewClient = PreviewGoatCoreClient()
        val published = publishUsageWidgetFromClient(
            context = context,
            coreClient = previewClient,
            preferences = prefs,
            nowEpochMs = 1_797_645_300_000L,
            zoneId = utc,
            sdkInt = 34,
        )
        assertNotNull(published.providers)
        assertTrue(published.providers!!.isNotEmpty())
        assertEquals("light", published.theme?.mode)
        assertEquals(SubscriptionUsageWidgetProvider.defaultWidgetDeepLinkUrl(), published.url)
        assertEquals(published, SubscriptionUsageWidgetStore.loadSnapshot(context))

        // 2. Unbound/unpaired client publishes explicit unpaired snapshot (clearing stale providers) + theme.
        val unboundPublished = publishUsageWidgetFromClient(
            context = context,
            coreClient = UnboundGoatCoreClient(),
            preferences = prefs,
            nowEpochMs = nowMs,
            zoneId = utc,
            sdkInt = 34,
        )
        assertNull(unboundPublished.providers)
        assertEquals("light", unboundPublished.theme?.mode)
        assertEquals(SubscriptionUsageWidgetProvider.defaultWidgetDeepLinkUrl(), unboundPublished.url)
        assertEquals(unboundPublished, SubscriptionUsageWidgetStore.loadSnapshot(context))
    }

    @Test
    fun transientFailureAndExceptionsPreserveCachedSnapshotAndExpiryAlarm() = runTest {
        val prefs = AppPreferences(themeMode = AppThemeMode.SYSTEM, lightThemeId = "grove", darkThemeId = "grove")
        Shadows.shadowOf(AppWidgetManager.getInstance(context)).createWidget(
            SubscriptionUsageWidgetProvider::class.java,
            R.layout.widget_subscription_usage,
        )
        val previewPublished = publishUsageWidgetFromClient(
            context = context,
            coreClient = PreviewGoatCoreClient(),
            preferences = prefs,
            nowEpochMs = 1_797_645_300_000L,
            zoneId = utc,
            sdkInt = 34,
        )
        val alarmManager = context.getSystemService(Context.ALARM_SERVICE) as AlarmManager
        val initialAlarm = Shadows.shadowOf(alarmManager).peekNextScheduledAlarm()
        assertNotNull(previewPublished.providers)
        assertNotNull(initialAlarm)

        val transientFailureClient = object : GoatCoreClient by PreviewGoatCoreClient() {
            override suspend fun loadUsageSummary(
                window: UsageWindowRequest,
                environmentIds: Set<String>?,
                refresh: Boolean,
            ): CoreValueResult<UsageSnapshotData> =
                CoreValueResult.Failure("Temporary relay timeout", isUnavailable = false)
        }
        val afterFailure = publishUsageWidgetFromClient(
            context = context,
            coreClient = transientFailureClient,
            preferences = prefs,
            nowEpochMs = 1_797_645_360_000L,
            zoneId = utc,
            sdkInt = 34,
        )
        assertEquals(previewPublished.providers, afterFailure.providers)
        assertEquals(previewPublished.checkedAt, afterFailure.checkedAt)
        assertEquals(previewPublished.providers, SubscriptionUsageWidgetStore.loadSnapshot(context)?.providers)
        assertNotNull("Transient failure must not cancel expiry alarm", Shadows.shadowOf(alarmManager).peekNextScheduledAlarm())

        val throwingClient = object : GoatCoreClient by PreviewGoatCoreClient() {
            override suspend fun loadUsageSummary(
                window: UsageWindowRequest,
                environmentIds: Set<String>?,
                refresh: Boolean,
            ): CoreValueResult<UsageSnapshotData> = error("socket reset")
        }
        val afterThrow = publishUsageWidgetFromClient(
            context = context,
            coreClient = throwingClient,
            preferences = prefs,
            nowEpochMs = 1_797_645_420_000L,
            zoneId = utc,
            sdkInt = 34,
        )
        assertEquals(previewPublished.providers, afterThrow.providers)
        assertNotNull("Unexpected throw must not cancel expiry alarm", Shadows.shadowOf(alarmManager).peekNextScheduledAlarm())
    }

    @Test
    @Config(sdk = [30])
    fun preApi31KeepsSystemMatchedXmlInksWhenThemeModeOverridesAppearance() {
        val darkOverrideTheme = SubscriptionUsageWidgetTheme(
            mode = "dark",
            light = SubscriptionUsageWidgetPalette("#FCFEFD", "#15171B", "#363E49", "#126847", "#D8DCE3", "#B51D2B"),
            dark = SubscriptionUsageWidgetPalette("#222924", "#F1F2F5", "#BCC2CF", "#80D6A1", "#434A45", "#FF7B86"),
        )
        val env = UsageEnvironmentSummary(
            environmentId = "env-1",
            label = "Studio",
            connected = true,
            limitGroups = listOf(
                UsageLimitGroup(
                    id = "group-codex",
                    provider = UsageProviderKind.CODEX,
                    origin = UsageLimitOriginKind.LOGIN,
                    title = "Codex",
                    accounts = listOf(
                        UsageLimitAccount(
                            key = "codex-1",
                            accountId = "codex-1",
                            environmentId = "env-1",
                            provider = UsageProviderKind.CODEX,
                            displayName = "Alex",
                            observedAtEpochMs = nowMs,
                            windows = listOf(
                                UsageLimitWindow("s1", "5-hour", UsageLimitWindowKind.SESSION, 35.0, nowMs + 600_000L),
                            ),
                        ),
                    ),
                ),
            ),
            configuredWidgetProviders = setOf(UsageProviderKind.CODEX),
        )
        val snapshot = buildWidgetSnapshot(
            environments = listOf(env),
            nowEpochMs = nowMs,
            deepLinkUrl = SubscriptionUsageWidgetProvider.defaultWidgetDeepLinkUrl(),
            zoneId = utc,
            theme = darkOverrideTheme,
        )
        val lightConfig = Configuration(context.resources.configuration).apply {
            uiMode = (uiMode and Configuration.UI_MODE_NIGHT_MASK.inv()) or Configuration.UI_MODE_NIGHT_NO
        }
        val lightContext = context.createConfigurationContext(lightConfig)
        val inflated = SubscriptionUsageWidgetProvider.buildRemoteViews(
            context = lightContext,
            snapshot = snapshot,
            widthDp = 280,
            heightDp = 180,
            nowEpochMs = nowMs,
            zoneId = utc,
        ).apply(lightContext, FrameLayout(lightContext))

        // On API 30, widget_root keeps light XML surface -> text must keep light XML ink (not white #F1F2F5).
        val row = inflated.findViewById<LinearLayout>(R.id.widget_rows_container).getChildAt(0)
        assertEquals(
            lightContext.getColor(R.color.widget_ink_primary),
            row.findViewById<TextView>(R.id.widget_row_header).currentTextColor,
        )
        assertEquals(
            lightContext.getColor(R.color.widget_ink_muted),
            inflated.findViewById<TextView>(R.id.widget_footer).currentTextColor,
        )
    }

    @Test
    fun mainActivityPublishesWidgetSnapshotOnLaunchWithoutOpeningUsageScreen() {
        assertNull(SubscriptionUsageWidgetStore.loadSnapshot(context))
        val intent = Intent(context, MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        try {
            shadowOf(Looper.getMainLooper()).idle()

            val published = SubscriptionUsageWidgetStore.loadSnapshot(context)
            assertNotNull("MainActivity must publish a widget snapshot without opening UsageScreen", published)
            assertNotNull(published?.theme)
            assertEquals(SubscriptionUsageWidgetProvider.defaultWidgetDeepLinkUrl(), published?.url)
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idle()
        }
    }
}
