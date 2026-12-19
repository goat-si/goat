package si.goat.mobile.navigation

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.ui.workspace.WorkspaceTab

/** RN link parsing and the Android link actions (lib/appLinking.ts, App.tsx:231-257). */
class GoatDeepLinkTest {
    private fun navigator(vararg missing: GoatRouteName): GoatNavigator {
        val registry = GoatDestinationRegistry()
        GoatRouteName.entries.filter { it !in missing }.forEach { registry.register(it) { } }
        return GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = { })
    }

    @Test
    fun tabLinksOnEverySchemeSelectTheTab() {
        assertEquals(GoatDeepLink.Tab(WorkspaceTab.INBOX), GoatDeepLink.parse("goat2://inbox"))
        assertEquals(GoatDeepLink.Tab(WorkspaceTab.THREADS), GoatDeepLink.parse("goat2-dev://threads/"))
        assertEquals(GoatDeepLink.Tab(WorkspaceTab.LIBRARY), GoatDeepLink.parse("goat2-preview:///Library"))
        assertEquals(GoatDeepLink.Tab(WorkspaceTab.BOTS), GoatDeepLink.parse("goat2://bots?x=1"))
        assertNull(GoatDeepLink.parse("https://goat.si/inbox"))
        assertNull(GoatDeepLink.parse("goat2-native://inbox"))
    }

    @Test
    fun aWarmTabLinkClearsEverythingAboveHome() {
        val nav = navigator()
        nav.selectDetail(GoatRoute.GoatBot())
        nav.navigate(GoatRoute.ConnectionsNew())
        assertTrue(nav.open("goat2://library"))
        assertTrue(nav.stack.isEmpty())
        assertEquals(WorkspaceTab.LIBRARY, nav.selectedTab)
    }

    @Test
    fun threadLinksOpenTheThreadAndIncompleteOnesLandOnThreads() {
        assertEquals(
            GoatDeepLink.Detail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env 1", "t-9")))),
            GoatDeepLink.parse("goat2://threads/env%201/t-9"),
        )
        assertEquals(GoatDeepLink.Tab(WorkspaceTab.THREADS), GoatDeepLink.parse("goat2://threads/env-1"))
        assertEquals(GoatDeepLink.Tab(WorkspaceTab.THREADS), GoatDeepLink.parse("goat2://threads//t-9"))
        val nav = navigator()
        nav.navigate(GoatRoute.PullRequests)
        assertTrue(nav.open("goat2://threads/env-1/t-9"))
        assertEquals(listOf(GoatRouteName.Thread), nav.stack.map { it.route.name })
        assertEquals(WorkspaceTab.THREADS, nav.selectedTab)
    }

    @Test
    fun threadToolLinksBindTheirParams() {
        val ref = GoatThreadRef("env-1", "t-9")
        assertEquals(GoatDeepLink.Route(GoatRoute.GitCommit(ref)), GoatDeepLink.parse("goat2://threads/env-1/t-9/git/commit"))
        assertEquals(
            GoatDeepLink.Route(GoatRoute.ThreadFile(GoatFilesScope("env-1", "t-9"), listOf("src", "a b.kt"), line = 12)),
            GoatDeepLink.parse("goat2://threads/env-1/t-9/files/src/a%20b.kt?line=12"),
        )
        assertEquals(
            GoatDeepLink.Route(GoatRoute.GitConfirm(ref, "push")),
            GoatDeepLink.parse("goat2://threads/env-1/t-9/git-confirm?confirmAction=push"),
        )
    }

    @Test
    fun draftLinksDropTheCheckoutAndOpenTheLinkedDraftScreen() {
        val bare = GoatDeepLink.parse("goat2://new/draft?environmentId=e&projectId=p&branch=main&worktreePath=/w&prompt=hi")
        bare as GoatDeepLink.Draft
        assertEquals("e", bare.draft.environmentId)
        assertEquals("p", bare.draft.projectId)
        assertEquals(mapOf("prompt" to "hi"), bare.draft.extras)
        assertNull(bare.then)
        val withScreen = GoatDeepLink.parse("goat2://new/draft/branch") as GoatDeepLink.Draft
        assertEquals(GoatRoute.NewTaskBranch, withScreen.then)
        val nav = navigator()
        assertTrue(nav.open(withScreen))
        assertEquals(listOf(GoatRouteName.Thread, GoatRouteName.NewTaskBranch), nav.stack.map { it.route.name })
    }

    @Test
    fun aDraftLinkWhoseDraftScreenIsUnregisteredOpensNothing() {
        val nav = navigator(GoatRouteName.NewTaskBranch)
        assertFalse(nav.open("goat2://new/draft/branch"))
        assertTrue(nav.stack.isEmpty())
    }

    @Test
    fun settingsLinksResetToTheListAndPage() {
        assertEquals(GoatDeepLink.SettingsTab, GoatDeepLink.parse("goat2://settings"))
        val nav = navigator()
        nav.selectDetail(GoatRoute.GoatBot())
        assertTrue(nav.open("goat2://settings/usage"))
        assertEquals(listOf(GoatRouteName.Settings, GoatRouteName.SettingsUsage), nav.stack.map { it.route.name })
        assertTrue(nav.open("goat2://settings"))
        assertEquals(listOf(GoatRouteName.Settings), nav.stack.map { it.route.name })
        assertEquals(
            GoatDeepLink.SettingsPage(GoatRoute.SettingsEnvironmentDetail("env-1")),
            GoatDeepLink.parse("goat2://settings/environments/env-1"),
        )
    }

    @Test
    fun linksRnFiltersOpenNothing() {
        for (url in listOf(
            "goat2://", "goat2:///", "goat2://approve/abc", "goat2://mesh-join?x=1", "goat2://web-login",
            "goat2://oauth/callback?state=s", "goat2://expo-development-client/?url=x", "goat2://settings/auth",
            "goat2://no-such-route",
        )) {
            assertNull(url, GoatDeepLink.parse(url))
        }
    }

    @Test
    fun pairingLinksIgnoreTargetFieldsAndAskForANewMachine() {
        val link = GoatDeepLink.parse("goat2://pair?code=abc&intent=replace&routeFor=x&replaceEnvironmentId=e")
        assertEquals(
            GoatDeepLink.Route(GoatRoute.Pair(GoatRouteParams(mapOf("code" to "abc", "intent" to "add-server")))),
            link,
        )
    }

    @Test
    fun aPairingLinkWhileThePairingFormIsOpenRefillsIt() {
        val nav = navigator()
        nav.open("goat2://pair?code=one")
        val key = nav.stack.single().key
        nav.open("goat2://connections/new?code=two")
        nav.open("goat2://connections/new?code=three")
        val top = nav.stack.single()
        assertEquals(key, top.key)
        assertEquals(GoatRouteName.Pair, top.route.name)
        val params = (top.route as GoatRoute.Pair).params
        assertEquals("three", params["code"])
        assertEquals("add-server", params["intent"])
        val first = nav.stack.single().route.pairingParams()["linkDelivery"]!!.toInt()
        nav.open("goat2://pair?code=four")
        assertEquals(first + 1, nav.stack.single().route.pairingParams()["linkDelivery"]!!.toInt())
    }

    @Test
    fun otherLinksOpenWithTheirPresentation() {
        val nav = navigator()
        assertTrue(nav.open("goat2://pull-requests"))
        assertTrue(nav.open("goat2://threads/env-1/t-1/git"))
        assertEquals(listOf(GoatRouteName.PullRequests, GoatRouteName.GitOverview), nav.stack.map { it.route.name })
        assertEquals(
            GoatDeepLink.Detail(GoatRoute.PullRequest("e", "p", "goat", 12)),
            GoatDeepLink.parse("goat2://pull-requests/e/p/goat/12"),
        )
        assertNull(GoatDeepLink.parse("goat2://pull-requests/e/p/goat/twelve"))
        assertEquals(GoatDeepLink.Detail(GoatRoute.GoatBot("b1", "e1")), GoatDeepLink.parse("goat2://bot?botId=b1&rosterEnvironmentId=e1"))
    }
}
