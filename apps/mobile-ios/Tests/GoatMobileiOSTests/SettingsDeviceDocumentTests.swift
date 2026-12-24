import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings device documents")
struct SettingsDeviceDocumentTests {
    @Test func legalDocumentAllowsOnlyTheMarketingDocuments() {
        let legal = LegalDocumentURL.legal
        #expect(LegalDocumentURL.isAllowed(legal))
        #expect(LegalDocumentURL.isAllowed(LegalDocumentURL.privacy))
        #expect(LegalDocumentURL.isAllowed(LegalDocumentURL.terms))
        #expect(LegalDocumentURL.isAllowed(LegalDocumentURL.security))
        #expect(LegalDocumentURL.isAllowed(URL(string: "https://trygoat.ai/legal")!))
        #expect(LegalDocumentURL.isAllowed(URL(string: legal.absoluteString + "?from=app")!))
        #expect(LegalDocumentURL.isAllowed(URL(string: "https://example.com/legal")!) == false)
        #expect(LegalDocumentURL.isAllowed(URL(string: "https://goat-si.github.io/goat/legal")!) == false)
        #expect(legal.absoluteString == "https://trygoat.ai/legal/")
        #expect(LegalDocumentURL.privacy.absoluteString == "https://trygoat.ai/privacy-policy/")
        #expect(LegalDocumentURL.terms.absoluteString == "https://trygoat.ai/terms-of-service/")
        #expect(LegalDocumentURL.security.absoluteString == "https://trygoat.ai/security-policy/")
    }

    @Test func legalLoadFailureOffersRetryAndTheBrowser() {
        let opened = Opened()
        let model = SettingsLegalViewModel(onClose: { opened.close() }, onOpenURL: { opened.url($0) })
        #expect(model.documentName == "Legal")
        #expect(model.closeAccessibilityLabel == "Close legal document")
        #expect(model.externalAccessibilityLabel == "Open legal documents in external browser")
        #expect(model.tryAgainTitle == "Try again")
        #expect(model.openInBrowserTitle == "Open in browser")
        let outsider = URL(string: "https://example.com/elsewhere")!
        #expect(model.shouldStartLoad(LegalDocumentURL.legal))
        #expect(opened.urls.isEmpty)
        #expect(model.shouldStartLoad(outsider) == false)
        #expect(opened.urls == [outsider])
        model.loadStarted()
        #expect(model.progress == 0.05)
        #expect(model.showsProgress)
        model.loadFailed(description: "")
        #expect(model.errorTitle == "Couldn't load Legal")
        #expect(model.errorDetail == "The page could not be loaded.")
        #expect(model.showsProgress == false)
        model.tryAgain()
        #expect(model.errorDetail == nil)
        #expect(model.reloadGeneration == 1)
        model.loadHTTPError(status: 500, url: outsider)
        #expect(model.errorDetail == nil)
        model.loadHTTPError(status: 404, url: LegalDocumentURL.legal)
        #expect(model.errorDetail == "The server returned status 404.")
        model.openInBrowser()
        #expect(opened.urls.last == LegalDocumentURL.legal)
        model.loadFinished(url: LegalDocumentURL.privacy)
        model.openExternalFromHeader()
        #expect(opened.urls.last == LegalDocumentURL.privacy)
        model.loadFinished(url: outsider)
        model.openExternalFromHeader()
        #expect(opened.urls.last == LegalDocumentURL.privacy)
        model.close()
        #expect(opened.closed == 1)
    }

