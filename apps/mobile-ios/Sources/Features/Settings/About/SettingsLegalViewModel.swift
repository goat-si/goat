import Foundation
import Observation

/// The documents of trygoat.ai that the app opens itself.
public enum LegalDocument: Sendable {
    case legal, privacy, accountDeletion

    public var url: URL {
        switch self {
        case .legal: LegalDocumentURL.legal
        case .privacy: LegalDocumentURL.privacy
        case .accountDeletion: LegalDocumentURL.accountDeletion
        }
    }

    public var name: String {
        switch self {
        case .legal: LegalPageText.string("legal_page_name_legal", en: "Legal")
        case .privacy: LegalPageText.string("legal_page_name_privacy", en: "Privacy policy")
        case .accountDeletion: LegalPageText.string("legal_page_name_account_deletion", en: "Delete account")
        }
    }
}

/// The text of these pages in the app's languages, from Sources/Resources/LegalPage.xcstrings.
enum LegalPageText {
    static func string(_ key: String, en: String) -> String {
        GoatL10n.string(forKey: key, defaultValue: en, tableName: "LegalPage")
    }

    static func format(_ key: String, en: String, _ value: String) -> String {
        String(format: string(key, en: en), value)
    }
}

/// Legal document screen. RN SettingsLegalDocumentRouteScreen.tsx and SettingsLegalDocumentHeaderButtons.tsx.
/// The shell presents this route full screen. Close and the external browser are closures.
@Observable
@MainActor
public final class SettingsLegalViewModel {
    /// Why there is no page to read.
    enum Failure: Equatable {
        case status(Int)
        /// The system's own words, in the phone's language. Empty when it gave none.
        case load(String)
        /// The document led to another website before it showed anything, as a Wi-Fi sign-in page does.
        case moved
    }

    public let document: LegalDocument
    public private(set) var progress: Double = 0
    private(set) var failure: Failure?
    public private(set) var reloadGeneration = 0
    public private(set) var externalURL: URL

    @ObservationIgnored private var showsDocument = false
    @ObservationIgnored private let onClose: @MainActor () -> Void
    @ObservationIgnored private let onOpenURL: @MainActor (URL) -> Void

    public init(document: LegalDocument = .legal, onClose: @escaping @MainActor () -> Void, onOpenURL: @escaping @MainActor (URL) -> Void) {
        self.document = document
        self.onClose = onClose
        self.onOpenURL = onOpenURL
        self.externalURL = document.url
    }

    public var documentName: String { document.name }
    public var documentURL: URL { document.url }
    public var closeAccessibilityLabel: String { LegalPageText.string("legal_page_close", en: "Close legal document") }
    public var externalAccessibilityLabel: String { LegalPageText.string("legal_page_external", en: "Open legal documents in external browser") }
    public var tryAgainTitle: String { GoatL10n.sourceText("Try again") }
    public var openInBrowserTitle: String { GoatL10n.sourceText("Open in browser") }
    public var contactText: String {
        LegalPageText.format("legal_page_contact", en: "If this keeps happening, email %@.", LegalDocumentURL.contactEmail)
    }
    public var contactTitle: String { LegalPageText.string("legal_page_email", en: "Email support") }
    public var errorTitle: String { LegalPageText.format("legal_page_error_title", en: "Couldn't load %@", documentName) }

    public var errorDetail: String? {
        switch failure {
        case .none: nil
        case .status(let status): LegalPageText.format("legal_page_error_status", en: "The server returned status %@.", String(status))
        case .load(let description) where !description.isEmpty: description
        case .load: LegalPageText.string("legal_page_error_generic", en: "The page could not be loaded.")
        case .moved: LegalPageText.string("legal_page_error_moved", en: "The page led to another website, which opened in your browser.")
        }
    }

    public var showsProgress: Bool { failure == nil && progress > 0 && progress < 1 }
    public var safeExternalURL: URL { LegalDocumentURL.isAllowed(externalURL) ? externalURL : documentURL }

    /// In-document links stay in the web view. Anything else opens outside (tsx:138-143).
    public func shouldStartLoad(_ url: URL) -> Bool {
        if LegalDocumentURL.isAllowed(url) { return true }
        onOpenURL(url)
        return false
    }

    public func loadStarted() {
        progress = 0.05
        failure = nil
        showsDocument = false
    }

    public func loadProgress(_ value: Double) { progress = value }

    public func loadFinished(url: URL) {
        if LegalDocumentURL.isAllowed(url) { externalURL = url }
        showsDocument = true
        progress = 0
    }

    /// react-native-webview drops a cancelled load (NSURLErrorCancelled) and WebKit's "frame load interrupted"
    /// (102), which follow cancelling a response; they must not replace the HTTP error that caused them.
    public func loadFailed(description: String, domain: String? = nil, code: Int? = nil) {
        if let domain, let code {
            if domain == NSURLErrorDomain && code == NSURLErrorCancelled { return }
            if domain == "WebKitErrorDomain" && code == 102 {
                // Without a reason of its own, as after an empty answer (HTTP 204), nothing would come on screen.
                if failure == nil, progress > 0, !showsDocument { fail(.load("")) }
                return
            }
        }
        fail(.load(description))
    }

    /// The document itself has arrived. What it links, such as its style, may still be on the way.
    func documentArrived() { showsDocument = true }

    /// Ends a load that takes too long: the document stays when it is there, otherwise the page says that it did not load.
    func loadTimedOut() {
        guard progress > 0 else { return }
        if showsDocument { progress = 0 } else { fail(.load("")) }
    }

    private func fail(_ failure: Failure) {
        progress = 0
        self.failure = failure
    }

    /// Every navigation, including redirects and the first load, is checked the same way (tsx:138-143). When the first load leads
    /// elsewhere the web view has nothing to show, so the page says where it went.
    public func allowsNavigation(to url: URL, isMainFrame: Bool = true) -> Bool {
        if shouldStartLoad(url) { return true }
        if isMainFrame, progress > 0, !showsDocument { fail(.moved) }
        return false
    }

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
        fail(.status(status))
    }

    public func tryAgain() {
        failure = nil
        reloadGeneration += 1
    }

    public func openInBrowser() { onOpenURL(documentURL) }
    public func writeToContact() { onOpenURL(LegalDocumentURL.contactURL) }
    public func openExternalFromHeader() { onOpenURL(safeExternalURL) }
    public func close() { onClose() }
}
