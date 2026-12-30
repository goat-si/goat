package si.goat.mobile

import android.os.Looper
import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import kotlinx.coroutines.CompletableDeferred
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
import si.goat.mobile.features.library.projects.CloudAndProjectsViewModel
import si.goat.mobile.features.library.projects.CloudProjectsRepository
import si.goat.mobile.features.library.projects.PreviewCloudProjectsRepository
import si.goat.mobile.features.library.projects.CheckoutKey
import si.goat.mobile.features.library.projects.ProjectThreadRef
import si.goat.mobile.features.inbox.DecisionEnvironment
import si.goat.mobile.features.inbox.DecisionHistoryPage
import si.goat.mobile.features.inbox.DecisionHistoryQuery
import si.goat.mobile.features.inbox.DecisionHistoryScreen
import si.goat.mobile.features.inbox.PreviewReviewDecisionsRepository
import si.goat.mobile.features.prs.review.ReviewAndDecisionsViewModel
import si.goat.mobile.features.inbox.ReviewDecisionsRepository
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.app.MainActivity
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatDestinationRegistry
import androidx.compose.runtime.CompositionLocalProvider

/** apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:61-240. */
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi")
class Wave12GDecisionHistoryTest {
    private val sample = PreviewReviewDecisionsRepository.samplePage().items.single()
    private val replies = mutableListOf<CompletableDeferred<Result<DecisionHistoryPage>>>()
    private val queries = mutableListOf<DecisionHistoryQuery>()
    private lateinit var root: RootForTest
    private var pairRequests = 0

    @Before
    fun useAndroidMain() {
        Dispatchers.resetMain()
    }

    private fun idle() = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(500))

    private fun nodes(): List<SemanticsNode> {
        fun collect(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::collect)
        return collect(root.semanticsOwner.rootSemanticsNode)
    }

    private fun SemanticsNode.labels() = config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
    private fun labels() = nodes().flatMap { it.labels() }

    private fun mounted(
        paired: List<String> = listOf("studio"),
        connected: List<String> = paired,
        verify: (ReviewAndDecisionsViewModel) -> Unit,
    ) {
        val repository = object : ReviewDecisionsRepository {
            override suspend fun loadDecisions(query: DecisionHistoryQuery): Result<DecisionHistoryPage> {
                queries += query
                val reply = CompletableDeferred<Result<DecisionHistoryPage>>()
                replies += reply
                return reply.await()
            }
        }
        val vm = ReviewAndDecisionsViewModel(
            repository,
            paired.map { DecisionEnvironment("env-$it", it, connected = it in connected) },
        )
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
        try {
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        DecisionHistoryScreen(vm, onBack = {}, onPairMachine = { pairRequests++ })
                    }
                }
            }
            idle()
            verify(vm)
        } finally {
            replies.forEach { it.cancel() }
            controller.pause().stop().destroy()
            idle()
        }
    }

    @Test
    fun reconnectWithinOneFrameStillLoadsTheReplacementSection() = mounted { vm ->
        val studio = DecisionEnvironment("env-studio", "studio")
        vm.setHistoryEnvironments(listOf(studio.copy(connected = false)))
        vm.setHistoryEnvironments(listOf(studio))
        idle()
        assertEquals(2, queries.size)
        replies.last().complete(Result.success(DecisionHistoryPage(listOf(sample))))
        replies.first().complete(Result.failure(IllegalStateException()))
        idle()
        assertTrue(sample.title in labels())
        assertFalse("Could not load decisions. Try Refresh." in labels())
    }

    @Test
    fun deselectingAllAndReconnectingOnlyLoadsNewlySelectedMachines() = mounted(
        paired = listOf("studio", "mini"), connected = listOf("studio"),
    ) { vm ->
        vm.toggleHistoryEnvironment("env-studio")
        idle()
        assertTrue("Decisions show here when a paired machine is connected." in labels())
        vm.setHistoryEnvironments(listOf(DecisionEnvironment("env-studio", "studio"), DecisionEnvironment("env-mini", "mini")))
        idle()
        assertEquals(listOf("env-studio", "env-mini"), queries.map { it.environmentId })
        vm.selectAllHistoryEnvironments()
        idle()
        assertEquals(listOf("env-studio", "env-mini", "env-studio"), queries.map { it.environmentId })
        replies[0].complete(Result.failure(IllegalStateException()))
        replies[2].complete(Result.success(DecisionHistoryPage(listOf(sample))))
        replies[1].complete(Result.success(DecisionHistoryPage(listOf(sample.copy(environmentId = null)))))
        idle()
        assertFalse("Could not load decisions. Try Refresh." in labels())
        assertEquals(2, labels().count { it == sample.title })
    }

    /** apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:242-284. */
    @Test
    fun olderThreadLookupCannotReplaceOrClearNewerRemovalPlan() {
        for (failure in listOf(false, true)) {
            val first = CompletableDeferred<Result<Pair<List<ProjectThreadRef>, Int?>>>()
            val repository = object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
                var calls = 0
                override suspend fun projectThreads(groupId: String, members: Set<CheckoutKey>): Result<Pair<List<ProjectThreadRef>, Int?>> {
                    calls++
                    return if (calls == 1) first.await() else Result.success(emptyList<ProjectThreadRef>() to 0)
                }
            }
            val vm = CloudAndProjectsViewModel(repository)
            vm.loadProjects()
            vm.requestRemoval("group-goat", CheckoutKey("env-mbp", "proj-mbp"))
            vm.requestRemoval("group-goat", CheckoutKey("env-mini", "proj-mini"))
            idle()
            assertEquals(2, repository.calls)
            assertEquals("proj-mini", vm.uiState.value.pendingRemoval?.members?.single()?.projectId)
            first.complete(if (failure) Result.failure(IllegalStateException()) else Result.success(emptyList<ProjectThreadRef>() to 0))
            idle()
            assertEquals("proj-mini", vm.uiState.value.pendingRemoval?.members?.single()?.projectId)
            assertNull(vm.uiState.value.alert)
        }
    }
}
