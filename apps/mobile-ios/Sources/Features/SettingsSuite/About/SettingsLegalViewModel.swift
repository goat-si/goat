import Foundation
import Observation

/// Legal document screen. RN SettingsLegalDocumentRouteScreen.tsx and SettingsLegalDocumentHeaderButtons.tsx.
/// The shell presents this route full screen. Close and the external browser are closures.
@Observable
@MainActor
public final class SettingsLegalViewModel {
    public let documentName = "Legal"
    public let documentURL = LegalDocumentURL.legal
    public let closeAccessibilityLabel = "Close legal document"
    public let externalAccessibilityLabel = "Open legal documents in external browser"
    public let tryAgainTitle = "Try again"
    public let openInBrowserTitle = "Open in browser"
    public private(set) var progress: Double = 0
    public private(set) var errorDetail: String?
    public private(set) var reloadGeneration = 0
    public private(set) var externalURL: URL

    @ObservationIgnored private let onClose: @MainActor () -> Void
    @ObservationIgnored private let onOpenURL: @MainActor (URL) -> Void

    public init(onClose: @escaping @MainActor () -> Void, onOpenURL: @escaping @MainActor (URL) -> Void) {
        self.onClose = onClose
        self.onOpenURL = onOpenURL
        self.externalURL = LegalDocumentURL.legal
    }

    public var errorTitle: String { "Couldn't load \(documentName)" }
    public var showsProgress: Bool { errorDetail == nil && progress > 0 && progress < 1 }
    public var safeExternalURL: URL { LegalDocumentURL.isAllowed(externalURL) ? externalURL : LegalDocumentURL.legal }

    /// In-document links stay in the web view. Anything else opens outside (tsx:138-143).
    public func shouldStartLoad(_ url: URL) -> Bool {
        if LegalDocumentURL.isAllowed(url) { return true }
        onOpenURL(url)
        return false
    }

    public func loadStarted() {
        progress = 0.05
        errorDetail = nil
    }

    public func loadProgress(_ value: Double) { progress = value }

    public func loadFinished(url: URL) {
        if LegalDocumentURL.isAllowed(url) { externalURL = url }
        progress = 0
    }

    /// react-native-webview drops a cancelled load (NSURLErrorCancelled) and WebKit's "frame load interrupted"
    /// (102), which follow cancelling a response; they must not replace the HTTP error that caused them.
    public func loadFailed(description: String, domain: String? = nil, code: Int? = nil) {
        if let domain, let code {
            if domain == NSURLErrorDomain && code == NSURLErrorCancelled { return }
            if domain == "WebKitErrorDomain" && code == 102 { return }
        }
        progress = 0
        errorDetail = description.isEmpty ? "The page could not be loaded." : description
    }

    /// Every navigation, including redirects and the first load, is checked the same way (tsx:138-143).
    public func allowsNavigation(to url: URL) -> Bool { shouldStartLoad(url) }

    /// RN onHttpError (tsx:161-165): only a status >= 400 on a legal URL is an error. Returns whether the web view
    /// should show the response.
    public func allowsResponse(status: Int, url: URL, isMainFrame: Bool = true) -> Bool {
        // onHttpError is the main frame's (react-native-webview checks isForMainFrame).
        guard isMainFrame, status >= 400, LegalDocumentURL.isAllowed(url) else { return true }
        loadHTTPError(status: status, url: url)
        return false
    }

    public func loadHTTPError(status: Int, url: URL) {
        guard status >= 400, LegalDocumentURL.isAllowed(url) else { return }
        progress = 0
        errorDetail = "The server returned status \(status)."
    }

    public func tryAgain() {
        errorDetail = nil
        reloadGeneration += 1
    }

    public func openInBrowser() { onOpenURL(documentURL) }
    public func openExternalFromHeader() { onOpenURL(safeExternalURL) }
    public func close() { onClose() }
}
