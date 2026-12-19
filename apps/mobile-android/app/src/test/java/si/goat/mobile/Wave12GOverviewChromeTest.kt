package si.goat.mobile

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.features.cloudprojects.CloudAndProjectsViewModel
import si.goat.mobile.features.cloudprojects.OverviewEnvironment
import si.goat.mobile.features.cloudprojects.PreviewCloudProjectsRepository
import si.goat.mobile.features.cloudprojects.ProjectCheckout
import si.goat.mobile.features.cloudprojects.ProjectGroup
import si.goat.mobile.features.cloudprojects.ProjectOverviewBodyState
import si.goat.mobile.features.cloudprojects.ProjectOverviewFilterLogic
import si.goat.mobile.features.cloudprojects.ProjectOverviewFilterState
import si.goat.mobile.features.cloudprojects.ProjectsManagerScreen
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.features.thread.ThreadDraftStore
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.workspace.registerWorkspaceDestinations

/**
 * Tests for Row N5-302: `SettingsProjectOverview` header title, Back (`LocalGoatNavigator.goBack`),
 * Android Settings environment/project scope filter, RN empty/no-project states, and removal leave.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w360dp-h800dp-xhdpi")
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
class Wave12GOverviewChromeTest {
    @Before
    fun useAndroidMain() {
        Dispatchers.resetMain()
    }

    private fun idle() {
        val looper = shadowOf(Looper.getMainLooper())
        repeat(60) {
            if (!looper.isIdle) looper.runOneTask()
        }
    }

    private fun allWindowNodes(): List<SemanticsNode> {
        fun collect(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::collect)
        fun findRoots(view: View): List<RootForTest> = buildList {
            if (view is RootForTest) add(view)
            if (view is ViewGroup) for (i in 0 until view.childCount) addAll(findRoots(view.getChildAt(i)))
        }
        val global = Class.forName("android.view.WindowManagerGlobal")
        val instance = global.getMethod("getInstance").invoke(null)
        @Suppress("UNCHECKED_CAST")
        val views = global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<View>
        return views.flatMap(::findRoots).flatMap { collect(it.semanticsOwner.rootSemanticsNode) }
    }

    private fun allTexts(nodes: List<SemanticsNode>): List<String> =
        nodes.flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty().map { s -> s.text } }

    private fun allDescriptions(nodes: List<SemanticsNode>): List<String> =
        nodes.flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }

    private fun clickByDescription(label: String) {
        val node = allWindowNodes().first {
            label in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() &&
                SemanticsActions.OnClick in it.config
        }
        assertTrue("Click failed for description '$label'", node.config[SemanticsActions.OnClick].action!!.invoke())
        idle()
    }

    private fun clickByText(text: String) {
        val node = allWindowNodes().last {
            text in it.config.getOrNull(SemanticsProperties.Text).orEmpty().map { s -> s.text } &&
                SemanticsActions.OnClick in it.config &&
                SemanticsProperties.EditableText !in it.config
        }
        assertTrue("Click failed for text '$text'", node.config[SemanticsActions.OnClick].action!!.invoke())
        idle()
    }

    private fun mounted(content: @Composable () -> Unit, verify: () -> Unit) {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        try {
            controller.get().setContent { GoatNativeTheme { content() } }
            idle()
            verify()
        } finally {
            controller.pause().stop().destroy()
            idle()
        }
    }

    @Test
    fun headerShowsProjectOverviewTitleBackButtonAndScopeFilterAndBackPopsNavigator() {
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.SettingsProjectOverview) {}
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        val route = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsProjectOverview))
        assertTrue(navigator.navigate(route))
        val vm = CloudAndProjectsViewModel(PreviewCloudProjectsRepository())

        mounted({
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                ProjectsManagerScreen(vm)
            }
        }) {
            val nodes = allWindowNodes()
            val texts = allTexts(nodes)
            val descriptions = allDescriptions(nodes)
            assertTrue("Expected 'Project overview' title, got $texts", "Project overview" in texts)
            assertTrue("Expected 'Back' button, got $descriptions", "Back" in descriptions)
            assertTrue(
                "Expected Android scope filter button, got $descriptions",
                "Filter settings environments and projects" in descriptions,
            )

            clickByDescription("Back")
            assertTrue("Expected Back to pop SettingsProjectOverview via navigator.goBack()", navigator.stack.isEmpty())
        }
    }

    @Test
    fun registeredDestinationInsideGoatNavigationHostRendersChromeAndGoesBack() {
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(
                coreClient = PreviewGoatCoreClient(),
                draftStore = ThreadDraftStore(),
                isPreviewDemoActive = true,
                lastOpenedThreadId = { null },
            )
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        val overviewRoute = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsProjectOverview))
        assertTrue(navigator.navigate(overviewRoute))

        mounted({
            GoatNavigationHost(navigator = navigator) {}
        }) {
            val texts = allTexts(allWindowNodes())
            assertTrue("Project overview" in texts)
            assertTrue("Filter settings environments and projects" in allDescriptions(allWindowNodes()))
            clickByDescription("Back")
            assertTrue(navigator.stack.isEmpty())
        }
    }

    @Test
    fun emptyProjectListShowsRnChooseProjectEmptyState() {
        val vm = CloudAndProjectsViewModel(PreviewCloudProjectsRepository(initialGroups = emptyList()))
        mounted({ ProjectsManagerScreen(vm) }) {
            val nodes = allWindowNodes()
            val texts = allTexts(nodes)
            assertTrue(
                "Expected RN empty-state copy, got $texts",
                "Choose a project with the filter above to manage its name, checkouts and removal." in texts,
            )
            assertFalse(
                "Standalone screen without navigator/onBack must not show a dead Back button",
                "Back" in allDescriptions(nodes),
            )
        }
    }

    @Test
    fun scopeFilterSwitchesProjectsScopesEnvironmentsAndShowsEmptyStates() {
        val goatGroup = ProjectGroup(
            id = "group-goat",
            name = "goat",
            members = listOf(
                ProjectCheckout("p-mbp", "goat", "env-mbp", "MacBook Pro", "/src/goat", displayUrl = "mbp.local"),
                ProjectCheckout("p-mini", "goat", "env-mini", "Mac mini", "/src/goat-mini", displayUrl = "mini.local"),
            ),
        )
        val archivedGroup = ProjectGroup(
            id = "group-legacy",
            name = "legacy",
            archived = true,
            members = listOf(
                ProjectCheckout("p-leg", "legacy", "env-mini", "Mac mini", "/src/legacy", displayUrl = "mini.local"),
            ),
        )
        val vm = CloudAndProjectsViewModel(PreviewCloudProjectsRepository(listOf(goatGroup, archivedGroup)))
        var backCalls = 0

        mounted({ ProjectsManagerScreen(vm, onBack = { backCalls++ }) }) {
            // Initially auto-selected first project ("goat") with 2 checkouts.
            assertTrue("2 checkouts" in allTexts(allWindowNodes()))

            // Open scope menu -> Projects submenu -> verify archived label and switch to "All projects".
            clickByDescription("Filter settings environments and projects")
            val rootTexts = allTexts(allWindowNodes())
            assertTrue("Settings scope" in rootTexts)
            assertTrue("All environments" in rootTexts)
            assertTrue("goat" in rootTexts)

            clickByText("goat")
            val projectMenuTexts = allTexts(allWindowNodes())
            assertTrue("All projects" in projectMenuTexts)
            assertTrue("legacy \u00b7 Archived" in projectMenuTexts)

            clickByText("All projects")
            val chooseTexts = allTexts(allWindowNodes())
            assertTrue(ProjectOverviewFilterLogic.EMPTY_CHOOSE_PROJECT in chooseTexts)
            val filterNode = allWindowNodes().first {
                ProjectOverviewFilterLogic.FILTER_ACCESSIBILITY_LABEL in
                    it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
            }
            assertEquals(false, filterNode.config.getOrNull(SemanticsProperties.Selected))

            // Select "goat" again, then toggle off "Mac mini" in Environments submenu.
            clickByDescription("Filter settings environments and projects")
            clickByText("All projects")
            clickByText("goat")
            assertTrue("2 checkouts" in allTexts(allWindowNodes()))

            clickByDescription("Filter settings environments and projects")
            clickByText("All environments")
            val envMenuTexts = allTexts(allWindowNodes())
            assertTrue("All connected environments" in envMenuTexts)
            assertTrue("MacBook Pro" in envMenuTexts)
            assertTrue("mbp.local" in envMenuTexts)
            assertTrue("Mac mini" in envMenuTexts)
            clickByText("Mac mini")

            // Scoped to MacBook Pro only: 1 checkout, Danger row becomes "Remove checkout" (other machines untouched),
            // Organize (Pin/Archive) stays available for the whole group.
            val scopedTexts = allTexts(allWindowNodes())
            assertTrue("1 checkout" in scopedTexts)
            assertTrue("mbp.local" in scopedTexts)
            assertFalse("mini.local" in scopedTexts)
            assertTrue("Remove checkout" in scopedTexts)
            assertTrue(
                "Deletes the selected machine's checkout entries and their threads. Other machines and files on disk are not touched." in scopedTexts,
            )
            assertTrue("Pin" in allDescriptions(allWindowNodes()))

            // Now toggle off "MacBook Pro" too -> 0 environments selected -> RN no-checkout copy + "Unavailable project".
            clickByDescription("Filter settings environments and projects")
            assertTrue("1 environment" in allTexts(allWindowNodes()))
            clickByText("1 environment")
            clickByText("MacBook Pro")
            assertTrue(ProjectOverviewFilterLogic.EMPTY_NO_CHECKOUT in allTexts(allWindowNodes()))

            clickByDescription("Filter settings environments and projects")
            val emptyScopeTexts = allTexts(allWindowNodes())
            assertTrue("0 environments" in emptyScopeTexts)
            assertTrue("Unavailable project" in emptyScopeTexts)

            // Restore "All connected environments" -> project overview returns with 2 checkouts.
            clickByText("0 environments")
            clickByText("All connected environments")
            assertTrue("2 checkouts" in allTexts(allWindowNodes()))

            // Back invokes explicit onBack.
            clickByDescription("Back")
            assertEquals(1, backCalls)
        }
    }

    @Test
    fun removingWholeSelectedProjectLeavesScreenAndClearsSelectionWhileCheckoutRemovalStays() {
        val group = ProjectGroup(
            id = "group-goat",
            name = "goat",
            members = listOf(
                ProjectCheckout("p-1", "goat", "env-1", "MacBook Pro", "/src/goat-1"),
                ProjectCheckout("p-2", "goat", "env-2", "Mac mini", "/src/goat-2"),
            ),
        )
        val vm = CloudAndProjectsViewModel(PreviewCloudProjectsRepository(listOf(group)))
        var backCalls = 0

        mounted({ ProjectsManagerScreen(vm, onBack = { backCalls++ }) }) {
            // Filter to env-1 only and trigger Danger "Remove checkout" -> should remove only p-1 and NOT leave.
            vm.toggleOverviewEnvironment("env-2")
            idle()
            clickByDescription("Remove checkout")
            // Confirm dialog button also has contentDescription "Remove checkout"; pick the last (dialog) one.
            val confirmBtn = allWindowNodes().last {
                "Remove checkout" in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() &&
                    SemanticsActions.OnClick in it.config
            }
            assertTrue(confirmBtn.config[SemanticsActions.OnClick].action!!.invoke())
            idle()
            assertEquals(0, backCalls)
            assertEquals("group-goat", vm.uiState.value.overviewFilter.selectedProjectKey)
            assertEquals(listOf("p-2"), vm.uiState.value.projects.single().members.map { it.projectId })

            // Restore all environments (so p-2 is the sole member), then remove whole project -> leaves screen & clears selection.
            vm.selectAllOverviewEnvironments()
            idle()
            clickByDescription("Remove project")
            val confirmWhole = allWindowNodes().last {
                "Remove project" in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() &&
                    SemanticsActions.OnClick in it.config
            }
            assertTrue(confirmWhole.config[SemanticsActions.OnClick].action!!.invoke())
            idle()
            assertEquals(1, backCalls)
            assertNull(vm.uiState.value.overviewFilter.selectedProjectKey)
            assertTrue(vm.uiState.value.projects.isEmpty())
        }
    }

    /** Exact port of RN `apps/mobile/src/features/settings/settings-environment-filter.logic.test.ts:6-46`. */
    @Test
    fun toggleEnvironmentMatchesRnOfflineEnvironmentSelectionSemantics() {
        val allEnvs = listOf(
            OverviewEnvironment("a", "A", connected = true),
            OverviewEnvironment("b", "B", connected = false),
            OverviewEnvironment("c", "C", connected = true),
            OverviewEnvironment("d", "D", connected = true),
        )
        fun state(selected: Set<String>?) = ProjectOverviewFilterState(
            explicitEnvironments = allEnvs,
            selectedEnvironmentIds = selected,
        )

        // Keeps offline environments selected from All.
        val fromAll = ProjectOverviewFilterLogic.toggleEnvironment(emptyList(), state(null), "c")
        assertEquals(setOf("a", "b", "d"), fromAll.selectedEnvironmentIds)

        // Keeps offline environments deselected after toggling off and on.
        val toggledOff = ProjectOverviewFilterLogic.toggleEnvironment(emptyList(), state(setOf("a", "c", "d")), "c")
        val toggledBack = ProjectOverviewFilterLogic.toggleEnvironment(emptyList(), toggledOff, "c")
        assertEquals(setOf("a", "c", "d"), toggledBack.selectedEnvironmentIds)

        // Ignores toggles of offline environments.
        val offlineToggle = ProjectOverviewFilterLogic.toggleEnvironment(emptyList(), state(setOf("a")), "b")
        assertEquals(setOf("a"), offlineToggle.selectedEnvironmentIds)

        // Returns to All (null) when every known environment is selected.
        val backToAll = ProjectOverviewFilterLogic.toggleEnvironment(emptyList(), state(setOf("a", "b", "d")), "c")
        assertNull(backToAll.selectedEnvironmentIds)

        // Summaries and labels.
        assertEquals("All environments", ProjectOverviewFilterLogic.environmentSummary(emptyList(), state(null)))
        assertEquals("0 environments", ProjectOverviewFilterLogic.environmentSummary(emptyList(), state(emptySet())))
        assertEquals("1 environment", ProjectOverviewFilterLogic.environmentSummary(emptyList(), state(setOf("a"))))
        assertEquals("2 environments", ProjectOverviewFilterLogic.environmentSummary(emptyList(), state(setOf("a", "c"))))

        val offlineOnlyProject = ProjectGroup(
            id = "g-off",
            name = "offline-proj",
            members = listOf(ProjectCheckout("p-off", "offline-proj", "b", "B", "/b", online = false)),
        )
        assertEquals(
            ProjectOverviewBodyState.NoCheckoutInScope,
            ProjectOverviewFilterLogic.resolveBodyState(
                listOf(offlineOnlyProject),
                state(null).copy(selectedProjectKey = "g-off"),
            ),
        )
        assertEquals(
            "Unavailable project",
            ProjectOverviewFilterLogic.selectedProjectLabel(
                listOf(offlineOnlyProject),
                state(null).copy(selectedProjectKey = "g-off"),
            ),
        )
    }
}
