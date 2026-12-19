package si.goat.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.isActive
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import androidx.lifecycle.viewModelScope
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.UnboundGoatCoreClient
import si.goat.mobile.features.goatbotfull.GoatBotViewModelHolder
import si.goat.mobile.features.goatbotfull.UnconfiguredGoatBotFullService
import si.goat.mobile.features.goatbotfull.registerGoatBot
import si.goat.mobile.features.settingssuite.SettingsHubRow
import si.goat.mobile.features.settingssuite.SettingsRoute
import si.goat.mobile.features.settingssuite.SettingsSuiteRoutes
import si.goat.mobile.features.settingssuite.SettingsSuiteViewModelHolder
import si.goat.mobile.features.settingssuite.SettingsTarget
import si.goat.mobile.features.settingssuite.UnconfiguredSettingsSuiteService
import si.goat.mobile.features.settingssuite.hubTarget
import si.goat.mobile.features.settingssuite.registerSettingsSuite
import si.goat.mobile.features.settingssuite.settingsActions
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName

/** Wave 12F follow-up: Settings and GoatBot are reachable through lane A1's navigator (N3-01, N3-02, N2-09). */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave12F2SettingsNavigationTest {
    private val dispatcher = StandardTestDispatcher()

    @Before fun setUp() { Dispatchers.setMain(dispatcher) }

    @After fun tearDown() { Dispatchers.resetMain() }

    private fun navigatorWith(vararg names: GoatRouteName): GoatNavigator {
        val registry = GoatDestinationRegistry()
        names.forEach { name -> registry.register(name) {} }
        return GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
    }

    @Test
    fun everySettingsPageMapsToItsRnRoute() {
        SettingsRoute.entries.filter { it != SettingsRoute.LEGAL }.forEach { page ->
            val route = SettingsSuiteRoutes.goatRoute(SettingsTarget.Page(page))
            assertTrue("$page has a route", route is GoatRoute.SettingsPage)
            assertEquals(page, SettingsSuiteRoutes.routeOf(route!!.name))
        }
        assertEquals(GoatRoute.SettingsLegal, SettingsSuiteRoutes.goatRoute(SettingsTarget.Page(SettingsRoute.LEGAL)))
        assertEquals(GoatRouteName.SettingsOrganization, SettingsSuiteRoutes.nameOf(SettingsRoute.PROJECT_GROUPING))
        assertEquals(SettingsRoute.PROJECT_GROUPING, SettingsSuiteRoutes.routeOf(GoatRouteName.SettingsProjectGrouping))
    }

    @Test
    fun registrationCoversTheListEveryBuiltPageAndGoatBot() {
        val registry = GoatDestinationRegistry().apply {
            registerSettingsSuite(PreviewGoatCoreClient())
            registerGoatBot(PreviewGoatCoreClient())
        }
        val twelveG = setOf(SettingsRoute.DECISION_INBOX, SettingsRoute.PROJECT_OVERVIEW)
        val expected = SettingsRoute.entries.filter { it != SettingsRoute.LEGAL && it !in twelveG }.map(SettingsSuiteRoutes::nameOf) +
            listOf(GoatRouteName.Settings, GoatRouteName.SettingsProjectGrouping, GoatRouteName.GoatBot)
        expected.forEach { assertTrue("$it registered", registry.isRegistered(it)) }
        assertTrue("Legal modal is registered", registry.isRegistered(GoatRouteName.SettingsLegal))
        // N5-304: lane 12G owns these two pages; registering them here would overwrite its screens.
        assertFalse(registry.isRegistered(GoatRouteName.SettingsDecisionInbox))
        assertFalse(registry.isRegistered(GoatRouteName.SettingsProjectOverview))
        // Each name is registered once: the generic page loop skips the pages with their own screen.
        assertFalse(si.goat.mobile.features.settingssuite.REGISTERED_PAGES.contains(SettingsRoute.OPEN_SOURCE_LICENSES))
        assertFalse(registry.isRegistered(GoatRouteName.SettingsUsage))
    }

    @Test
    fun pagesPushAndBackPopsOneRouteAtATime() {
        val navigator = navigatorWith(GoatRouteName.Settings, GoatRouteName.SettingsAccount, GoatRouteName.SettingsAccountDelete)
        val actions = settingsActions(navigator) {}
        assertTrue(navigator.openSettings(checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsAccount))))
        actions.open(SettingsTarget.Page(SettingsRoute.ACCOUNT_DELETE))
        assertEquals(
            listOf(GoatRouteName.Settings, GoatRouteName.SettingsAccount, GoatRouteName.SettingsAccountDelete),
            navigator.stack.map { it.route.name },
        )
        actions.back()
        assertEquals(listOf(GoatRouteName.Settings, GoatRouteName.SettingsAccount), navigator.stack.map { it.route.name })
        actions.back()
        assertEquals(listOf(GoatRouteName.Settings), navigator.stack.map { it.route.name })
        assertTrue(navigator.isSettingsOpen)
        actions.back()
        assertTrue(navigator.stack.isEmpty())
    }

    @Test
    fun unregisteredTargetsCannotOpenAndOpeningThemDoesNothing() {
        val navigator = navigatorWith(GoatRouteName.Settings, GoatRouteName.SettingsAbout)
        val actions = settingsActions(navigator) {}
        assertTrue(actions.canOpen(SettingsTarget.Page(SettingsRoute.ABOUT)))
        assertFalse(actions.canOpen(SettingsTarget.Diagnostics))
        assertFalse(actions.canOpen(SettingsTarget.Legal))
        assertFalse(actions.canOpen(SettingsTarget.PairMachine()))
        actions.open(SettingsTarget.Diagnostics)
        assertTrue(navigator.stack.isEmpty())
        val urls = mutableListOf<String>()
        settingsActions(navigator) { urls += it }.open(SettingsTarget.Url("https://tailscale.com/kb/1017/install"))
        assertEquals(listOf("https://tailscale.com/kb/1017/install"), urls)
    }

    @Test
    fun memoryRowsOpenTheirHostsMemoryPage() {
        val row = SettingsHubRow(id = "memory-env-studio", label = "Memory \u00b7 Mac Studio (Office)", route = SettingsRoute.MEMORY)
        val target = hubTarget(row)
        assertEquals(SettingsTarget.Page(SettingsRoute.MEMORY, "env-studio"), target)
        val route = checkNotNull(SettingsSuiteRoutes.goatRoute(target!!))
        assertEquals(GoatRouteName.SettingsMemory, route.name)
        assertEquals("env-studio", SettingsSuiteRoutes.environmentIdOf(route))
    }

    @Test
    fun coreClientServesSettingsAndOneServicePerBot() {
        val preview = PreviewGoatCoreClient()
        assertSame(preview.settingsSuite, preview.settingsSuite)
        assertSame(preview.goatBotFull(null, null), preview.goatBotFull(null, null))
        assertNotSame(preview.goatBotFull(null, null), preview.goatBotFull("bot-docs", "env-1"))
        val unbound = UnboundGoatCoreClient()
        assertTrue(unbound.settingsSuite is UnconfiguredSettingsSuiteService)
        assertTrue(unbound.goatBotFull("bot-docs", "env-1") is UnconfiguredGoatBotFullService)
    }

    @Test
    fun settingsViewModelIsSharedPerClientAndReplacedWithTheClient() {
        val holder = SettingsSuiteViewModelHolder()
        val first = PreviewGoatCoreClient()
        val model = holder.forClient(first)
        assertSame(model, holder.forClient(first))
        val next = holder.forClient(PreviewGoatCoreClient())
        assertNotSame(model, next)
        assertFalse("the old client's model is cleared", model.viewModelScope.isActive)
        assertTrue(next.viewModelScope.isActive)
    }

    @Test
    fun aboutPageHasNoAppUpdateRows() {
        // Owner ruling: RN's "Check for app updates" / "Install app update" rows are not ported (U4-24 exception).
        val page = si.goat.mobile.features.settingssuite.SettingsPages.build(
            SettingsRoute.ABOUT,
            si.goat.mobile.features.settingssuite.SettingsSuiteFixtures.snapshot(),
            si.goat.mobile.features.settingssuite.SettingsSuiteUiState().pageUi(),
        )
        val rendered = page.sections.flatMap { it.controls }.joinToString(separator = " | ")
        assertFalse(rendered.contains("Check for app updates"))
        assertFalse(rendered.contains("Install app update"))
        assertFalse(rendered.contains("label=Updates,"))
        assertFalse(rendered.contains("about.update"))
        assertFalse(rendered.contains("about.checkUpdates"))
    }

    @Test
    fun goatBotViewModelsAreKeptPerBot() {
        val holder = GoatBotViewModelHolder()
        val client = PreviewGoatCoreClient()
        val goat = holder.forBot(client, null, null)
        assertSame(goat, holder.forBot(client, null, null))
        val member = holder.forBot(client, "bot-docs", "env-1")
        assertNotSame(goat, member)
        holder.forBot(PreviewGoatCoreClient(), null, null)
        assertFalse(goat.viewModelScope.isActive)
        assertFalse(member.viewModelScope.isActive)
    }
}

