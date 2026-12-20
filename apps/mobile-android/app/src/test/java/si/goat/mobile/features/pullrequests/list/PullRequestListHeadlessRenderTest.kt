package si.goat.mobile.features.pullrequests.list

import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import android.app.Activity
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import android.view.WindowManager
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import java.io.File
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import org.junit.Assume
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.app.MainActivity
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestFilterOptionKind
import si.goat.mobile.features.prs.data.PullRequestInvolvement
import si.goat.mobile.features.prs.data.PullRequestListFilters
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListProjectError
import si.goat.mobile.features.prs.data.PullRequestListResult
import si.goat.mobile.features.prs.data.PullRequestProviderSummary
import si.goat.mobile.features.prs.data.PullRequestRoutes
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.prs.list.DEFAULT_PR_LIST_CONTROLS
import si.goat.mobile.features.prs.list.InMemoryPullRequestListPreferencesStore
import si.goat.mobile.features.prs.list.PullRequestFilterSearchScreen
import si.goat.mobile.features.prs.list.PullRequestListPreferences
import si.goat.mobile.features.prs.list.PullRequestSavedView
import si.goat.mobile.features.prs.list.PullRequestsScreen
import si.goat.mobile.features.prs.list.registerPullRequestListDestinations

/**
 * Headless Light/Dark renders of every screen and state in the `list` slice.
 * Skipped unless `A7_RENDER_DIR` is set; PNGs are named `a7-list-<screen>-<state>-<light|dark>.png`.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi")
class PullRequestListHeadlessRenderTest {

    private fun idle() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(2))
    }

    private fun testNavigator(client: GoatCoreClient): GoatNavigator {
        val registry = GoatDestinationRegistry().apply {
            registerPullRequestListDestinations(client)
            register(GoatRouteName.PullRequest) { _ -> }
            register(GoatRouteName.PullRequestReviewers) { _ -> }
        }
        return GoatNavigator(GoatNavigationState(), registry)
    }

    private fun scenarios(): List<Pair<String, () -> (@Composable () -> Unit)>> {
        return listOf(
            "pull-requests-populated" to {
                val client = previewClientWithOfflineMachine()
                val nav = testNavigator(client)
                val store = InMemoryPullRequestListPreferencesStore()
                val content: @Composable () -> Unit = {
                    CompositionLocalProvider(LocalGoatNavigator provides nav) {
                        PullRequestsScreen(coreClient = client, preferencesStore = store, pushed = true)
                    }
                }
                content
            },
            "pull-requests-saved-view" to {
                val client = previewClientWithOfflineMachine()
                val nav = testNavigator(client)
                val controls = DEFAULT_PR_LIST_CONTROLS.copy(
                    involvement = PullRequestInvolvement.REVIEWING,
                    filters = PullRequestListFilters(labels = listOf(listOf("android"))),
                )
                val view = PullRequestSavedView(
                    id = "v1",
                    name = "Needs review",
                    environmentId = "host-mac-lan",
                    controls = controls,
                    query = "",
                )
                val store = InMemoryPullRequestListPreferencesStore(
                    initialPreferences = PullRequestListPreferences(
                        environmentId = "host-mac-lan",
                        controls = mapOf("host-mac-lan" to controls),
                    ),
                    initialViews = listOf(view),
                )
                val content: @Composable () -> Unit = {
                    CompositionLocalProvider(LocalGoatNavigator provides nav) {
                        PullRequestsScreen(coreClient = client, preferencesStore = store, pushed = true)
                    }
                }
                content
            },
            "pull-requests-offline" to {
                val client = previewClientWithOfflineMachine()
                val nav = testNavigator(client)
                val store = InMemoryPullRequestListPreferencesStore(
                    initialPreferences = PullRequestListPreferences(environmentId = "host-cc03-ts"),
                )
                val content: @Composable () -> Unit = {
                    CompositionLocalProvider(LocalGoatNavigator provides nav) {
                        PullRequestsScreen(coreClient = client, preferencesStore = store, pushed = true)
                    }
                }
                content
            },
            "pull-requests-error" to {
                val base = previewClientWithOfflineMachine()
                val errorClient = object : GoatCoreClient by base {
                    override suspend fun listPullRequests(
                        environmentId: String,
                        input: PullRequestListInput,
                    ): CoreValueResult<PullRequestListResult> = CoreValueResult.Success(
                        PullRequestListResult(
                            viewers = emptyMap(),
                            providers = emptyList(),
                            entries = emptyList(),
                            errors = listOf(PullRequestListProjectError("proj-goat", "goat", "GitHub token expired")),
                            truncated = false,
                            nextCursors = emptyMap(),
                        ),
                    )
                }
                val nav = testNavigator(errorClient)
                val store = InMemoryPullRequestListPreferencesStore()
                val content: @Composable () -> Unit = {
                    CompositionLocalProvider(LocalGoatNavigator provides nav) {
                        PullRequestsScreen(coreClient = errorClient, preferencesStore = store, pushed = true)
                    }
                }
                content
            },
            "pull-requests-empty" to {
                val base = previewClientWithOfflineMachine()
                val emptyClient = object : GoatCoreClient by base {
                    override suspend fun listPullRequests(
                        environmentId: String,
                        input: PullRequestListInput,
                    ): CoreValueResult<PullRequestListResult> = CoreValueResult.Success(
                        PullRequestListResult(
                            viewers = mapOf("github.com" to "jun"),
                            providers = listOf(PullRequestProviderSummary("github.com", "github", true, 2, true, null)),
                            entries = emptyList(),
                            errors = emptyList(),
                            truncated = false,
                            nextCursors = emptyMap(),
                        ),
                    )
                }
                val nav = testNavigator(emptyClient)
                val store = InMemoryPullRequestListPreferencesStore()
                val content: @Composable () -> Unit = {
                    CompositionLocalProvider(LocalGoatNavigator provides nav) {
                        PullRequestsScreen(coreClient = emptyClient, preferencesStore = store, pushed = true)
                    }
                }
                content
            },
            "filter-search-labels" to {
                val client = previewClientWithOfflineMachine()
                val nav = testNavigator(client)
                val store = InMemoryPullRequestListPreferencesStore(
                    initialPreferences = PullRequestListPreferences(
                        controls = mapOf(
                            "" to DEFAULT_PR_LIST_CONTROLS.copy(
                                filters = PullRequestListFilters(labels = listOf(listOf("android"))),
                            ),
                        ),
                    ),
                )
                val route = PullRequestRoutes.filterSearch(
                    kind = PullRequestFilterOptionKind.LABELS,
                    environmentId = null,
                    environmentIds = listOf("host-mac-lan"),
                    suggestions = listOf("android", "needs review"),
                    labelColors = mapOf("android" to "#3DDC84", "needs review" to "#FBCA04"),
                )
                val content: @Composable () -> Unit = {
                    CompositionLocalProvider(LocalGoatNavigator provides nav) {
                        PullRequestFilterSearchScreen(route = route, coreClient = client, preferencesStore = store)
                    }
                }
                content
            },
            "filter-search-authors" to {
                val client = previewClientWithOfflineMachine()
                val nav = testNavigator(client)
                val store = InMemoryPullRequestListPreferencesStore(
                    initialPreferences = PullRequestListPreferences(
                        controls = mapOf(
                            "" to DEFAULT_PR_LIST_CONTROLS.copy(
                                filters = PullRequestListFilters(author = "mina"),
                            ),
                        ),
                    ),
                )
                val route = PullRequestRoutes.filterSearch(
                    kind = PullRequestFilterOptionKind.AUTHORS,
                    environmentId = null,
                    environmentIds = listOf("host-mac-lan"),
                    suggestions = listOf("jun", "mina", "leo"),
                )
                val content: @Composable () -> Unit = {
                    CompositionLocalProvider(LocalGoatNavigator provides nav) {
                        PullRequestFilterSearchScreen(route = route, coreClient = client, preferencesStore = store)
                    }
                }
                content
            },
        )
    }

    @Test
    fun rendersEveryListScreenAndStateInLightAndDark() {
        val outDir = System.getenv("A7_RENDER_DIR")?.takeIf { it.isNotBlank() }?.let(::File)
        Assume.assumeTrue("set A7_RENDER_DIR to write headless renders", outDir != null)
        outDir!!.mkdirs()
        Dispatchers.resetMain()
        scenarios().forEach { (name, factory) ->
            listOf(false to "light", true to "dark").forEach { (dark, suffix) ->
                val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
                val activity = controller.get()
                val content = factory()
                activity.setContent {
                    GoatNativeTheme(darkTheme = dark) {
                        Surface(modifier = Modifier.fillMaxSize(), color = GoatTheme.colors.screen) {
                            content()
                        }
                    }
                }
                idle()
                val bitmap = captureAllWindows(activity)
                File(outDir, "a7-list-$name-$suffix.png").outputStream().use {
                    bitmap.compress(Bitmap.CompressFormat.PNG, 100, it)
                }
                controller.pause().stop().destroy()
                idle()
            }
        }
    }

    private fun captureAllWindows(activity: Activity): Bitmap {
        val decor = activity.window.decorView
        val width = decor.width
        val height = decor.height
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        rootViews().filter { it.isAttachedToWindow && it.width > 0 && it.height > 0 }.forEach { view ->
            val params = view.layoutParams as? WindowManager.LayoutParams
            if (view !== decor && params != null && (params.flags and WindowManager.LayoutParams.FLAG_DIM_BEHIND) != 0) {
                canvas.drawColor(android.graphics.Color.argb((params.dimAmount * 255).toInt(), 0, 0, 0))
            }
            val dx = if (view.width < width) (width - view.width) / 2f else 0f
            val dy = if (view.height < height) (height - view.height) / 2f else 0f
            canvas.save()
            canvas.translate(dx, dy)
            view.draw(canvas)
            canvas.restore()
        }
        return bitmap
    }

    @Suppress("UNCHECKED_CAST")
    private fun rootViews(): List<View> {
        val global = Class.forName("android.view.WindowManagerGlobal")
        val instance = global.getMethod("getInstance").invoke(null)
        val views = global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<View>
        return views.toList()
    }
}
