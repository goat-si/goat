package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.features.cloudprojects.addproject.AddProjectRouteKeys
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatRoute

/** N8-509: an Add project link keeps its machine (RN Stack.tsx:840-848, AddProjectScreen.tsx:129-166). */
class Wave12GN8AddProjectLinkTest {
    @Test
    fun addProjectLinkCarriesEnvironmentIdToTheRoute() {
        val link = GoatDeepLink.parse("goat2://new/add-project?environmentId=env-mini") as GoatDeepLink.Route
        val route = link.route as GoatRoute.AddProject
        assertEquals("env-mini", route.params[AddProjectRouteKeys.ENVIRONMENT_ID])
    }

    @Test
    fun addProjectLinkWithoutMachineHasNoEnvironmentId() {
        val link = GoatDeepLink.parse("goat2://new/add-project") as GoatDeepLink.Route
        assertEquals(null, (link.route as GoatRoute.AddProject).params[AddProjectRouteKeys.ENVIRONMENT_ID])
    }
}
