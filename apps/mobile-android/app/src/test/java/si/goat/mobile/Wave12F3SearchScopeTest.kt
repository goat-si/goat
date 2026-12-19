package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.pairing.EnvironmentMachineKind
import si.goat.mobile.features.settingssuite.SettingsEnvironment
import si.goat.mobile.features.settingssuite.SettingsEnvironmentKind
import si.goat.mobile.features.settingssuite.SettingsHubSearchBar
import si.goat.mobile.features.settingssuite.SettingsHubSearchBarState
import si.goat.mobile.features.settingssuite.SettingsMachine
import si.goat.mobile.features.settingssuite.SettingsProjectGroup
import si.goat.mobile.features.settingssuite.SettingsScope
import si.goat.mobile.features.settingssuite.SettingsScopeFilter
import si.goat.mobile.features.settingssuite.SettingsScopeMenu
import si.goat.mobile.features.settingssuite.SettingsScopeMenuPanel
import si.goat.mobile.features.settingssuite.SettingsSuiteFixtures
import si.goat.mobile.features.settingssuite.SettingsSuiteLoadState
import si.goat.mobile.features.settingssuite.SettingsSuiteUiState
import si.goat.mobile.features.settingssuite.settingsScopeMenu

/** Parity pass 7 row N8-204: expandable app-bar search toggle and RN-parity scope submenus. */
class Wave12F3SearchScopeTest {
    private fun sampleSnapshot() = SettingsSuiteFixtures.snapshot().copy(
        environments = listOf(
            SettingsEnvironment(
                id = "env-studio",
                label = "Mac Studio (Office)",
                kind = SettingsEnvironmentKind.GOAT2,
                displayUrl = "studio.local",
                connected = true,
                platform = "macos",
            ),
            SettingsEnvironment(
                id = "env-linux",
                label = "cc-03 (Linux Builder)",
                kind = SettingsEnvironmentKind.GOAT2,
                displayUrl = "build.tailnet.ts.net",
                connected = true,
                platform = "linux",
            ),
            SettingsEnvironment(
                id = "env-cloud",
                label = "Cloud Runner",
                kind = SettingsEnvironmentKind.V1,
                displayUrl = "   ",
                connected = true,
            ),
        ),
        machines = listOf(
            SettingsMachine("env-studio", "Mac Studio (Office)", isHub = true, online = true, displayUrl = "studio.local", machineKind = "mac-studio"),
            SettingsMachine("env-linux", "cc-03 (Linux Builder)", isHub = false, online = true, displayUrl = "build.tailnet.ts.net", machineKind = "linux"),
            SettingsMachine("env-cloud", "Cloud Runner", isHub = false, online = true, machineKind = "cloud"),
        ),
        projectGroups = listOf(
            SettingsProjectGroup(key = "proj-core", label = "Core", archived = false),
            SettingsProjectGroup(key = "proj-legacy", label = "Legacy", archived = true),
        ),
    )

    @Test
    fun scopeMenuAllStateMatchesRnCopyCheckmarksSubtitlesAndIcons() {
        val state = SettingsSuiteUiState(
            loadState = SettingsSuiteLoadState.Loaded(sampleSnapshot()),
            scope = SettingsScope(selectedEnvironmentIds = null, selectedProjectKey = null),
        )
        val model = settingsScopeMenu(state)

        assertEquals(SettingsScopeFilter.MENU_TITLE, model.title)
        assertEquals("Filter settings environments and projects", SettingsScopeFilter.A11Y)
        assertEquals("All connected environments", model.allEnvironmentsLabel)
        assertEquals("All environments", model.environmentsSubmenuTitle)
        assertEquals("All projects", model.allProjectsLabel)
        assertEquals("All projects", model.projectsSubmenuTitle)
        assertFalse(model.active)

        // All state: "All connected environments" and every environment are checked.
        assertTrue(model.allEnvironmentsChecked)
        assertEquals(3, model.environments.size)
        assertTrue(model.environments.all { it.checked })

        // Subtitles carry displayUrl (blank becomes null) and machine kinds match RN EnvironmentMachineKind.
        assertEquals("studio.local", model.environments[0].subtitle)
        assertEquals(EnvironmentMachineKind.MAC_STUDIO, model.environments[0].machineKind)
        assertEquals("build.tailnet.ts.net", model.environments[1].subtitle)
        assertEquals(EnvironmentMachineKind.LINUX, model.environments[1].machineKind)
        assertNull(model.environments[2].subtitle)
        assertEquals(EnvironmentMachineKind.CLOUD, model.environments[2].machineKind)

        // Projects: "All projects" checked, individual projects unchecked, archived keeps RN suffix.
        assertTrue(model.allProjectsChecked)
        assertEquals(listOf("Core", "Legacy · Archived"), model.projects.map { it.label })
        assertTrue(model.projects.none { it.checked })
    }

    @Test
    fun scopeMenuSelectedAndNoneEnvironmentStatesUpdateCheckmarksAndActiveFlag() {
        val snapshot = sampleSnapshot()

        val selectedOne = settingsScopeMenu(
            scope = SettingsScope(selectedEnvironmentIds = setOf("env-studio")),
            snapshot = snapshot,
        )
        assertTrue(selectedOne.active)
        assertEquals("1 environment", selectedOne.environmentsSubmenuTitle)
        assertFalse(selectedOne.allEnvironmentsChecked)
        assertEquals(listOf(true, false, false), selectedOne.environments.map { it.checked })

        val selectedTwo = settingsScopeMenu(
            scope = SettingsScope(selectedEnvironmentIds = setOf("env-studio", "env-linux")),
            snapshot = snapshot,
        )
        assertTrue(selectedTwo.active)
        assertEquals("2 environments", selectedTwo.environmentsSubmenuTitle)
        assertFalse(selectedTwo.allEnvironmentsChecked)
        assertEquals(listOf(true, true, false), selectedTwo.environments.map { it.checked })

        val selectedNone = settingsScopeMenu(
            scope = SettingsScope(selectedEnvironmentIds = emptySet()),
            snapshot = snapshot,
        )
        assertTrue(selectedNone.active)
        assertEquals("0 environments", selectedNone.environmentsSubmenuTitle)
        assertFalse(selectedNone.allEnvironmentsChecked)
        assertTrue(selectedNone.environments.none { it.checked })
    }

