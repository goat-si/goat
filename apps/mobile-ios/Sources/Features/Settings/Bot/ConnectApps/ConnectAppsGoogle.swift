import Foundation

enum ConnectAppsGoogle {
    static let privacyPolicy = URL(string: "https://trygoat.ai/privacy-policy")!
    static let console = URL(string: "https://console.cloud.google.com/auth/clients")!
    static let clientIDSuffix = ".apps.googleusercontent.com"

    /// Gmail, Calendar, Drive, Docs, Sheets and Slides, and further copies of them such as "gmail-work".
    static func isWorkspaceApp(_ id: String) -> Bool {
        let id = id.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return id == "gmail" || id.hasPrefix("gmail-") || id.hasPrefix("google-")
    }

    static func isWorkspaceApp(connectorID: String, presetID: String?) -> Bool {
        isWorkspaceApp(connectorID) || presetID.map(isWorkspaceApp) == true
    }

    /// Google's own sign-in page. It asks for the same consent even when a connector has another name.
    static func isSignInPage(_ url: URL) -> Bool { url.host?.lowercased() == "accounts.google.com" }

    static func isClientID(_ raw: String) -> Bool {
        let id = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return id.lowercased().hasSuffix(clientIDSuffix) && id.count > clientIDSuffix.count && !id.contains(where: \.isWhitespace)
    }
}
