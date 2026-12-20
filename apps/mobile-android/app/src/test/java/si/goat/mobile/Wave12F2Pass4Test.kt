package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.pairing.ConnectHubIntent
import si.goat.mobile.features.settingssuite.SettingsActionEffect
import si.goat.mobile.features.settingssuite.SettingsChecklistStep
import si.goat.mobile.features.settingssuite.SettingsControl
import si.goat.mobile.features.settingssuite.SettingsControlIds
import si.goat.mobile.features.settingssuite.SettingsPage
import si.goat.mobile.features.settingssuite.SettingsPageSection
import si.goat.mobile.features.settingssuite.SettingsRoute
import si.goat.mobile.features.settingssuite.SettingsTarget
import si.goat.mobile.features.settingssuite.SettingsWorkspaceDock
import si.goat.mobile.features.settingssuite.openableChecklistSteps
import si.goat.mobile.features.settingssuite.registerSettingsSuite
import si.goat.mobile.features.settingssuite.renderedSections
import si.goat.mobile.features.settingssuite.settingsActions
import si.goat.mobile.features.settingssuite.settingsHubShowsBack
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.ui.features.pairing.registerPairingDestinations

/** Parity pass 4 rows of lane 12F: N5-303, N5-305 and N5-308. */
class Wave12F2Pass4Test {
    private fun navigator(withPairing: Boolean): GoatNavigator {
        val client = PreviewGoatCoreClient()
        val registry = GoatDestinationRegistry().apply {
            registerSettingsSuite(client)
            if (withPairing) registerPairingDestinations(client)
        }
        return GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
    }

    @Test
    fun n303PairAComputerIsHiddenUntilTheAddEnvironmentPageIsRegistered() {
        val steps = listOf(SettingsChecklistStep.PAIR_MACHINE, SettingsChecklistStep.NOTIFICATIONS)

        val without = openableChecklistSteps(steps, null, settingsActions(navigator(withPairing = false)) {})
        assertEquals(listOf(SettingsChecklistStep.NOTIFICATIONS), without.map { it.first })

        val withPairingNav = navigator(withPairing = true)
        assertTrue(withPairingNav.canOpen(GoatRouteName.SettingsEnvironmentNew))
        val with = openableChecklistSteps(steps, null, settingsActions(withPairingNav) {})
        assertEquals(steps, with.map { it.first })
        assertEquals(SettingsTarget.PairMachine(ConnectHubIntent.HUB), with.first().second)
    }

    @Test
    fun n305SettingsListShowsBackOnlyWhileNoWorkspaceDockIsDrawnAndBackLeavesSettings() {
        assertTrue(settingsHubShowsBack(SettingsWorkspaceDock()))
        assertFalse(settingsHubShowsBack(SettingsWorkspaceDock(visible = true)))

        val nav = navigator(withPairing = false)
        assertTrue(nav.selectSettingsTab())
        assertTrue(nav.isSettingsOpen)
        settingsActions(nav) {}.back()
        assertTrue(nav.stack.isEmpty())
    }

    @Test
    fun n308SectionsWithNoVisibleRowsAndNoFooterAreDroppedWithTheirTitle() {
        val actions = settingsActions(navigator(withPairing = false)) {}
        val pairRow = SettingsControl.Action(
            SettingsControlIds.PAIR_MACHINE,
            "Pair a machine",
            effect = SettingsActionEffect.External(SettingsControlIds.PAIR_MACHINE),
        )
        val page = SettingsPage(
            route = SettingsRoute.HUB_DEVICES,
            title = "Hub devices",
            sections = listOf(
                SettingsPageSection(title = "Devices", controls = emptyList()),
                SettingsPageSection(title = "Pair", controls = listOf(pairRow)),
                SettingsPageSection(title = "Note", footer = "Explains the page.", controls = emptyList()),
                SettingsPageSection(title = "Hub", controls = listOf(SettingsControl.Info("hub", "Hub", "Studio"))),
            ),
            emptyTitle = "No hub devices",
        )
        val drawn = renderedSections(page, actions)
        assertEquals(listOf("Note", "Hub"), drawn.map { it.first.title })
        assertTrue(drawn.first().second.isEmpty())

        val withPairing = settingsActions(navigator(withPairing = true)) {}
        assertEquals(listOf("Pair", "Note", "Hub"), renderedSections(page, withPairing).map { it.first.title })
    }
}
