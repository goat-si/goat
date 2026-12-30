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
}
