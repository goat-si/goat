package si.goat.mobile

import java.util.Locale
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.settings.about.LegalDocumentUrl
import si.goat.mobile.features.settings.pages.SettingsActionEffect
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.diagnostics.SettingsCrashRecord
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsCopy
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsCrashState
import si.goat.mobile.features.settings.diagnostics.SettingsCrashLogSnapshot
import si.goat.mobile.features.settings.diagnostics.SettingsExitKind
import si.goat.mobile.features.settings.diagnostics.SettingsExitRecord
import si.goat.mobile.features.settings.diagnostics.settingsCrashLogOf
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsViewModel
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsEnvironmentKind
import si.goat.mobile.features.settings.about.SettingsLegalCopy
import si.goat.mobile.features.settings.about.SettingsLegalUiState
import si.goat.mobile.features.settings.SettingsLicense
import si.goat.mobile.features.settings.about.SettingsLicenseCatalog
import si.goat.mobile.features.settings.about.SettingsLicenseCopy
import si.goat.mobile.features.settings.about.SettingsLicenseEntry
import si.goat.mobile.features.settings.about.SettingsLicenseManifestSource
import si.goat.mobile.features.settings.about.SettingsLicensesLoadState
import si.goat.mobile.features.settings.about.SettingsLicensesViewModel
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.pages.SettingsPages
import si.goat.mobile.features.settings.SettingsProviderAccount
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.diagnostics.SettingsStartupCrashLogStatus
import si.goat.mobile.preview.SettingsSuiteFixtures
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.registerSettingsSuite
import si.goat.mobile.features.settings.settingsActions
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRoutePresentation

