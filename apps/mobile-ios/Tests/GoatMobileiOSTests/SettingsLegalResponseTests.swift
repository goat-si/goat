import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Pass 6 P6G1-01 / P6G1-02. RN reports an HTTP error only from onHttpError, i.e. for a status >= 400 on a legal
/// URL (SettingsLegalDocumentRouteScreen.tsx:161-165), and checks every navigation with isLegalDocumentUrl
/// (tsx:138-143).
@MainActor
@Suite("Legal web responses")
struct SettingsLegalResponseTests {
    private func model(_ opened: LegalOpenedURLs = LegalOpenedURLs()) -> SettingsLegalViewModel {
        SettingsLegalViewModel(onClose: {}, onOpenURL: { opened.urls.append($0) })
    }

    @Test func aSuccessfulLoadShowsTheDocument() {
        let model = model()
        model.loadStarted()
        #expect(model.allowsResponse(status: 200, url: LegalDocumentURL.legal))
        model.loadFinished(url: LegalDocumentURL.legal)
        #expect(model.errorDetail == nil)
    }

    @Test func aMissingLegalPageShowsTheStatus() {
        let model = model()
        model.loadStarted()
        #expect(!model.allowsResponse(status: 404, url: LegalDocumentURL.legal))
        #expect(model.errorDetail == "The server returned status 404.")
    }

    @Test func anErrorOnAnotherSiteIsNotTheLegalPagesError() {
        let model = model()
        model.loadStarted()
        #expect(model.allowsResponse(status: 404, url: URL(string: "https://example.com/missing")!))
        #expect(model.errorDetail == nil)
    }

    @Test func aRedirectOffTheLegalSiteOpensOutside() {
        let opened = LegalOpenedURLs()
        let model = model(opened)
        let outside = URL(string: "https://example.com/elsewhere")!
        #expect(model.allowsNavigation(to: LegalDocumentURL.legal))
        #expect(!model.allowsNavigation(to: outside))
        #expect(opened.urls == [outside])
    }
}

@MainActor
final class LegalOpenedURLs {
    var urls: [URL] = []
}
