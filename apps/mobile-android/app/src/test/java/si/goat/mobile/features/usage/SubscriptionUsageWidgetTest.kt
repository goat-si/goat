package si.goat.mobile.features.usage

import android.app.AlarmManager
import android.appwidget.AppWidgetManager
import android.content.Context
import android.content.Intent
import android.view.View
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import si.goat.mobile.MainActivity
import si.goat.mobile.R
import si.goat.mobile.core.UsageEnvironmentSummary
import si.goat.mobile.core.UsageLimitAccount
import si.goat.mobile.core.UsageLimitAccountStatus
import si.goat.mobile.core.UsageLimitGroup
import si.goat.mobile.core.UsageLimitOriginKind
import si.goat.mobile.core.UsageLimitWindow
import si.goat.mobile.core.UsageLimitWindowKind
import si.goat.mobile.core.UsageProviderKind
import si.goat.mobile.features.usage.widget.ACTION_SUBSCRIPTION_USAGE_WIDGET_EXPIRE
import si.goat.mobile.features.usage.widget.LOW_REMAINING_THRESHOLD
import si.goat.mobile.features.usage.widget.SNAPSHOT_MAX_AGE_MS
import si.goat.mobile.features.usage.widget.SubscriptionUsageExpiryReceiver
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetAccount
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetProvider
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetProviderState
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetSnapshot
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetStore
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetWindow
import si.goat.mobile.features.usage.widget.WidgetRenderRow
import si.goat.mobile.features.usage.widget.buildWidgetSnapshot
import si.goat.mobile.features.usage.widget.planWidgetRender
import si.goat.mobile.features.usage.widget.sanitizeWidgetDeepLink
import java.time.Instant
import java.time.ZoneId

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SubscriptionUsageWidgetTest {

    private lateinit var context: Context
    private val utc: ZoneId = ZoneId.of("UTC")
    private val observedMs: Long = Instant.parse("2026-09-05T12:00:00Z").toEpochMilli()
    private val deepLink: String = "goat2-native://settings/usage?tab=limits"

    @Before
    fun setUp() {
        context = ApplicationProvider.getApplicationContext()
        SubscriptionUsageWidgetStore.clear(context)
    }

    @After
    fun tearDown() {
        SubscriptionUsageWidgetStore.clear(context)
    }

    @Test
    fun buildSnapshotFiltersToCodexAndClaudeAndRedactsEmails() {
        val env = envWithAccounts(
            configured = setOf(
                UsageProviderKind.CODEX,
                UsageProviderKind.CLAUDE,
                UsageProviderKind.CURSOR,
                UsageProviderKind.ANTIGRAVITY,
            ),
            accounts = listOf(
                account(
                    key = "codex-1",
                    provider = UsageProviderKind.CODEX,
                    displayName = "private@example.com",
                    email = "private@example.com",
                    observedAt = observedMs,
                    windows = listOf(win("s1", "5 hours", UsageLimitWindowKind.SESSION, 40.0, observedMs + 10 * 60_000L)),
                ),
                account(
                    key = "cursor-1",
                    provider = UsageProviderKind.CURSOR,
                    displayName = "Cursor User",
                    email = "cursor@example.com",
                    observedAt = observedMs - 60_000L,
                    windows = listOf(win("c1", "Overall", UsageLimitWindowKind.OTHER, 50.0, observedMs + 5 * 60_000L)),
                ),
            ),
        )

        val snapshot = buildWidgetSnapshot(listOf(env), observedMs, deepLink, utc)
        assertEquals(observedMs, snapshot.checkedAt)
        assertEquals(deepLink, snapshot.url)
        val providers = snapshot.providers!!
        assertEquals(listOf("Codex", "Claude"), providers.map { it.name })
        assertEquals(60, providers[0].windows.single().remaining)
        assertEquals(observedMs + 10 * 60_000L, providers[0].expiresAt)
        assertEquals("Next reset Sep 5, 12:10 PM", providers[0].windows.single().reset)
        assertEquals("No limits available", providers[1].detail)
        assertTrue(providers[1].windows.isEmpty())
        assertFalse(snapshot.toJson().contains("private@example.com"))
        assertFalse(snapshot.toJson().contains("cursor@example.com"))
    }

    @Test
    fun excludedPausedAndReauthAccountsDoNotAffectFreshnessOrRemaining() {
        val env = envWithAccounts(
            accounts = listOf(
                account("codex-active", UsageProviderKind.CODEX, observedAt = observedMs, windows = listOf(win("s", "5-hour", UsageLimitWindowKind.SESSION, 40.0, null))),
                account("codex-paused", UsageProviderKind.CODEX, status = UsageLimitAccountStatus.PAUSED, observedAt = observedMs - 60 * 60_000L, windows = listOf(win("s", "5-hour", UsageLimitWindowKind.SESSION, 95.0, null))),
                account("codex-routed", UsageProviderKind.CODEX, aggregated = false, observedAt = observedMs - 30 * 60_000L, windows = listOf(win("s", "5-hour", UsageLimitWindowKind.SESSION, 99.0, null))),
            ),
        )

        val snapshot = buildWidgetSnapshot(listOf(env), observedMs, deepLink, utc)
        assertEquals(observedMs, snapshot.checkedAt)
        val codex = snapshot.providers!!.single()
        assertEquals(observedMs + SNAPSHOT_MAX_AGE_MS, codex.expiresAt)
        assertEquals(60, codex.windows.single().remaining)
        assertEquals("Reset time unavailable", codex.windows.single().reset)
    }

    @Test
    fun pooledResetComparesAgainstOwnAccountObservationTime() {
        val resetAt = observedMs + 2 * 60_000L
        val laterObserved = observedMs + 5 * 60_000L
        val farReset = observedMs + 60 * 60_000L

        val upcomingEnv = envWithAccounts(
            accounts = listOf(
                account("acct-0", UsageProviderKind.CODEX, observedAt = observedMs, windows = listOf(win("s", "5h", UsageLimitWindowKind.SESSION, 40.0, resetAt))),
                account("acct-1", UsageProviderKind.CODEX, observedAt = laterObserved, windows = listOf(win("s", "5h", UsageLimitWindowKind.SESSION, 40.0, farReset))),
            ),
        )
        val upcoming = buildWidgetSnapshot(listOf(upcomingEnv), observedMs, deepLink, utc).providers!!.single()
        assertEquals("2 accounts · pooled", upcoming.detail)
        assertEquals(resetAt, upcoming.expiresAt)
        assertEquals("Next reset Sep 5, 12:02 PM", upcoming.windows.single().reset)

        val pastEnv = envWithAccounts(
            accounts = listOf(
                account("acct-0", UsageProviderKind.CODEX, observedAt = observedMs, windows = listOf(win("s", "5h", UsageLimitWindowKind.SESSION, 40.0, farReset))),
                account("acct-1", UsageProviderKind.CODEX, observedAt = laterObserved, windows = listOf(win("s", "5h", UsageLimitWindowKind.SESSION, 40.0, resetAt))),
            ),
        )
        val past = buildWidgetSnapshot(listOf(pastEnv), observedMs, deepLink, utc).providers!!.single()
        assertEquals(observedMs + SNAPSHOT_MAX_AGE_MS, past.expiresAt)
        assertEquals("Reset Sep 5, 12:02 PM", past.windows.single().reset)
    }

    @Test
    fun multiAccountLabelDerivationAndStableSuffixDeduplication() {
        val env = envWithAccounts(
            accounts = listOf(
                account("smol", UsageProviderKind.CLAUDE, "smol", "smol@example.com", observedAt = observedMs, accentHex = "#4c6ef5", windows = listOf(win("five_hour", "5 hours", UsageLimitWindowKind.SESSION, 29.0, observedMs + 20 * 60_000L))),
                account("relay", UsageProviderKind.CLAUDE, "relay@example.com", "relay@example.com", observedAt = observedMs, windows = listOf(win("seven_day", "Weekly", UsageLimitWindowKind.WEEKLY, 40.0, observedMs + 60 * 60_000L))),
                account("rex", UsageProviderKind.CLAUDE, "", "rex@example.com", observedAt = observedMs, windows = listOf(win("five_hour", "5 hours", UsageLimitWindowKind.SESSION, 40.0, observedMs - 10 * 60_000L))),
                account("anon-1", UsageProviderKind.CLAUDE, "", null, observedAt = observedMs, windows = listOf(win("five_hour", "5 hours", UsageLimitWindowKind.SESSION, 50.0, observedMs + 30 * 60_000L))),
                account("anon-2", UsageProviderKind.CLAUDE, "", null, observedAt = observedMs, windows = listOf(win("five_hour", "5 hours", UsageLimitWindowKind.SESSION, 60.0, observedMs + 40 * 60_000L))),
            ),
        )

        val snapshot = buildWidgetSnapshot(listOf(env), observedMs, deepLink, utc)
        val session = snapshot.providers!!.single().windows.first { it.kind == UsageLimitWindowKind.SESSION }
        assertEquals(
            listOf(
                SubscriptionUsageWidgetAccount("RE", null, 60),
                SubscriptionUsageWidgetAccount("smol", "#4c6ef5", 71),
                SubscriptionUsageWidgetAccount("Account2", null, 50),
                SubscriptionUsageWidgetAccount("Account", null, 40),
                SubscriptionUsageWidgetAccount("RE2", null, null),
            ),
            session.accounts,
        )
        assertFalse(snapshot.toJson().contains("example.com"))
    }

    @Test
    fun windowsSortByKindTightestFirstInterleaveAcrossProvidersAndFlagLowRemaining() {
        val env = envWithAccounts(
            accounts = listOf(
                account(
                    key = "codex-1",
                    provider = UsageProviderKind.CODEX,
                    observedAt = observedMs,
                    windows = listOf(
                        win("w-other", "Extra", UsageLimitWindowKind.OTHER, 95.0, null),
                        win("w-week", "Weekly", UsageLimitWindowKind.WEEKLY, 50.0, null),
                        win("w-sess-a", "5h A", UsageLimitWindowKind.SESSION, 20.0, null),
                        win("w-sess-b", "5h B", UsageLimitWindowKind.SESSION, 90.0, null),
                    ),
                ),
                account(
                    key = "claude-1",
                    provider = UsageProviderKind.CLAUDE,
                    observedAt = observedMs,
                    windows = listOf(
                        win("c-week", "Weekly", UsageLimitWindowKind.WEEKLY, 89.0, null),
                        win("c-sess", "5h", UsageLimitWindowKind.SESSION, 92.0, null),
                    ),
                ),
            ),
        )

        val snapshot = buildWidgetSnapshot(listOf(env), observedMs, deepLink, utc)
        val plan = planWidgetRender(snapshot, widthDp = 300, heightDp = 320, nowEpochMs = observedMs, zoneId = utc)
        val rows = plan.rows.map { it as WidgetRenderRow.WindowRow }
        assertEquals(
            listOf(
                "Codex · 5h B · 10% left",
                "Claude · 5h · 8% left",
                "Codex · 5h A · 80% left",
                "Claude · Weekly · 11% left",
                "Codex · Weekly · 50% left",
                "Codex · Extra · 5% left",
            ),
            rows.map { it.headerText },
        )
        assertTrue(rows[0].isLowRemaining)
        assertTrue(rows[1].isLowRemaining)
        assertFalse(rows[2].isLowRemaining)
        assertFalse(rows[3].isLowRemaining)
        assertEquals(10, LOW_REMAINING_THRESHOLD)
    }

    @Test
    fun staleAndBuildTimeExpiredAndUnpairedTransitions() {
        val env = envWithAccounts(
            accounts = listOf(
                account("codex-1", UsageProviderKind.CODEX, observedAt = observedMs, windows = listOf(win("s", "5-hour", UsageLimitWindowKind.SESSION, 32.0, null))),
            ),
        )
        val fresh = buildWidgetSnapshot(listOf(env), observedMs, deepLink, utc)
        val beforeExpiry = planWidgetRender(fresh, nowEpochMs = observedMs + SNAPSHOT_MAX_AGE_MS - 1L, zoneId = utc)
        assertTrue(beforeExpiry.rows.single() is WidgetRenderRow.WindowRow)
        assertEquals("As of Sep 5, 12:00 PM", beforeExpiry.footerText)

        val atExpiry = planWidgetRender(fresh, nowEpochMs = observedMs + SNAPSHOT_MAX_AGE_MS, zoneId = utc)
        assertEquals("Codex · Expired · Open GOAT to refresh", (atExpiry.rows.single() as WidgetRenderRow.MessageRow).text)

        val expiredAtBuild = buildWidgetSnapshot(listOf(env), observedMs + SNAPSHOT_MAX_AGE_MS, deepLink, utc)
        val buildExpiredPlan = planWidgetRender(expiredAtBuild, nowEpochMs = observedMs + SNAPSHOT_MAX_AGE_MS, zoneId = utc)
        assertEquals("Codex · Open GOAT to refresh", (buildExpiredPlan.rows.single() as WidgetRenderRow.MessageRow).text)

        val unpaired = buildWidgetSnapshot(emptyList(), observedMs, "", utc)
        assertNull(unpaired.providers)
        val unpairedPlan = planWidgetRender(unpaired, nowEpochMs = observedMs, zoneId = utc)
        assertEquals(
            listOf("Codex · Open GOAT to connect", "Claude · Open GOAT to connect"),
            unpairedPlan.rows.map { (it as WidgetRenderRow.MessageRow).text },
        )
        assertEquals("Tap to connect in GOAT", unpairedPlan.footerText)
    }

    @Test
    fun adaptiveLayoutSwitchesFullToCompactAndCapsAtNineRowsWithOverflowNote() {
        val twoEnv = envWithAccounts(
            accounts = listOf(
                account(
                    key = "codex-1",
                    provider = UsageProviderKind.CODEX,
                    observedAt = observedMs,
                    windows = listOf(
                        win("s1", "5h", UsageLimitWindowKind.SESSION, 30.0, null),
                        win("w1", "Weekly", UsageLimitWindowKind.WEEKLY, 40.0, null),
                    ),
                ),
            ),
        )
        val fullPlan = planWidgetRender(buildWidgetSnapshot(listOf(twoEnv), observedMs, deepLink, utc), 250, 180, observedMs, utc)
        assertTrue(fullPlan.isFullMode)
        assertEquals(48, fullPlan.rowHeightDp)
        assertTrue((fullPlan.rows[0] as WidgetRenderRow.WindowRow).showResetLine)
        assertNull(fullPlan.overflowText)

        val manyEnv = envWithAccounts(
            accounts = listOf(
                account("codex-many", UsageProviderKind.CODEX, observedAt = observedMs, windows = (0 until 6).map { win("cs-$it", "Codex $it", UsageLimitWindowKind.SESSION, 10.0 * it, null) }),
                account("claude-many", UsageProviderKind.CLAUDE, observedAt = observedMs, windows = (0 until 6).map { win("cl-$it", "Claude $it", UsageLimitWindowKind.SESSION, 10.0 * it, null) }),
            ),
        )
        val tallPlan = planWidgetRender(buildWidgetSnapshot(listOf(manyEnv), observedMs, deepLink, utc), 300, 500, observedMs, utc)
        assertFalse(tallPlan.isFullMode)
        assertEquals(26, tallPlan.rowHeightDp)
        assertEquals(9, tallPlan.rows.size)
        assertEquals(3, tallPlan.hiddenCount)
        assertEquals("3 more in GOAT", tallPlan.overflowText)
        assertEquals(10, tallPlan.totalItemCount)
        assertFalse((tallPlan.rows[0] as WidgetRenderRow.WindowRow).showResetLine)
    }

    @Test
    fun deepLinkSanitizerFailsClosedForUntrustedSchemesRoutesQueriesAndTraversal() {
        val allowed = listOf(
            "goat2://settings/usage",
            "goat2://settings/usage?tab=limits",
            "goat2-dev://settings/usage?tab=limits",
            "goat2-preview://settings/usage?tab=limits",
            "goat2-native://settings/usage?tab=limits",
            "goat2-native-dev://settings/usage?tab=limits",
            "goat2:///settings/usage",
        )
        for (url in allowed) assertEquals(url, sanitizeWidgetDeepLink(url))

        val rejected = listOf(
            null, "", "   ", " goat2://settings/usage?tab=limits", "goat2://settings/usage?tab=limits\n",
            "intent://scan/#Intent;end", "https://evil.example/settings/usage", "javascript:alert(1)",
            "goat2://pair?pen=AbCdEf", "goat2://threads/env-1/t-1", "goat2://settings/usage?tab=usage",
            "goat2://settings/usage?tab=limits&next=https://evil.example", "goat2://settings/usage/../pair",
            "goat2://settings/%2e%2e/pair", "goat2://user:pass@settings/usage?tab=limits",
            "goat2://settings/usage#frag", "unknown://settings/usage?tab=limits",
        )
        for (url in rejected) assertEquals("Expected rejected: $url", "", sanitizeWidgetDeepLink(url))
    }

    @Test
    fun dependencyFreeJsonRoundTripPreservesSnapshotAndHandlesMalformedInput() {
        val original = SubscriptionUsageWidgetSnapshot(
            url = deepLink,
            checkedAt = observedMs,
            providers = listOf(
                SubscriptionUsageWidgetProviderState(
                    name = "Codex",
                    detail = "2 accounts · pooled",
                    expiresAt = observedMs + SNAPSHOT_MAX_AGE_MS,
                    totalWindows = 4,
                    windows = listOf(
                        SubscriptionUsageWidgetWindow(
                            kind = UsageLimitWindowKind.SESSION,
                            label = "5-hour \"quoted\" \\ bar",
                            remaining = 9,
                            reset = "Next reset Sep 5, 12:10 PM",
                            accounts = listOf(
                                SubscriptionUsageWidgetAccount("smol", "#115EA6", 9),
                                SubscriptionUsageWidgetAccount("RE", null, null),
                            ),
                        ),
                    ),
                ),
            ),
        )
        assertEquals(original, SubscriptionUsageWidgetSnapshot.fromJson(original.toJson()))
        val unpaired = SubscriptionUsageWidgetSnapshot.unpaired()
        assertEquals(unpaired, SubscriptionUsageWidgetSnapshot.fromJson(unpaired.toJson()))
        assertNull(SubscriptionUsageWidgetSnapshot.fromJson(""))
        assertNull(SubscriptionUsageWidgetSnapshot.fromJson("{not-json"))
        assertNull(SubscriptionUsageWidgetSnapshot.fromJson("[]"))
    }

    @Test
    fun robolectricRemoteViewsRendersLiveDangerUnpairedStaleAndColdStartIntent() {
        val env = envWithAccounts(
            accounts = listOf(
                account("codex-1", UsageProviderKind.CODEX, observedAt = observedMs, windows = listOf(win("s1", "5-hour", UsageLimitWindowKind.SESSION, 32.0, observedMs + 10 * 60_000L))),
                account("claude-1", UsageProviderKind.CLAUDE, observedAt = observedMs, windows = listOf(win("s2", "5-hour", UsageLimitWindowKind.SESSION, 92.0, observedMs + 12 * 60_000L))),
            ),
        )
        val snapshot = buildWidgetSnapshot(listOf(env), observedMs, deepLink, utc)

        val inflated = SubscriptionUsageWidgetProvider.buildRemoteViews(
            context, snapshot, 250, 180, observedMs, utc, appWidgetId = 7,
        ).apply(context, FrameLayout(context))
        val container = inflated.findViewById<LinearLayout>(R.id.widget_rows_container)
        assertEquals(2, container.childCount)
        assertEquals("As of Sep 5, 12:00 PM", inflated.findViewById<TextView>(R.id.widget_footer).text.toString())

        val codexRow = container.getChildAt(0)
        assertEquals("Codex · 5-hour · 68% left", codexRow.findViewById<TextView>(R.id.widget_row_header).text.toString())
        assertEquals(View.VISIBLE, codexRow.findViewById<ProgressBar>(R.id.widget_row_progress_normal).visibility)
        assertEquals(68, codexRow.findViewById<ProgressBar>(R.id.widget_row_progress_normal).progress)
        assertEquals(View.GONE, codexRow.findViewById<ProgressBar>(R.id.widget_row_progress_danger).visibility)
        assertEquals(View.VISIBLE, codexRow.findViewById<TextView>(R.id.widget_row_reset).visibility)

        val claudeRow = container.getChildAt(1)
        assertEquals("Claude · 5-hour · 8% left", claudeRow.findViewById<TextView>(R.id.widget_row_header).text.toString())
        assertEquals(View.GONE, claudeRow.findViewById<ProgressBar>(R.id.widget_row_progress_normal).visibility)
        assertEquals(View.VISIBLE, claudeRow.findViewById<ProgressBar>(R.id.widget_row_progress_danger).visibility)
        assertEquals(8, claudeRow.findViewById<ProgressBar>(R.id.widget_row_progress_danger).progress)

        val staleInflated = SubscriptionUsageWidgetProvider.buildRemoteViews(
            context, snapshot, nowEpochMs = observedMs + SNAPSHOT_MAX_AGE_MS, zoneId = utc,
        ).apply(context, FrameLayout(context))
        assertEquals(
            "Codex · Expired · Open GOAT to refresh",
            staleInflated.findViewById<LinearLayout>(R.id.widget_rows_container)
                .getChildAt(0).findViewById<TextView>(R.id.widget_message_text).text.toString(),
        )

        val unpairedInflated = SubscriptionUsageWidgetProvider.buildRemoteViews(
            context, SubscriptionUsageWidgetSnapshot.unpaired(), nowEpochMs = observedMs, zoneId = utc,
        ).apply(context, FrameLayout(context))
        val unpairedRows = unpairedInflated.findViewById<LinearLayout>(R.id.widget_rows_container)
        assertEquals(2, unpairedRows.childCount)
        assertEquals("Codex · Open GOAT to connect", unpairedRows.getChildAt(0).findViewById<TextView>(R.id.widget_message_text).text.toString())
        assertEquals("Tap to connect in GOAT", unpairedInflated.findViewById<TextView>(R.id.widget_footer).text.toString())

        assertEquals("goat2", SubscriptionUsageWidgetProvider.defaultWidgetAppScheme("production"))
        assertEquals("goat2-native-dev", SubscriptionUsageWidgetProvider.defaultWidgetAppScheme("dev"))
        assertEquals("goat2-native", SubscriptionUsageWidgetProvider.defaultWidgetAppScheme("preview"))

        val viewIntent = SubscriptionUsageWidgetProvider.buildLaunchIntent(context, deepLink)
        assertEquals(Intent.ACTION_VIEW, viewIntent.action)
        assertEquals(deepLink, viewIntent.dataString)
        assertEquals(MainActivity::class.java.name, viewIntent.component?.className)

        val fallbackIntent = SubscriptionUsageWidgetProvider.buildLaunchIntent(context, "https://evil.example")
        assertEquals(Intent.ACTION_MAIN, fallbackIntent.action)
        assertNull(fallbackIntent.data)
        assertEquals(MainActivity::class.java.name, fallbackIntent.component?.className)
    }

    @Test
    fun storeSchedulesAlarmOnlyWithInstalledWidgetsAndExpiryReceiverReschedulesNext() {
        val env = envWithAccounts(
            accounts = listOf(
                account("codex-1", UsageProviderKind.CODEX, observedAt = observedMs, windows = listOf(win("s1", "5h", UsageLimitWindowKind.SESSION, 30.0, observedMs + 5 * 60_000L))),
                account("claude-1", UsageProviderKind.CLAUDE, observedAt = observedMs, windows = listOf(win("s2", "5h", UsageLimitWindowKind.SESSION, 40.0, observedMs + 10 * 60_000L))),
            ),
        )
        val snapshot = buildWidgetSnapshot(listOf(env), observedMs, deepLink, utc)
        val shadowAlarm = Shadows.shadowOf(context.getSystemService(Context.ALARM_SERVICE) as AlarmManager)

        SubscriptionUsageWidgetStore.publishSnapshot(context, snapshot, nowEpochMs = observedMs)
        assertEquals(snapshot, SubscriptionUsageWidgetStore.loadSnapshot(context))
        assertNull(shadowAlarm.peekNextScheduledAlarm())

        Shadows.shadowOf(AppWidgetManager.getInstance(context)).createWidget(
            SubscriptionUsageWidgetProvider::class.java,
            R.layout.widget_subscription_usage,
        )
        assertTrue(SubscriptionUsageWidgetStore.hasInstalledWidgets(context))

        SubscriptionUsageWidgetStore.publishSnapshot(context, snapshot, nowEpochMs = observedMs)
        val firstAlarm = shadowAlarm.peekNextScheduledAlarm()
        assertNotNull(firstAlarm)
        assertEquals(AlarmManager.RTC, firstAlarm!!.type)
        assertEquals(observedMs + 5 * 60_000L, firstAlarm.triggerAtTime)

        val next = SubscriptionUsageExpiryReceiver().handleEvent(
            context, ACTION_SUBSCRIPTION_USAGE_WIDGET_EXPIRE, observedMs + 5 * 60_000L,
        )
        assertEquals(observedMs + 10 * 60_000L, next)
        assertEquals(observedMs + 10 * 60_000L, shadowAlarm.peekNextScheduledAlarm()?.triggerAtTime)

        assertNull(SubscriptionUsageExpiryReceiver().handleEvent(context, Intent.ACTION_BOOT_COMPLETED, observedMs + 10 * 60_000L))
        assertNull(shadowAlarm.peekNextScheduledAlarm())
    }

    @Test
    fun spentWeeklyWindowMarksSessionWindowFullyUsed() {
        val env = envWithAccounts(
            configured = setOf(UsageProviderKind.CODEX),
            accounts = listOf(
                account(
                    key = "codex-weekly-spent",
                    provider = UsageProviderKind.CODEX,
                    observedAt = observedMs,
                    windows = listOf(
                        win("s1", "5-hour", UsageLimitWindowKind.SESSION, 20.0, observedMs + 3_600_000L),
                        win("w1", "Weekly", UsageLimitWindowKind.WEEKLY, 100.0, observedMs + 86_400_000L),
                    ),
                ),
            ),
        )
        val snap = buildWidgetSnapshot(listOf(env), nowEpochMs = observedMs + 60_000L, deepLinkUrl = "", zoneId = utc)
        val codex = snap.providers!!.single()
        val session = codex.windows.first { it.kind == UsageLimitWindowKind.SESSION }
        val weekly = codex.windows.first { it.kind == UsageLimitWindowKind.WEEKLY }
        assertEquals(0, session.remaining)
        assertEquals(0, weekly.remaining)
    }

    private fun envWithAccounts(
        configured: Set<UsageProviderKind> = emptySet(),
        accounts: List<UsageLimitAccount>,
    ): UsageEnvironmentSummary = UsageEnvironmentSummary(
        environmentId = "env-1",
        label = "Studio",
        connected = true,
        limitGroups = accounts.groupBy { it.provider }.map { (provider, list) ->
            UsageLimitGroup("group-${provider.id}", provider, UsageLimitOriginKind.LOGIN, provider.label, accounts = list)
        },
        configuredWidgetProviders = configured,
    )

    private fun account(
        key: String,
        provider: UsageProviderKind,
        displayName: String = key,
        email: String? = null,
        status: UsageLimitAccountStatus = UsageLimitAccountStatus.READY,
        aggregated: Boolean = true,
        observedAt: Long,
        accentHex: String? = null,
        windows: List<UsageLimitWindow>,
    ): UsageLimitAccount = UsageLimitAccount(
        key = key, accountId = key, environmentId = "env-1", provider = provider,
        displayName = displayName, email = email, status = status, aggregated = aggregated,
        observedAtEpochMs = observedAt, accentHex = accentHex, windows = windows,
    )

    private fun win(
        id: String,
        label: String,
        kind: UsageLimitWindowKind,
        used: Double,
        resetsAt: Long?,
    ): UsageLimitWindow = UsageLimitWindow(id, label, kind, used, resetsAt)
}
