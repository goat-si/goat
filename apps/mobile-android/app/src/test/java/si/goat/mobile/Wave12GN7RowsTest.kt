package si.goat.mobile

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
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
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.DecisionInboxSummary
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.LiveDecisionInboxSnapshot
import si.goat.mobile.core.LiveDecisionItem
import si.goat.mobile.core.LiveDecisionKind
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.PreviewWave12GReview
import si.goat.mobile.core.UnboundGoatCoreClient
import si.goat.mobile.features.cloudprojects.addproject.AddProjectRouteKeys
import si.goat.mobile.features.cloudprojects.addproject.addProjectRoute
import si.goat.mobile.features.cloudprojects.addproject.registerAddProjectDestinations
import si.goat.mobile.features.reviewdecisions.DecisionInboxEntry
import si.goat.mobile.features.reviewdecisions.DecisionInboxRowCopy
import si.goat.mobile.features.reviewdecisions.registerReviewDecisionsDestinations
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.ui.theme.GoatNativeTheme

/**
 * Tests for Wave 12G rows N7-505 (AddProject receives active machine) and
 * N7-506 (Decisions inbox entry row and summary flow).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w360dp-h800dp-xhdpi")
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
class Wave12GN7RowsTest {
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

    private fun isRowSelected(label: String): Boolean? =
        allWindowNodes().firstOrNull {
            label in it.config.getOrNull(SemanticsProperties.Text).orEmpty().map { s -> s.text } &&
                SemanticsProperties.Selected in it.config
        }?.config?.getOrNull(SemanticsProperties.Selected)

    // --- Row N7-505: AddProject receives active machine ---

    @Test
    fun addProjectRouteHelperBuildsEnvironmentIdParamOnlyWhenProvided() {
        assertEquals(
            GoatRoute.AddProject(GoatRouteParams(mapOf(AddProjectRouteKeys.ENVIRONMENT_ID to "env-mbp"))),
            addProjectRoute("env-mbp"),
        )
        assertEquals(GoatRoute.AddProject(GoatRouteParams.None), addProjectRoute(null))
        assertEquals(GoatRoute.AddProject(GoatRouteParams.None), addProjectRoute("   "))
    }

    @Test
    fun registeredAddProjectDestinationSelectsRequestedMachineAndFallsBackToDefault() {
        val coreClient = PreviewGoatCoreClient()
        val registry = GoatDestinationRegistry().apply {
            registerAddProjectDestinations(coreClient)
        }

        // With explicit environmentId: selects MacBook Pro (env-mbp), not the alphabetical default Mac mini (env-mini).
        val requestedNav = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        assertTrue(
            requestedNav.push(
                GoatRoute.AddProject(
                    GoatRouteParams(mapOf(AddProjectRouteKeys.ENVIRONMENT_ID to "env-mbp")),
                ),
            ),
        )
        mounted({
            GoatNavigationHost(navigator = requestedNav) {}
        }) {
            assertEquals(true, isRowSelected("MacBook Pro"))
            assertEquals(false, isRowSelected("Mac mini"))
            clickByText("Local folder")
            val localRoute = requestedNav.topRoute as GoatRoute.AddProjectLocal
            assertEquals("env-mbp", localRoute.params[AddProjectRouteKeys.ENVIRONMENT_ID])
        }

        // Without environmentId: falls back to the existing default (first sorted connected host, Mac mini / env-mini).
        val defaultNav = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        assertTrue(defaultNav.push(GoatRoute.AddProject()))
        mounted({
            GoatNavigationHost(navigator = defaultNav) {}
        }) {
            assertEquals(true, isRowSelected("Mac mini"))
            assertEquals(false, isRowSelected("MacBook Pro"))
            clickByText("Local folder")
            val localRoute = defaultNav.topRoute as GoatRoute.AddProjectLocal
            assertEquals("env-mini", localRoute.params[AddProjectRouteKeys.ENVIRONMENT_ID])
        }
    }

    // --- Row N7-506: DecisionInboxRow copy, summary derivation, and navigation entry ---

    @Test
    fun decisionInboxRowCopyMatchesRnSemantics() {
        assertNull(DecisionInboxRowCopy.label(DecisionInboxSummary(count = 0, total = 0)))
        assertEquals("1 decision waiting", DecisionInboxRowCopy.label(DecisionInboxSummary(count = 1, total = 1)))
        assertEquals("3 decisions waiting", DecisionInboxRowCopy.label(DecisionInboxSummary(count = 3, total = 4)))
        assertEquals("2 with agents", DecisionInboxRowCopy.label(DecisionInboxSummary(count = 0, total = 2)))
    }

    @Test
    fun decisionInboxSummaryDefaultsToZeroAndPreviewDerivesFromLiveInbox() = runTest {
        assertEquals(
            DecisionInboxSummary(count = 0, total = 0),
            UnboundGoatCoreClient().observeDecisionInboxSummary().value,
        )

        val preview = PreviewWave12GReview()
        assertEquals(DecisionInboxSummary(count = 1, total = 1), preview.observeDecisionInboxSummary().value)

        fun item(id: String, routedToParent: Boolean) = LiveDecisionItem(
            id = id,
            environmentId = "env-studio",
            environmentLabel = "Mac Studio",
            threadId = "thr-1",
            threadTitle = "Release",
            kind = LiveDecisionKind.DECISION,
            title = "Title $id",
            routedToParent = routedToParent,
        )

        preview.updateLiveDecisionInbox(
            LiveDecisionInboxSnapshot(
                items = listOf(
                    item("d1", routedToParent = false),
                    item("d2", routedToParent = true),
                    item("d3", routedToParent = false),
                    item("d4", routedToParent = false),
                ),
            ),
        )
        assertEquals(DecisionInboxSummary(count = 3, total = 4), preview.observeDecisionInboxSummary().value)

        preview.updateLiveDecisionInbox(
            LiveDecisionInboxSnapshot(
                items = listOf(
                    item("p1", routedToParent = true),
                    item("p2", routedToParent = true),
                ),
            ),
        )
        assertEquals(DecisionInboxSummary(count = 0, total = 2), preview.observeDecisionInboxSummary().value)

        preview.answerLiveDecision("env-studio", "p1", "yes")
        assertEquals(DecisionInboxSummary(count = 0, total = 1), preview.observeDecisionInboxSummary().value)

        preview.publishLiveDecisionInbox(CoreValueResult.Failure("offline"))
        assertEquals(DecisionInboxSummary(count = 0, total = 0), preview.observeDecisionInboxSummary().value)
    }

    @Test
    fun decisionInboxEntryShowsLabelOpensDecisionsAndHidesWhenUnregisteredOrEmpty() {
        val summaryFlow = MutableStateFlow(DecisionInboxSummary(count = 2, total = 3))
        val coreClient = DecisionSummaryCoreClient(summaryFlow)
        val registry = GoatDestinationRegistry().apply {
            registerReviewDecisionsDestinations(coreClient)
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})

        mounted({
            GoatNavigationHost(navigator = navigator) {
                DecisionInboxEntry(coreClient = coreClient)
            }
        }) {
            val nodes = allWindowNodes()
            val expected = "2 decisions waiting"
            assertTrue("Expected '$expected', got ${allTexts(nodes)}", expected in allTexts(nodes))
            assertTrue("Expected contentDescription '$expected', got ${allDescriptions(nodes)}", expected in allDescriptions(nodes))
            val buttonNode = nodes.first {
                expected in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() &&
                    SemanticsActions.OnClick in it.config
            }
            assertEquals(Role.Button, buttonNode.config.getOrNull(SemanticsProperties.Role))

            clickByText(expected)
            assertEquals(GoatRoute.Decisions, navigator.topRoute)
            assertEquals(GoatRouteName.Decisions, navigator.topRoute?.name)
        }

        // Hidden when summary is empty.
        val emptyNav = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        mounted({
            GoatNavigationHost(navigator = emptyNav) {
                DecisionInboxEntry(coreClient = UnboundGoatCoreClient())
            }
        }) {
            val texts = allTexts(allWindowNodes())
            assertFalse("Expected empty summary to hide entry, got $texts", texts.any { "decision" in it || "with agents" in it })
        }

        // Hidden when Decisions destination is not registered.
        val unregisteredNav = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
        mounted({
            GoatNavigationHost(navigator = unregisteredNav) {
                DecisionInboxEntry(coreClient = coreClient)
            }
        }) {
            val texts = allTexts(allWindowNodes())
            assertFalse("Expected unregistered Decisions to hide entry, got $texts", texts.any { "decision" in it || "with agents" in it })
        }
    }
}

private class DecisionSummaryCoreClient(
    private val summaryFlow: MutableStateFlow<DecisionInboxSummary>,
    private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
) : GoatCoreClient by base {
    override fun observeDecisionInboxSummary(): StateFlow<DecisionInboxSummary> = summaryFlow.asStateFlow()
}
