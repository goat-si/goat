package si.goat.mobile.features.artifacts

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Test
import si.goat.mobile.navigation.GoatLinkMatcher
import si.goat.mobile.navigation.GoatRoute

/** P0-12: artifact viewer links never expose a raw machine id as the display machine label. */
class ArtifactViewerCopyTest {
    @Test
    fun aLinkWithoutAMachineNameCarriesNoMachineIdAsItsName() {
        val match = GoatLinkMatcher.match(listOf("artifacts", "3c8c75d1-921f-40c9-9642-4a7c436875bf", "art_9"))
        assertNotNull(match)
        val route = GoatLinkMatcher.route(match!!, emptyMap()) as GoatRoute.ArtifactViewer
        val args = parseArtifactViewerRoute(route)!!
        assertEquals("3c8c75d1-921f-40c9-9642-4a7c436875bf", args.environmentId)
        assertNotEquals(args.environmentId, args.machineLabel)

        val named = GoatLinkMatcher.route(match, mapOf("machineLabel" to "Mac Studio")) as GoatRoute.ArtifactViewer
        assertEquals("Mac Studio", parseArtifactViewerRoute(named)!!.machineLabel)
    }
}