    @Test
    fun scopeMenuSelectedAndUnavailableProjectsUpdateCheckmarksAndActiveFlag() {
        val snapshot = sampleSnapshot()

        val coreSelected = settingsScopeMenu(
            scope = SettingsScope(selectedProjectKey = "proj-core"),
            snapshot = snapshot,
        )
        assertTrue(coreSelected.active)
        assertEquals("Core", coreSelected.projectsSubmenuTitle)
        assertFalse(coreSelected.allProjectsChecked)
        assertEquals(listOf(true, false), coreSelected.projects.map { it.checked })

        val archivedSelected = settingsScopeMenu(
            scope = SettingsScope(selectedProjectKey = "proj-legacy"),
            snapshot = snapshot,
        )
        assertTrue(archivedSelected.active)
        assertEquals("Legacy · Archived", archivedSelected.projectsSubmenuTitle)
        assertFalse(archivedSelected.allProjectsChecked)
        assertEquals(listOf(false, true), archivedSelected.projects.map { it.checked })

        val missingSelected = settingsScopeMenu(
            scope = SettingsScope(selectedProjectKey = "proj-gone"),
            snapshot = snapshot,
        )
        assertTrue(missingSelected.active)
        assertEquals("Unavailable project", missingSelected.projectsSubmenuTitle)
        assertFalse(missingSelected.allProjectsChecked)
        assertTrue(missingSelected.projects.none { it.checked })
    }

    @Test
    fun scopeMenuInfersMachineKindWhenMachineRecordIsMissing() {
        val snapshot = SettingsSuiteFixtures.snapshot().copy(
            environments = listOf(
                SettingsEnvironment("m1", "MacBook Pro", SettingsEnvironmentKind.GOAT2, displayUrl = "mbp.local"),
                SettingsEnvironment("m2", "Mac mini", SettingsEnvironmentKind.GOAT2, displayUrl = "mini.local"),
                SettingsEnvironment("m3", "Ubuntu Host", SettingsEnvironmentKind.GOAT2, platform = "linux"),
                SettingsEnvironment("m4", "Custom Host", SettingsEnvironmentKind.GOAT2),
            ),
            machines = emptyList(),
        )
        val model = settingsScopeMenu(SettingsScope(), snapshot)
        assertEquals(
            listOf(
                EnvironmentMachineKind.LAPTOP,
                EnvironmentMachineKind.MAC_MINI,
                EnvironmentMachineKind.LINUX,
                EnvironmentMachineKind.SERVER,
            ),
            model.environments.map { it.machineKind },
        )
    }

    @Test
    fun scopeMenuPanelNavigationAndSubmenuEntriesWork() {
        assertEquals(SettingsScopeMenuPanel.ENVIRONMENTS, SettingsScopeMenu.openSubmenu(SettingsScopeMenuPanel.ENVIRONMENTS))
        assertEquals(SettingsScopeMenuPanel.PROJECTS, SettingsScopeMenu.openSubmenu(SettingsScopeMenuPanel.PROJECTS))
        assertEquals(SettingsScopeMenuPanel.ROOT, SettingsScopeMenu.navigateBack(SettingsScopeMenuPanel.ENVIRONMENTS))
        assertEquals(SettingsScopeMenuPanel.ROOT, SettingsScopeMenu.navigateBack(SettingsScopeMenuPanel.PROJECTS))
        assertEquals(SettingsScopeMenuPanel.ROOT, SettingsScopeMenu.navigateBack(SettingsScopeMenuPanel.ROOT))
    }

    @Test
    fun hubSearchToggleStateExpandsKeepsOpenOnClearAndClearsOnClose() {
        assertEquals("Search settings", SettingsHubSearchBar.SEARCH_A11Y)
        assertEquals("Close search", SettingsHubSearchBar.CLOSE_A11Y)

        val initial = SettingsHubSearchBarState()
        assertFalse(initial.isSearching)

        val opened = SettingsHubSearchBar.open(initial)
        assertTrue(opened.expanded)
        assertTrue(opened.isSearching)
        assertEquals("", opened.query)

        val typed = SettingsHubSearchBar.updateQuery(opened, "language")
        assertTrue(typed.expanded)
        assertTrue(typed.isSearching)
        assertEquals("language", typed.query)

        // Clearing the query inside the search field keeps search open (RN SearchField.tsx:63-66).
        val cleared = SettingsHubSearchBar.updateQuery(typed, "")
        assertTrue(cleared.expanded)
        assertTrue(cleared.isSearching)
        assertEquals("", cleared.query)

        // Closing search collapses the app bar and clears any active query (RN AppBar.android.tsx:36-40).
        val closed = SettingsHubSearchBar.close(typed)
        assertFalse(closed.expanded)
        assertFalse(closed.isSearching)
        assertEquals("", closed.query)

        // A pre-populated query keeps the bar in searching mode until closed (RN AppBar.android.tsx:34).
        val restored = SettingsHubSearchBarState(expanded = false, query = "memory")
        assertTrue(restored.isSearching)
        val closedRestored = SettingsHubSearchBar.close(restored)
        assertFalse(closedRestored.isSearching)
        assertEquals("", closedRestored.query)
    }
}
