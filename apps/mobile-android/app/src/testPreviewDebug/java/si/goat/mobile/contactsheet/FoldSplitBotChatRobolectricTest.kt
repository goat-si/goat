package si.goat.mobile.contactsheet

import android.content.Intent
import android.view.View
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.flow.flowOf
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.bots.chat.registerGoatBot
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.features.adaptive.AdaptiveWorkspaceRoot
import si.goat.mobile.features.adaptive.LocalWindowFoldSource
import si.goat.mobile.features.adaptive.WindowFoldSource
import si.goat.mobile.features.bots.tab.BotsScreen
import si.goat.mobile.features.bots.tab.BotsTabState
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.WorkspaceTabHeader

/**
 * CEO Addendum #3 regression test: Galaxy Z Fold unfolded split-view (`>= 600dp`, e.g. `673dp x 841dp`)
 * on the Bots tab must:
 * 1. Show the Bots list ONCE in the sidebar with "Select a bot" empty detail beside it (NO duplicate Bots list).
 * 2. Tapping a GOAT Bot in the sidebar opens and renders the full `GoatBotChatScreen` in the detail pane.
 * 3. Folding (`400dp`) and unfolding (`673dp`) keeps the full `GoatBot` chat rendered cleanly.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w673dp-h841dp-hdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class FoldSplitBotChatRobolectricTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { view -> if (view.isAttachedToWindow) runCatching { remove.invoke(global, view, true) } }
    }

    @Test
    fun foldUnfoldedBotsTabShowsSingleSidebarOpensFullBotChatAndSurvivesFoldUnfold() {
        val client = PreviewGoatCoreClient()
        val navigation = GoatNavigationState()
        val registry = GoatDestinationRegistry().apply {
            registerGoatBot(client)
        }
        val navigator = GoatNavigator(navigation, registry)
        var size by mutableStateOf(DpSize(673.dp, 841.dp))

        RuntimeEnvironment.setQualifiers("w673dp-h841dp-hdpi")
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val activity = Robolectric.buildActivity(MainActivity::class.java, intent).setup().get()
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                CompositionLocalProvider(LocalWindowFoldSource provides WindowFoldSource { flowOf(null) }) {
                    val snapshot by client.workspace.collectAsStateWithLifecycle()
                    val scope = rememberCoroutineScope()
                    val botsState = remember(client, scope) {
                        BotsTabState(
                            client = client,
                            storage = InMemoryFleetKeyValueStore(),
                            scope = scope,
                            onOpenPairing = {},
                            onOpenBot = { id, env -> navigator.selectDetail(GoatRoute.GoatBot(id, env)) },
                            appIsActive = { true },
                        )
                    }
                    val botsPane: @Composable () -> Unit = {
                        Column {
                            WorkspaceTabHeader(
                                title = "Bots",
                                accountInitial = snapshot.accountInitial,
                                onOpenAccount = {},
                            )
                            BotsScreen(
                                coreClient = client,
                                state = botsState,
                                onOpenPairing = {},
                                onManageMachines = {},
                            )
                        }
                    }
                    Box(Modifier.requiredSize(size)) {
                        AdaptiveWorkspaceRoot(
                            navigator = navigator,
                            coreClient = client,
                            inboxBadgeCount = 0,
                            onStartNewTask = null,
                            sidebar = { botsPane() },
                            homeContent = { tab -> if (tab != WorkspaceTab.THREADS && tab != WorkspaceTab.BOTS) botsPane() },
                            compactContent = {
                                GoatNavigationHost(navigator) { botsPane() }
                            },
                        )
                    }
                }
            }
        }
        ui.settle()

        // 1. Fold unfolded on Bots tab: single Bots sidebar + "Select a bot" empty detail (no duplicate Bots list).
        assertEquals(WorkspaceTab.BOTS, navigator.selectedTab)
        ui.assertShows("Select a bot")
        val botMatchesBeforeTap = Regex("Open GOAT\\b").findAll(ui.describeClickables()).count()
        assertEquals("Expected Bots list once in sidebar, not duplicated in homeContent", 1, botMatchesBeforeTap)

        // 2. Tap GOAT Bot in the sidebar -> opens full GoatBotChatScreen in detail pane (never empty!).
        ui.click("Open GOAT")
        ui.settle()
        assertEquals(1, navigator.stack.size)
        assertTrue(navigator.stack.single().route is GoatRoute.GoatBot)
        ui.assertShows("Send message")
        ui.assertShows("New chat")

        // 3. Fold to compact phone width (400dp) and unfold back to 673dp -> full GoatBot chat remains rendered!
        size = DpSize(400.dp, 841.dp)
        ui.settle()
        assertEquals(1, navigator.stack.size)
        ui.assertShows("Send message")
        ui.assertShows("New chat")

        size = DpSize(673.dp, 841.dp)
        ui.settle()
        assertEquals(1, navigator.stack.size)
        ui.assertShows("Send message")
        ui.assertShows("New chat")
    }
}
