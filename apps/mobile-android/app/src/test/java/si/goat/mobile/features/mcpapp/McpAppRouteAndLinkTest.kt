package si.goat.mobile.features.mcpapp

import java.net.URLEncoder
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.open

class McpAppRouteAndLinkTest {
    private fun navigator(): GoatNavigator {
        val registry = GoatDestinationRegistry()
        GoatRouteName.entries.forEach { registry.register(it) { } }
        return GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = { })
    }

    @Test
    fun threadMcpAppRouteDefaultsOptionalParamsToNull() {
        val ref = GoatThreadRef("env-1", "thread-source")
        val route = GoatRoute.ThreadMcpApp(ref = ref, itemId = "item-1")
        assertEquals(ref, route.ref)
        assertEquals(ref, route.threadRef)
        assertEquals("item-1", route.itemId)
        assertNull(route.conversationThreadId)
        assertNull(route.revision)
        assertEquals(GoatRouteName.ThreadMcpApp, route.name)
    }

    @Test
    fun threadMcpAppRouteCarriesConversationThreadIdAndRevision() {
        val ref = GoatThreadRef("env-1", "thread-source")
        val route = GoatRoute.ThreadMcpApp(
            ref = ref,
            itemId = "item-9",
            conversationThreadId = "thread-fork",
            revision = "rev-42",
        )
        assertEquals("env-1", route.ref.environmentId)
        assertEquals("thread-source", route.ref.threadId)
        assertEquals("item-9", route.itemId)
        assertEquals("thread-fork", route.conversationThreadId)
        assertEquals("rev-42", route.revision)
    }

    @Test
    fun threadMcpAppDeepLinkParsesConversationThreadIdAndRevisionFromQuery() {
        val parsed = GoatDeepLink.parse(
            "goat2://threads/env-1/t-source/apps/item-7?conversationThreadId=t-fork&revision=rev-3",
        )
        val expected = GoatRoute.ThreadMcpApp(
            ref = GoatThreadRef("env-1", "t-source"),
            itemId = "item-7",
            conversationThreadId = "t-fork",
            revision = "rev-3",
        )
        assertEquals(GoatDeepLink.Route(expected), parsed)
    }

    @Test
    fun threadMcpAppDeepLinkLeavesOptionalParamsNullWhenOmitted() {
        val parsed = GoatDeepLink.parse("goat2://threads/env-1/t-source/apps/item-7")
        val expected = GoatRoute.ThreadMcpApp(
            ref = GoatThreadRef("env-1", "t-source"),
            itemId = "item-7",
            conversationThreadId = null,
            revision = null,
        )
        assertEquals(GoatDeepLink.Route(expected), parsed)
    }

    @Test
    fun threadMcpAppDeepLinkRoundTripsEncodedParamsThroughNavigator() {
        val original = GoatRoute.ThreadMcpApp(
            ref = GoatThreadRef("env 1", "t+source"),
            itemId = "item:7",
            conversationThreadId = "t fork/2",
            revision = "rev=3&v=1",
        )
        val encodedEnv = original.ref.environmentId.replace(" ", "%20")
        val encodedThread = original.ref.threadId
        val encodedItem = URLEncoder.encode(original.itemId, "UTF-8")
        val encodedConv = URLEncoder.encode(original.conversationThreadId!!, "UTF-8")
        val encodedRev = URLEncoder.encode(original.revision!!, "UTF-8")
        val url = "goat2-dev://threads/$encodedEnv/$encodedThread/apps/$encodedItem" +
            "?conversationThreadId=$encodedConv&revision=$encodedRev"

        val parsed = GoatDeepLink.parse(url)
        assertEquals(GoatDeepLink.Route(original), parsed)

        val nav = navigator()
        assertTrue(nav.open(url))
        assertEquals(original, nav.topRoute)
    }
}
