package si.goat.mobile.ui.workspace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.features.agentawareness.registerAgentAwarenessDestinations
import si.goat.mobile.features.cloudprojects.addproject.registerAddProjectDestinations
import si.goat.mobile.features.cloudprojects.registerCloudProjectsDestinations
import si.goat.mobile.features.goatbotfull.registerGoatBot
import si.goat.mobile.features.newtask.registerNewTaskDestinations
import si.goat.mobile.features.pullrequests.registerPullRequestDestinations
import si.goat.mobile.features.reviewdecisions.registerReviewDecisionsDestinations
import si.goat.mobile.features.settingssuite.registerSettingsSuite
import si.goat.mobile.features.usage.registerUsageDestinations
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.ui.features.pairing.registerPairingDestinations
import si.goat.mobile.ui.features.thread.ThreadDraftStore

/**
 * [GoatDestinationRegistry.register] replaces an earlier screen for the same route without a warning, so two lanes
 * registering one route would silently drop one of them. Each lane's register call in
 * [registerWorkspaceDestinations] must own a disjoint set of routes.
 */
class WorkspaceDestinationsUniqueRegistrationTest {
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
            "usage" to names { registerUsageDestinations(coreClient) },
            "pull requests" to names { registerPullRequestDestinations(coreClient, ThreadDraftStore()) },
            "settings" to names { registerSettingsSuite(coreClient) },
            "goat bot" to names { registerGoatBot(coreClient) },
            "new task" to names { registerNewTaskDestinations(coreClient) },
            "agent awareness (12G)" to names { registerAgentAwarenessDestinations(coreClient) },
            "review and decisions (12G)" to names { registerReviewDecisionsDestinations(coreClient) },
            "cloud and projects (12G)" to names { registerCloudProjectsDestinations(coreClient) },
            "add project (12G)" to names { registerAddProjectDestinations(coreClient) },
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
            addAll(names { registerUsageDestinations(coreClient) })
            addAll(names { registerPullRequestDestinations(coreClient, ThreadDraftStore()) })
            addAll(names { registerSettingsSuite(coreClient) })
            addAll(names { registerGoatBot(coreClient) })
            addAll(names { registerNewTaskDestinations(coreClient) })
            addAll(names { registerAgentAwarenessDestinations(coreClient) })
            addAll(names { registerReviewDecisionsDestinations(coreClient) })
            addAll(names { registerCloudProjectsDestinations(coreClient) })
            addAll(names { registerAddProjectDestinations(coreClient) })
        }
        assertEquals(expected, all)
        assertTrue(GoatRouteName.Settings in all)
        assertTrue(GoatRouteName.GoatBot in all)
        assertTrue(GoatRouteName.SettingsDecisionInbox in all)
        assertTrue(GoatRouteName.SettingsProjectOverview in all)
    }

    private fun names(block: GoatDestinationRegistry.() -> Unit): Set<GoatRouteName> =
        GoatDestinationRegistry().apply(block).registeredNames
}