    @Test func licenseManifestFiltersAndOpensANotice() throws {
        let data = Data(#"{"schemaVersion":1,"entries":[{"bundles":["ios","mobile"],"kind":"package","license":"MIT","name":"React","noticeText":"Copyright React","sourceUrl":"https://react.dev","version":"19.0.0"},{"bundles":["device-tools"],"kind":"custom","license":"Apache-2.0","name":"Fonts","noticeText":"Font notice","sourceUrl":null,"version":null}]}"#.utf8)
        let manifest = try OpenSourceLicenseManifest.decode(data)
        #expect(OpenSourceLicenseManifest.entryKey(kind: .package, name: "React", version: "19.0.0") == "%5B%22package%22%2C%22React%22%2C%2219.0.0%22%5D")
        #expect(manifest.entries[0].key == "%5B%22package%22%2C%22React%22%2C%2219.0.0%22%5D")
        #expect(OpenSourceLicenseManifest.formatBundles(["ios", "device-tools", "other"]) == "iOS, Device tools, other")
        #expect(OpenSourceLicenseManifest.filter(manifest.entries, query: "react mit").map(\.name) == ["React"])
        #expect(OpenSourceLicenseManifest.filter(manifest.entries, query: "nope").isEmpty)
        let opened = Opened()
        let provider = FixedLicenses()
        provider.manifest = manifest
        let model = SettingsLicensesViewModel(provider: provider, onOpen: { opened.route($0) }, onOpenURL: { opened.url($0) })
        #expect(model.isUnavailable == false)
        #expect(model.searchPrompt == "Search packages")
        #expect(model.filteredEntries.map(\.name) == ["React", "Fonts"])
        model.query = "fonts"
        #expect(model.filteredEntries.map(\.name) == ["Fonts"])
        #expect(model.noMatchText == "No licenses match that search.")
        model.query = ""
        model.open(manifest.entries[0])
        #expect(opened.routes == [SettingsRouteRequest(.settingsOpenSourceLicense, params: ["entryKey": manifest.entries[0].key])])
        let notice = model.notice(for: manifest.entries[0].key)
        #expect(notice.isUnavailable == false)
        #expect(notice.title == "React")
        #expect(notice.subtitle == "19.0.0 \u{00B7} MIT \u{00B7} iOS, Mobile")
        #expect(notice.noticeText == "Copyright React")
        #expect(notice.projectSource?.absoluteString == "https://react.dev")
        #expect(notice.projectSourceLabel == "Project source")
        #expect(notice.projectSourceHint == "Opens the project website")
        let fonts = model.notice(for: manifest.entries[1].key)
        #expect(fonts.subtitle == "Apache-2.0 \u{00B7} Device tools")
        #expect(fonts.projectSource == nil)
        let missing = model.notice(for: "missing")
        #expect(missing.isUnavailable)
        #expect(missing.unavailableText == "This license notice is unavailable.")
        model.query = "zzz"
        #expect(model.filteredEntries.isEmpty)
    }

    @Test func aMissingOrInvalidLicenseManifestIsUnavailable() {
        let opened = Opened()
        let provider = FixedLicenses()
        let model = SettingsLicensesViewModel(provider: provider, onOpen: { opened.route($0) }, onOpenURL: { opened.url($0) })
        #expect(model.isUnavailable)
        #expect(model.unavailableText == "License notices are unavailable in this build.")
        #expect(model.filteredEntries.isEmpty)
        do {
            _ = try OpenSourceLicenseManifest.decode(Data(#"{"schemaVersion":2,"entries":[]}"#.utf8))
            #expect(Bool(false))
        } catch is OpenSourceLicenseManifestError {} catch { #expect(Bool(false)) }
        let duplicate = Data(#"{"schemaVersion":1,"entries":[{"bundles":["ios"],"kind":"package","license":"MIT","name":"A","noticeText":"n","sourceUrl":null,"version":"1"},{"bundles":["ios"],"kind":"package","license":"MIT","name":"A","noticeText":"n","sourceUrl":null,"version":"1"}]}"#.utf8)
        do {
            _ = try OpenSourceLicenseManifest.decode(duplicate)
            #expect(Bool(false))
        } catch is OpenSourceLicenseManifestError {} catch { #expect(Bool(false)) }
    }

    @Test func storageByteLabelsFollowTheRNRules() {
        #expect(SettingsStorageByteFormat.label(0) == "0 B")
        #expect(SettingsStorageByteFormat.label(512) == "512 B")
        #expect(SettingsStorageByteFormat.label(1024) == "1.0 KB")
        #expect(SettingsStorageByteFormat.label(1536) == "1.5 KB")
        #expect(SettingsStorageByteFormat.label(10 * 1024) == "10 KB")
        #expect(SettingsStorageByteFormat.label(1000 * 1024) == "1,000 KB")
        #expect(SettingsStorageByteFormat.label(1024 * 1024) == "1.0 MB")
        #expect(SettingsStorageByteFormat.label(10 * 1024 * 1024) == "10 MB")
    }

    @Test func storageShowsLoadingFailureAndEmptyCopy() async {
        let service = ScriptedStorage(ClientStorageSnapshot(environments: [], payloadBytes: 0, recordCount: 0))
        let loading = SettingsClientStorageViewModel(service: service)
        #expect(loading.phase == .loading)
        #expect(loading.loadingText == "Inspecting cached data\u{2026}")
        #expect(loading.clearTitle == "Clear caches")
        #expect(loading.clearDisabled)
        service.failLoad = true
        let failed = SettingsClientStorageViewModel(service: service)
        await failed.load()
        #expect(failed.phase == .unavailable)
        #expect(failed.unavailableTitle == "Storage unavailable")
        #expect(failed.unavailableDetail == "Restart the app and try again.")
        #expect(failed.failureText == "Client storage is temporarily unavailable. Try again after restarting the app.")
        #expect(failed.clearDisabled)
        service.failLoad = false
        let empty = SettingsClientStorageViewModel(service: service)
        await empty.load()
        #expect(empty.showsEmptyCache)
        #expect(empty.emptyTitle == "No cached data")
        #expect(empty.emptyDetail == "Offline cache records will appear here after environments are used.")
        #expect(empty.environmentRows.isEmpty)
        #expect(empty.clearDisabled)
        #expect(empty.footer == "Clearing caches never removes environment connections, credentials, account data, or appearance preferences.")
        #expect(empty.sectionTitle == "Environment caches")
        #expect(empty.actionsTitle == "Actions")
    }

    @Test func aggregateBytesHaveNoEnvironmentRowsAndCanStillBeCleared() async {
        let service = ScriptedStorage(ClientStorageSnapshot(environments: [], payloadBytes: 2048, recordCount: 0))
        let model = SettingsClientStorageViewModel(service: service)
        await model.load()
        #expect(model.showsEmptyCache == false)
        #expect(model.environmentRows.isEmpty)
        #expect(model.clearTitle == "Clear 2.0 KB")
        #expect(model.clearDisabled == false)
        model.requestClearAll()
        #expect(service.clearedAll == 0)
        #expect(model.alert?.title == "Clear all client caches?")
        #expect(model.alert?.message == "This removes offline data for every environment. Connections, credentials, account data, and app preferences stay intact.")
        #expect(model.alert?.confirm == "Clear All Caches")
        #expect(model.alert?.cancel == "Cancel")
        #expect(model.alert?.confirmIsDestructive == true)
        model.dismissAlert()
        #expect(service.clearedAll == 0)
        model.requestClearAll()
        await model.acceptAlert()
        #expect(service.clearedAll == 1)
        #expect(model.clearTitle == "Clear 0 B")
        #expect(model.showsEmptyCache)
    }

    @Test func environmentClearConfirmsBeforeItDeletes() async {
        let service = ScriptedStorage(ClientStorageSnapshot(
            environments: [
                ClientStorageEnvironment(id: "z", label: "Zed", payloadBytes: 1024, symbol: "desktopcomputer"),
                ClientStorageEnvironment(id: "a", label: "Alpha", payloadBytes: 1536, symbol: "laptopcomputer"),
            ],
            payloadBytes: 2560,
            recordCount: 2
        ))
        let model = SettingsClientStorageViewModel(service: service)
        await model.load()
        #expect(model.environmentRows.map(\.label) == ["Alpha", "Zed"])
        #expect(model.environmentRows[0].detail == "Clear 1.5 KB of cached data")
        #expect(model.environmentRows[0].symbol == "laptopcomputer")
        model.requestClear(environmentID: "a")
        #expect(service.clearedEnvironments.isEmpty)
        #expect(model.alert?.title == "Clear cache for Alpha?")
        #expect(model.alert?.message == "This removes offline threads, server metadata, and cached branches for this environment. The saved connection and credentials stay intact.")
        #expect(model.alert?.confirm == "Clear Cache")
        #expect(model.alert?.confirmIsDestructive == true)
        await model.acceptAlert()
        #expect(service.clearedEnvironments == ["a"])
        #expect(model.environmentRows.map(\.id) == ["z"])
    }

    @Test func aFailedClearKeepsTheSummaryAndShowsTheFailureLine() async {
        let service = ScriptedStorage(ClientStorageSnapshot(environments: [], payloadBytes: 1024, recordCount: 0))
        service.failClear = true
        let model = SettingsClientStorageViewModel(service: service)
        await model.load()
        model.requestClearAll()
        await model.acceptAlert()
        #expect(model.failureText == "Client storage is temporarily unavailable. Try again after restarting the app.")
        #expect(model.clearTitle == "Clear 1.0 KB")
        #expect(model.phase == .ready)
    }

    @Test func libraryStorageMappingHidesEnvironmentRows() {
        let storage = StorageCacheBreakdown(
            volatileRenderCacheBytes: 100,
            volatileMediaThumbnailBytes: 200,
            volatileOfflineThreadsBytes: 300,
            durableMetadataCount: 4,
            pairedMachineCredentialsCount: 2,
            lastClearedLabel: "Cleared just now"
        )
        let snapshot = LibraryStorageMapping.snapshot(from: storage)
        #expect(snapshot.environments.isEmpty)
        #expect(snapshot.payloadBytes == 600)
        #expect(snapshot.recordCount == 0)
    }
}
