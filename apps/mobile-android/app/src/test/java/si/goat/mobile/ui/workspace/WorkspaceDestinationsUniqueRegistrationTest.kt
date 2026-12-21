package si.goat.mobile.ui.workspace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.devtools.diff.registerDevToolsDestinations
import si.goat.mobile.features.threads.newtask.registerNewTaskDestinations
import si.goat.mobile.navigation.registerGitNotesMediaDestinations
import si.goat.mobile.features.bots.chat.registerGoatBot
import si.goat.mobile.features.prs.registerPullRequestDestinations
import si.goat.mobile.features.richcontent.registerRichContentDestinations
import si.goat.mobile.features.settings.registerSettingsSuite
import si.goat.mobile.features.usage.registerUsageDestinations
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.features.pairing.flow.registerPairingDestinations
import si.goat.mobile.features.inbox.registerInboxDestinations
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.registerProjectOverviewDestination
import si.goat.mobile.features.threads.detail.registerThreadAgentsForClient
import si.goat.mobile.features.threads.detail.registerThreadSheetDestinations
import si.goat.mobile.navigation.registerWorkspaceDestinations

/**
 * [GoatDestinationRegistry.register] replaces an earlier screen for the same route without a warning, so two lanes
 * registering one route would silently drop one of them. Each lane's register call in
 * [registerWorkspaceDestinations] must own a disjoint set of routes.
 */
class WorkspaceDestinationsUniqueRegistrationTest {
    @Test
    fun decisionsRouteIsReachableFromHomeEntry() {
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(PreviewGoatCoreClient(), ThreadDraftStore(), true) { null }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        assertTrue(registry.isRegistered(GoatRouteName.Decisions))
        assertTrue(navigator.navigate(GoatRoute.Decisions))
        assertEquals(GoatRoute.Decisions, navigator.topRoute)
    }

    @Test
    fun everyLaneRegistersDisjointRoutes() {
        val coreClient = PreviewGoatCoreClient()
        val lanes: Map<String, Set<GoatRouteName>> = linkedMapOf(
            "thread and previews" to setOf(
                GoatRouteName.Thread,
                GoatRouteName.ThreadBrowserPreview,
                GoatRouteName.ThreadDevicePreview,
            ),
            "pairing" to names { registerPairingDestinations(coreClient) },
            "inbox" to names { registerInboxDestinations(coreClient) },
            "usage" to names { registerUsageDestinations(coreClient) },
            "pull requests" to names { registerPullRequestDestinations(coreClient, ThreadDraftStore()) },
            "settings" to names { registerSettingsSuite(coreClient) },
            "goat bot" to names { registerGoatBot(coreClient) },
            "git, notes and media" to names { registerGitNotesMediaDestinations(coreClient) },
            "dev tools" to names { registerDevToolsDestinations(coreClient) },
            "new task" to names { registerNewTaskDestinations(coreClient, ThreadDraftStore()) },
            "rich content" to names { registerRichContentDestinations(coreClient) },
            "thread agents" to names { registerThreadAgentsForClient(coreClient) },
            "thread sheets" to names { registerThreadSheetDestinations(coreClient) },
            "project overview" to names { registerProjectOverviewDestination(coreClient) },
        )
        lanes.forEach { (lane, routes) -> assertTrue("$lane registers no route", routes.isNotEmpty()) }
        val owners = mutableMapOf<GoatRouteName, MutableList<String>>()
        lanes.forEach { (lane, routes) -> routes.forEach { owners.getOrPut(it) { mutableListOf() }.add(lane) } }
        assertEquals(
            "routes registered by more than one lane",
            emptyMap<GoatRouteName, List<String>>(),
            owners.filterValues { it.size > 1 },
        )
    }

    @Test
    fun workspaceRegistryHoldsTheUnionOfEveryLane() {
        val coreClient = PreviewGoatCoreClient()
        val all = names {
            registerWorkspaceDestinations(
                coreClient = coreClient,
                draftStore = ThreadDraftStore(),
                isPreviewDemoActive = true,
                remoteBrowserSource = null,
                devicePreviewSource = null,
                lastOpenedThreadId = { null },
            )
        }
        val expected = buildSet {
            add(GoatRouteName.Thread)
            addAll(names { registerPairingDestinations(coreClient) })
            addAll(names { registerInboxDestinations(coreClient) })
            addAll(names { registerUsageDestinations(coreClient) })
            addAll(names { registerPullRequestDestinations(coreClient, ThreadDraftStore()) })
            addAll(names { registerSettingsSuite(coreClient) })
            addAll(names { registerGoatBot(coreClient) })
            addAll(names { registerGitNotesMediaDestinations(coreClient) })
            addAll(names { registerDevToolsDestinations(coreClient) })
            addAll(names { registerNewTaskDestinations(coreClient, ThreadDraftStore()) })
            addAll(names { registerRichContentDestinations(coreClient) })
            addAll(names { registerThreadAgentsForClient(coreClient) })
            addAll(names { registerThreadSheetDestinations(coreClient) })
            addAll(names { registerProjectOverviewDestination(coreClient) })
        }
        assertEquals(expected, all)
        assertTrue(GoatRouteName.Settings in all)
        assertTrue(GoatRouteName.GoatBot in all)
        // The draft attachment viewer is registered by lane A9 through registerNewTaskAttachmentDestination.
        assertTrue(GoatRouteName.ArtifactViewer in all)
        assertTrue(GoatRouteName.ThreadAttachment in all)
        assertTrue(GoatRouteName.ThreadMcpApp in all)
    }

    private fun names(block: GoatDestinationRegistry.() -> Unit): Set<GoatRouteName> =
        GoatDestinationRegistry().apply(block).registeredNames
}
