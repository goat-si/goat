#if DEBUG
import Foundation

public enum SettingsLegalPreviewFixtures {
    @MainActor
    public static func failed() -> SettingsLegalViewModel {
        let model = SettingsLegalViewModel(onClose: {}, onOpenURL: { _ in })
        model.loadFailed(description: "The page could not be loaded.")
        return model
    }

    /// After an HTTP 200 for the legal page: no error state (pass 6 P6G1-01).
    @MainActor
    public static func loadedAfterOK() -> SettingsLegalViewModel {
        let model = SettingsLegalViewModel(onClose: {}, onOpenURL: { _ in })
        model.loadStarted()
        _ = model.allowsResponse(status: 200, url: LegalDocumentURL.legal)
        model.loadFinished(url: LegalDocumentURL.legal)
        return model
    }

    /// After an HTTP 404 for the legal page.
    @MainActor
    public static func notFound() -> SettingsLegalViewModel {
        let model = SettingsLegalViewModel(onClose: {}, onOpenURL: { _ in })
        model.loadStarted()
        _ = model.allowsResponse(status: 404, url: LegalDocumentURL.legal)
        return model
    }

    @MainActor
    public static func ready() -> SettingsLegalViewModel {
        SettingsLegalViewModel(onClose: {}, onOpenURL: { _ in })
    }
}
#endif