/** Wave 12F2 worker w2 system tests: N3-04/U4-23, N3-05, N3-11 (licenses), N3-03 (system empty states). */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave12F2SystemTest {
    private val dispatcher = StandardTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(dispatcher)
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    @Test
    fun n304DiagnosticsRouteRegisteredAndOpenableFromAbout() = runTest(dispatcher) {
        val registry = GoatDestinationRegistry().apply { registerSettingsSuite(PreviewGoatCoreClient()) }
        assertTrue(registry.isRegistered(GoatRouteName.SettingsDiagnostics))
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        val actions = settingsActions(navigator) {}
        assertTrue(actions.canOpen(SettingsTarget.Diagnostics))
        actions.open(SettingsTarget.Diagnostics)
        advanceUntilIdle()
        assertEquals(listOf(GoatRouteName.SettingsDiagnostics), navigator.stack.map { it.route.name })
    }

    @Test
    fun n306DiagnosticsWithoutCrashSourceIsUnavailableAndBothReportsStillCopy() = runTest(dispatcher) {
        val lines = listOf("env:env-studio thread:thr-demo status=idle replies=2")
        val vm = SettingsDiagnosticsViewModel(
            crashes = null,
            streams = { lines },
            version = "2.0.0",
            build = "42",
            clock = { 1_700_000_000_000L },
        )
        vm.load()
        advanceUntilIdle()
        assertEquals(SettingsDiagnosticsCrashState.Unavailable, vm.uiState.value.crashState)
        assertTrue(vm.uiState.value.canCopyCrashReport)
        assertTrue(vm.uiState.value.canCopyStreamReport)
        assertEquals(lines, vm.uiState.value.streamLines)

        val copied = mutableListOf<String>()
        assertTrue(vm.copyCrashReport { copied += it; true })
        assertTrue(vm.copyStreamReport { copied += it; true })
        assertEquals("Copied", vm.uiState.value.copyCrashLabel)
        assertEquals("Copied", vm.uiState.value.copyStreamLabel)
        assertEquals(
            listOf(
                "GOAT 2.0.0 (42)\nNo startup crashes recorded.",
                "GOAT 2.0.0 (42), copied 2023-11-14T22:13:20.000Z\n\n" + lines.single(),
            ),
            copied,
        )
    }

    @Test
    fun n306FailedCrashReadShowsUnavailableAndKeepsTheStreamReport() = runTest(dispatcher) {
        val vm = SettingsDiagnosticsViewModel(
            crashes = { error("unreadable") },
            streams = { emptyList() },
            version = "2.0.0",
            build = "42",
            clock = { 1_700_000_000_000L },
        )
        vm.load()
        advanceUntilIdle()
        assertEquals(SettingsDiagnosticsCrashState.Unavailable, vm.uiState.value.crashState)
        assertTrue(vm.uiState.value.canCopyCrashReport)
        val copied = mutableListOf<String>()
        assertTrue(vm.copyStreamReport { copied += it; true })
        assertEquals("GOAT 2.0.0 (42), copied 2023-11-14T22:13:20.000Z\n\nNo active thread streams.", copied.single())
    }

    @Test
    fun n306DiagnosticsLoadingEmptyAndRecordStatesMatchRn() = runTest(dispatcher) {
        val gate = CompletableDeferred<SettingsCrashLogSnapshot>()
        val vm = SettingsDiagnosticsViewModel(crashes = { gate.await() }, streams = { emptyList() })
        vm.load()
        runCurrent()
        assertEquals(SettingsDiagnosticsCrashState.Loading, vm.uiState.value.crashState)
        assertFalse(vm.uiState.value.canCopyCrashReport)
        assertTrue(vm.uiState.value.canCopyStreamReport)
        assertEquals("Copy crash report", vm.uiState.value.copyCrashLabel)
        assertEquals("Copy stream report", vm.uiState.value.copyStreamLabel)
        gate.complete(SettingsCrashLogSnapshot())
        advanceUntilIdle()
        val emptyState = vm.uiState.value.crashState as SettingsDiagnosticsCrashState.Empty
        assertEquals("Nothing has closed the app in the last 7 days.", emptyState.detail)

        val record = SettingsCrashRecord(
            timestampMillis = 1_700_000_000_000L,
            timestampLabel = "Nov 14, 2023",
            description = "java.lang.IllegalStateException: boom",
            detail = "App crashed: java.lang.IllegalStateException: boom",
        )
        val formatted = SettingsDiagnosticsCopy.formatCrashReport(listOf(record), "2.0.0", "42")
        assertEquals("GOAT 2.0.0 (42)\n\n--- 2023-11-14T22:13:20.000Z ---\n" + record.detail, formatted)
        val recordsVm = SettingsDiagnosticsViewModel(crashes = { SettingsCrashLogSnapshot(records = listOf(record)) })
        recordsVm.load()
        advanceUntilIdle()
        assertEquals(SettingsDiagnosticsCrashState.Records(listOf(record)), recordsVm.uiState.value.crashState)
        val unreadableVm = SettingsDiagnosticsViewModel(crashes = { SettingsCrashLogSnapshot(recordedLog = false) })
        unreadableVm.load()
        advanceUntilIdle()
        assertEquals(SettingsDiagnosticsCrashState.Unavailable, unreadableVm.uiState.value.crashState)

        assertEquals(
            "Nothing has closed the app in the last 7 days.",
            SettingsDiagnosticsCopy.emptyCrashLogDetail(SettingsStartupCrashLogStatus.DISABLED),
        )
        assertEquals(
            "The system crash history could not be read.",
            SettingsDiagnosticsCopy.emptyCrashLogDetail(SettingsStartupCrashLogStatus.UNREADABLE),
        )
    }

    @Test
    fun n306WithoutAStreamStoreThreadStreamsAndItsCopyRowAreHidden() = runTest(dispatcher) {
        val vm = SettingsDiagnosticsViewModel(crashes = null, streams = null)
        assertFalse(vm.uiState.value.showsThreadStreams)
        assertFalse(vm.uiState.value.canCopyStreamReport)
        assertFalse(vm.copyStreamReport { true })
    }

    @Test
    fun n306AndroidExitHistoryKeepsSevenDaysNewestFirst() {
        val day = 24L * 60 * 60 * 1000
        val now = 30 * day
        val log = settingsCrashLogOf(
            listOf(
                SettingsExitRecord(now - 8 * day, SettingsExitKind.CRASH, "too old"),
                SettingsExitRecord(now - 2 * day, SettingsExitKind.NOT_RESPONDING, null),
                SettingsExitRecord(now - day, SettingsExitKind.CRASH, " java.lang.RuntimeException: x "),
            ),
            now,
            Locale.US,
        )
        assertTrue(log.recordedLog)
        assertEquals(SettingsStartupCrashLogStatus.KEPT, log.startupLog)
        assertEquals(listOf("java.lang.RuntimeException: x", "App not responding"), log.records.map { it.description })
        assertEquals("App crashed: java.lang.RuntimeException: x", log.records.first().detail)
        assertEquals("App not responding", log.records.last().detail)
    }

    @Test
    fun n305LegalModalRegisteredFourLinkPageRemovedAndAboutOrderMatchesRn() = runTest(dispatcher) {
        val registry = GoatDestinationRegistry().apply { registerSettingsSuite(PreviewGoatCoreClient()) }
        assertTrue(registry.isRegistered(GoatRouteName.SettingsLegal))
        assertEquals(GoatRoutePresentation.FullScreenModal, GoatRoute.SettingsLegal.presentation)

        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        val actions = settingsActions(navigator) {}
        assertTrue(actions.canOpen(SettingsTarget.Legal))
        assertTrue(actions.canOpen(SettingsTarget.Page(SettingsRoute.LEGAL)))
        actions.open(SettingsTarget.Page(SettingsRoute.LEGAL))
        advanceUntilIdle()
        assertEquals(listOf(GoatRoute.SettingsLegal), navigator.stack.map { it.route })

        val snapshot = SettingsSuiteFixtures.snapshot()
        val legalPage = SettingsPages.build(SettingsRoute.LEGAL, snapshot, SettingsPageUi())
        assertTrue("Invented 4-link legal page must be deleted", legalPage.sections.isEmpty())

        val about = SettingsPages.build(SettingsRoute.ABOUT, snapshot, SettingsPageUi())
        assertEquals(listOf("App"), about.sections.map { it.title })
        val labels = about.sections.single().controls.map { control ->
            when (control) {
                is SettingsControl.Navigate -> control.label
                is SettingsControl.Action -> control.label
                is SettingsControl.Info -> control.label
                else -> control.id
            }
        }
        assertEquals(
            listOf(
                "Storage on this device",
                "Diagnostics",
                "Open source licenses",
                "Legal",
                "Version",
            ),
            labels,
        )
        val diagnostics = about.sections.single().controls[1] as SettingsControl.Action
        assertEquals(SettingsControlIds.ABOUT_DIAGNOSTICS, diagnostics.id)
        assertEquals(SettingsActionEffect.External(SettingsControlIds.ABOUT_DIAGNOSTICS), diagnostics.effect)
    }

    @Test
    fun n305LegalUrlAllowListAndWebViewStateTransitionsMatchRn() {
        assertEquals(
            listOf("legal/", "privacy-policy/", "terms-of-service/", "security-policy/").map { "https://trygoat.ai/$it" },
            LegalDocumentUrl.ALLOWED_LEGAL_DOCUMENT_URLS,
        )
        assertTrue(LegalDocumentUrl.isLegalDocumentUrl("https://trygoat.ai/legal"))
        assertTrue(LegalDocumentUrl.isLegalDocumentUrl("https://trygoat.ai/privacy-policy/"))
        assertTrue(LegalDocumentUrl.isLegalDocumentUrl("https://trygoat.ai/terms-of-service?ref=app"))
        assertTrue(LegalDocumentUrl.isLegalDocumentUrl("https://trygoat.ai/security-policy#top"))
        assertFalse(LegalDocumentUrl.isLegalDocumentUrl("https://example.com/legal"))
        assertFalse(LegalDocumentUrl.isLegalDocumentUrl("https://goat-si.github.io/goat/legal"))
        assertFalse(LegalDocumentUrl.isLegalDocumentUrl("javascript:alert(1)"))
        assertTrue(LegalDocumentUrl.isAllowedExternalScheme("https://example.com"))
        assertTrue(LegalDocumentUrl.isAllowedExternalScheme("mailto:support@trygoat.ai"))
        assertFalse(LegalDocumentUrl.isAllowedExternalScheme("javascript:alert(1)"))

        var ui = SettingsLegalUiState()
        assertTrue(ui.isInitialLoading)
        assertEquals(LegalDocumentUrl.LEGAL_URL, ui.safeExternalUrl)

        ui = ui.onLoadStart().onLoadProgress(0.4f)
        assertTrue(ui.showProgressStrip)
        ui = ui.onLoadEnd(LegalDocumentUrl.PRIVACY_POLICY_URL)
        assertFalse(ui.isInitialLoading)
        assertFalse(ui.showProgressStrip)
        assertEquals(LegalDocumentUrl.PRIVACY_POLICY_URL, ui.safeExternalUrl)

        // Non-legal HTTP error is ignored; legal HTTP error shows RN status copy.
        ui = ui.onHttpError(500, "https://example.com/other")
        assertEquals(null, ui.loadError)
        ui = ui.onHttpError(503, LegalDocumentUrl.LEGAL_URL)
        assertEquals("The server returned status 503.", ui.loadError)
        assertEquals("Couldn't load Legal", SettingsLegalCopy.errorTitle())

        val retried = ui.retry()
        assertEquals(null, retried.loadError)
        assertEquals(1, retried.reloadKey)
        assertTrue(retried.isInitialLoading)

        val fallbackErr = retried.onError("")
        assertEquals("The page could not be loaded.", fallbackErr.loadError)
    }

    @Test
    fun n311LicenseRoutesRegisteredFlatSearchAndDetailLookupMatchRn() = runTest(dispatcher) {
        val registry = GoatDestinationRegistry().apply { registerSettingsSuite(PreviewGoatCoreClient()) }
        assertTrue(registry.isRegistered(GoatRouteName.SettingsOpenSourceLicenses))
        assertTrue(registry.isRegistered(GoatRouteName.SettingsOpenSourceLicense))

        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        val actions = settingsActions(navigator) {}
        val sampleEntries = listOf(
            SettingsLicenseEntry(
                entryKey = SettingsLicenseCatalog.entryKey("package", "androidx.core:core-ktx", "1.15.0"),
                name = "androidx.core:core-ktx",
                version = "1.15.0",
                license = "Apache-2.0",
                bundles = listOf("android"),
                noticeText = "Apache License, Version 2.0",
                sourceUrl = "https://cs.android.com/androidx/platform/frameworks/support",
            ),
            SettingsLicenseEntry(
                entryKey = SettingsLicenseCatalog.entryKey("package", "org.jetbrains.kotlinx:kotlinx-coroutines-android", "1.9.0"),
                name = "org.jetbrains.kotlinx:kotlinx-coroutines-android",
                version = "1.9.0",
                license = "Apache-2.0",
                bundles = listOf("android"),
                noticeText = "Apache License, Version 2.0",
                sourceUrl = "https://github.com/Kotlin/kotlinx.coroutines",
            ),
        )

        val targetKey = sampleEntries.first().entryKey
        assertTrue(actions.canOpen(SettingsTarget.License(targetKey)))
        actions.open(SettingsTarget.License(targetKey))
        advanceUntilIdle()
        assertEquals(listOf(GoatRoute.SettingsOpenSourceLicense(targetKey)), navigator.stack.map { it.route })

        // Unavailable manifest source -> unavailable state
        val unavailableVm = SettingsLicensesViewModel(SettingsLicenseManifestSource { null })
        unavailableVm.load()
        advanceUntilIdle()
        assertEquals(SettingsLicensesLoadState.Unavailable, unavailableVm.uiState.value.loadState)
        assertEquals(null, unavailableVm.uiState.value.entryFor(targetKey))

        // Real manifest source loads flat entries, filters by multi-term query, and resolves detail
        val vm = SettingsLicensesViewModel(SettingsLicenseManifestSource { sampleEntries })
        vm.load()
        advanceUntilIdle()
        assertTrue(vm.uiState.value.loadState is SettingsLicensesLoadState.Loaded)
        assertEquals(sampleEntries.map { it.name }, vm.uiState.value.filteredEntries.map { it.name })

        vm.setQuery("kotlin coroutines")
        assertEquals(listOf("org.jetbrains.kotlinx:kotlinx-coroutines-android"), vm.uiState.value.filteredEntries.map { it.name })

        vm.setQuery("no-such-package")
        assertTrue(vm.uiState.value.filteredEntries.isEmpty())

        vm.setQuery("")
        val found = vm.uiState.value.entryFor(targetKey)
        assertEquals(sampleEntries.first(), found)
        assertEquals("1.15.0 \u00B7 Apache-2.0 \u00B7 Android", found!!.detailSubtitle)
        assertEquals("https://cs.android.com/androidx/platform/frameworks/support", found.safeSourceUrl)
        assertEquals(null, vm.uiState.value.entryFor("missing-entry-key"))

        assertEquals("Search packages", SettingsLicenseCopy.SEARCH_PLACEHOLDER)
        assertEquals("Search open-source licenses", SettingsLicenseCopy.SEARCH_A11Y)
        assertEquals("Clear package search", SettingsLicenseCopy.CLEAR_SEARCH_A11Y)
        assertEquals("No licenses match that search.", SettingsLicenseCopy.NO_MATCH)
        assertEquals("License notices are unavailable in this build.", SettingsLicenseCopy.BUILD_UNAVAILABLE)
        assertEquals("License notice", SettingsLicenseCopy.DETAIL_TITLE)
        assertEquals("This license notice is unavailable.", SettingsLicenseCopy.NOTICE_UNAVAILABLE)
        assertEquals("Project source", SettingsLicenseCopy.PROJECT_SOURCE)
        assertEquals("Device tools", SettingsLicenseCatalog.localizedBundle("device-tools"))
    }

    @Test
    fun n303SystemEmptyStatesExposeCopyWithoutEmptySectionSuppression() {
        val base = SettingsSuiteFixtures.snapshot()

        // Provider accounts: no connected V1 environment -> empty sections + RN empty copy
        val disconnectedProviders = SettingsPages.build(
            SettingsRoute.PROVIDER_ACCOUNTS,
            base.copy(environments = emptyList(), providers = emptyList()),
            SettingsPageUi(),
        )
        assertTrue(disconnectedProviders.sections.isEmpty())
        assertEquals("No connected environment", disconnectedProviders.emptyTitle)
        assertEquals("Select a connected environment.", disconnectedProviders.emptyDetail)

        // Provider accounts: connected V1 environment with no accounts -> empty sections + RN copy
        val connectedV1 = SettingsEnvironment("v1-1", "Dev Box", SettingsEnvironmentKind.V1, connected = true)
        val connectedEmptyProviders = SettingsPages.build(
            SettingsRoute.PROVIDER_ACCOUNTS,
            base.copy(environments = listOf(connectedV1), providers = emptyList()),
            SettingsPageUi(),
        )
        assertTrue(connectedEmptyProviders.sections.isEmpty())
        assertEquals("Other providers can be configured in web or desktop Settings.", connectedEmptyProviders.emptyTitle)
        assertNull(connectedEmptyProviders.emptyDetail)

        // Provider accounts: connected V1 environment with accounts -> titled section, no empty copy
        val populatedProviders = SettingsPages.build(
            SettingsRoute.PROVIDER_ACCOUNTS,
            base.copy(
                environments = listOf(connectedV1),
                providers = listOf(SettingsProviderAccount("codex", "Codex", "avery@example.com", signedIn = true)),
            ),
            SettingsPageUi(),
        )
        assertEquals(listOf("Dev Box"), populatedProviders.sections.map { it.title })
        assertNull(populatedProviders.emptyTitle)

        // Client storage: empty caches -> RN No cached data copy + disabled Clear caches action + footer
        val emptyStorage = SettingsPages.build(
            SettingsRoute.CLIENT_STORAGE,
            base.copy(caches = emptyList()),
            SettingsPageUi(),
        )
        assertEquals("No cached data", emptyStorage.emptyTitle)
        assertEquals("Offline cache records will appear here after environments are used.", emptyStorage.emptyDetail)
        val actionsSection = emptyStorage.sections.single()
        assertEquals("Actions", actionsSection.title)
        assertEquals(
            "Clearing caches never removes environment connections, credentials, account data, or appearance preferences.",
            actionsSection.footer,
        )
        val clearAll = actionsSection.controls.single() as SettingsControl.Action
        assertEquals("Clear caches", clearAll.label)
        assertFalse(clearAll.enabled)

        // Licenses: empty build vs no search match vs grouped match
        val unavailableLicenses = SettingsPages.build(
            SettingsRoute.OPEN_SOURCE_LICENSES,
            base.copy(licenses = emptyList()),
            SettingsPageUi(),
        )
        assertTrue(unavailableLicenses.sections.isEmpty())
        assertEquals("License notices are unavailable in this build.", unavailableLicenses.emptyTitle)

        val sampleLicenses = listOf(
            SettingsLicense("androidx.core:core-ktx", "Apache-2.0", "AndroidX"),
            SettingsLicense("net.java.dev.jna:jna", "Apache-2.0 OR LGPL-2.1-or-later", "Native"),
        )
        val noMatchLicenses = SettingsPages.build(
            SettingsRoute.OPEN_SOURCE_LICENSES,
            base.copy(licenses = sampleLicenses),
            SettingsPageUi(licenseQuery = "nonexistent-pkg"),
        )
        assertTrue(noMatchLicenses.sections.isEmpty())
        assertEquals("No licenses match that search.", noMatchLicenses.emptyTitle)

        val matchedLicenses = SettingsPages.build(
            SettingsRoute.OPEN_SOURCE_LICENSES,
            base.copy(licenses = sampleLicenses),
            SettingsPageUi(licenseQuery = "jna"),
        )
        assertEquals(listOf("Native"), matchedLicenses.sections.map { it.title })
        assertNull(matchedLicenses.emptyTitle)
    }
}
