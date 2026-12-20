package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.view.View
import android.widget.FrameLayout
import androidx.activity.compose.setContent
import androidx.compose.material3.Text
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.time.ZoneId
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.usage.UsageWindowRequest
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetProvider
import si.goat.mobile.features.usage.widget.buildWidgetSnapshot
import si.goat.mobile.features.usage.widget.buildWidgetTheme
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.designsystem.theme.GoatPaletteTheme
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.navigation.registerWorkspaceDestinations

/**
 * Headless Robolectric renders (Light & Dark) for every Usage screen and state touched by lane A13:
 * Fleet, Remaining, Account (`SettingsUsageAccount`), Tokens & cost (7D Bar, 7D Line/Cost, 30D Heatmap,
 * 1D Hourly), Not-attached (`UnboundGoatCoreClient`), and the Android home-screen Subscription Usage widget.
 *
 * Driven through the real `WorkspaceDestinations` + `GoatNavigator` + `GoatNavigationHost`.
 * Outputs land in `build/outputs/usage-renders/`.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class UsageHeadlessRenderTest {

    private val ui = ComposeWindowDriver()
    private val outputDir = File("build/outputs/usage-renders")

    private fun removeWindowsExcept(keep: View?) {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().filter { it !== keep }.forEach { remove.invoke(global, it, true) }
    }

    @After
    fun tearDown() {
        removeWindowsExcept(keep = null)
    }

    @Test
    fun rendersAllUsageScreensAndWidgetInLightAndDark() {
        outputDir.deleteRecursively()
        val produced = mutableListOf<File>()

        for (dark in listOf(false, true)) {
            val suffix = if (dark) "dark" else "light"
            produced += captureConnectedWalk(darkTheme = dark, suffix = suffix)
            produced += captureNotAttached(darkTheme = dark, suffix = suffix)
            produced += captureAccountNotAttached(darkTheme = dark, suffix = suffix)
            produced += captureWidget(darkTheme = dark, suffix = suffix, themeId = AppPreferences.DEFAULT_THEME_ID, name = "usage-widget")
            produced += captureWidget(darkTheme = dark, suffix = suffix, themeId = "grove", name = "usage-widget-grove")
        }

        assertTrue("Expected 22 headless renders, got ${produced.size}", produced.size == 22)
        produced.forEach { file ->
            assertTrue("Missing or empty render: ${file.path}", file.isFile && file.length() > 1024L)
        }
    }

    private fun mountUsageHost(
        client: GoatCoreClient,
        darkTheme: Boolean,
        paletteId: GoatThemePaletteId = GoatThemePaletteId.STOCK,
        initialRoute: GoatRoute = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsUsage)),
    ): Pair<org.robolectric.android.controller.ActivityController<MainActivity>, GoatNavigator> {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val activity = controller.get()
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(
                coreClient = client,
                draftStore = ThreadDraftStore(),
                isPreviewDemoActive = client is PreviewGoatCoreClient,
                lastOpenedThreadId = { null },
            )
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        navigator.navigate(initialRoute)
        activity.setContent {
            GoatPaletteTheme(paletteId = paletteId, darkTheme = darkTheme) {
                GoatNavigationHost(navigator) {
                    Text("Workspace Home")
                }
            }
        }
        ui.settle(2_000)
        activity.window.decorView.findFocus()?.clearFocus()
        ui.settle(400)
        return controller to navigator
    }

    private fun captureConnectedWalk(darkTheme: Boolean, suffix: String): List<File> {
        val client = PreviewGoatCoreClient()
        val (controller, navigator) = mountUsageHost(client = client, darkTheme = darkTheme)
        val metrics = Resources.getSystem().displayMetrics
        val files = mutableListOf<File>()
        fun shot(name: String) {
            val file = File(outputDir, "$name-$suffix.png")
            ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
            files += file
        }

        // 1. Fleet tab (default when paired Hub / multiple environments exist)
        ui.assertShows("Usage")
        ui.assertShows("Running")
        shot("usage-fleet")

        // 2. Remaining tab
        ui.click("Remaining")
        ui.assertShows("OpenAI Pool")
        shot("usage-remaining")

        // 3. SettingsUsageAccount drill-down & back verification
        ui.click("Alex Kim")
        ui.assertShows("Account")
        ui.assertShows("Reset credits")
        shot("usage-account")
        controller.get().onBackPressedDispatcher.onBackPressed()
        ui.settle()
        ui.assertShows("OpenAI Pool")
        assertTrue(navigator.stack.size == 1)

        // 4. Tokens & cost — 7D Bar (default)
        ui.click("Tokens & cost")
        ui.assertShows("Processed tokens")
        ui.assertShows("Providers")
        shot("usage-tokens-bar-7d")

        // 5. Tokens & cost — 7D Line + Cost metric
        ui.click("Line")
        ui.click("Cost")
        ui.assertShows("Raw token cost")
        shot("usage-tokens-line-7d")

        // 6. Tokens & cost — 30D Heatmap (switch back to Tokens)
        ui.click("Tokens")
        ui.click("Past 30 days")
        ui.assertShows("Heatmap")
        shot("usage-tokens-heatmap-30d")

        // 7. Tokens & cost — 1D Hourly
        ui.click("Today, by hour")
        ui.assertShows("Processed tokens")
        shot("usage-tokens-1d")

        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
        return files
    }

    private fun captureNotAttached(darkTheme: Boolean, suffix: String): File {
        val client = UnboundGoatCoreClient()
        val (controller, _) = mountUsageHost(client = client, darkTheme = darkTheme)
        val metrics = Resources.getSystem().displayMetrics
        ui.assertShows("Usage")
        val file = File(outputDir, "usage-not-attached-$suffix.png")
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
        return file
    }

    private fun captureAccountNotAttached(darkTheme: Boolean, suffix: String): File {
        val client = UnboundGoatCoreClient()
        val route = checkNotNull(
            GoatRoute.settingsPageRoute(
                GoatRouteName.SettingsUsageAccount,
                GoatRouteParams(mapOf("accountKey" to "codex:alex@goat.si")),
            ),
        )
        val (controller, _) = mountUsageHost(client = client, darkTheme = darkTheme, initialRoute = route)
        val metrics = Resources.getSystem().displayMetrics
        ui.assertShows("Account")
        ui.assertShows(GoatCoreClient.USAGE_NOT_ATTACHED_REASON)
        val file = File(outputDir, "usage-account-not-attached-$suffix.png")
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
        return file
    }

    private fun captureWidget(
        darkTheme: Boolean,
        suffix: String,
        themeId: String,
        name: String,
    ): File {
        val baseContext = ApplicationProvider.getApplicationContext<android.content.Context>()
        val config = android.content.res.Configuration(baseContext.resources.configuration).apply {
            uiMode = (uiMode and android.content.res.Configuration.UI_MODE_NIGHT_MASK.inv()) or
                if (darkTheme) {
                    android.content.res.Configuration.UI_MODE_NIGHT_YES
                } else {
                    android.content.res.Configuration.UI_MODE_NIGHT_NO
                }
        }
        val context = baseContext.createConfigurationContext(config)
        val client = PreviewGoatCoreClient()
        val result = runBlocking {
            client.loadUsageSummary(
                window = UsageWindowRequest("2026-12-13", "2026-12-19", "UTC"),
            )
        }
        val envs = (result as si.goat.mobile.features.devtools.CoreValueResult.Success).value.environments
        val nowMs = 1_797_645_300_000L // 5 min after observedAt (fresh)
        val widgetTheme = buildWidgetTheme(
            preferences = AppPreferences(
                themeMode = AppThemeMode.SYSTEM,
                lightThemeId = themeId,
                darkThemeId = themeId,
            ),
            context = context,
        )
        val snapshot = buildWidgetSnapshot(
            environments = envs,
            nowEpochMs = nowMs,
            deepLinkUrl = SubscriptionUsageWidgetProvider.defaultWidgetDeepLinkUrl(),
            zoneId = ZoneId.of("UTC"),
            theme = widgetTheme,
        )
        val remoteViews = SubscriptionUsageWidgetProvider.buildRemoteViews(
            context = context,
            snapshot = snapshot,
            widthDp = 320,
            heightDp = 220,
            nowEpochMs = nowMs,
        )
        val parent = FrameLayout(context)
        val view = remoteViews.apply(context, parent)
        val widthPx = 640
        val heightPx = 440
        view.measure(
            View.MeasureSpec.makeMeasureSpec(widthPx, View.MeasureSpec.EXACTLY),
            View.MeasureSpec.makeMeasureSpec(heightPx, View.MeasureSpec.EXACTLY),
        )
        view.layout(0, 0, widthPx, heightPx)
        val bitmap = Bitmap.createBitmap(widthPx, heightPx, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        canvas.drawColor(if (darkTheme) Color.rgb(22, 23, 26) else Color.rgb(241, 242, 244))
        view.draw(canvas)
        val file = File(outputDir, "$name-$suffix.png")
        ui.writePng(bitmap, file)
        return file
    }
}
