import Foundation

enum ConnectAppsGoogle {
    static let privacyPolicy = URL(string: "https://trygoat.ai/privacy-policy")!
    static let console = URL(string: "https://console.cloud.google.com/auth/clients")!
    static let clientIDSuffix = ".apps.googleusercontent.com"

    /// Whether this app asks before signing out of Google deletes conversations and replies, and says that it cannot be undone.
    /// It does not yet. Until that question exists no computer can open Google apps here, whatever it sends. The change that adds
    /// the question sets this to true.
    static let googleDisconnectPurgeConfirmationUIImplemented = false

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

extension SettingsConnectorCatalog {
    /// Google apps open only on a computer that can hold the person to their answer: it names the AI with a fingerprint, so an
    /// agreement is recorded and enforced there, and it deletes the Google data it read when the person signs out. This app must
    /// also be able to ask before that deletion.
    var offersGoogleApps: Bool {
        guard googleDisconnectPurgeConfirmationUIImplemented, googleDisconnectPurgeSupported, let aiTransfer, aiTransfer.isNamed else { return false }
        return (aiTransferPerBot.values + [aiTransferUnlistedBot].compactMap(\.self)).allSatisfy { $0.isNamed || !$0.needsConsent }
    }

    func isClosedGoogleApp(connectorID: String, presetID: String?) -> Bool {
        !offersGoogleApps && ConnectAppsGoogle.isWorkspaceApp(connectorID: connectorID, presetID: presetID)
    }
}

private extension SettingsGoogleAITransfer {
    var isNamed: Bool { fingerprint?.contains { !$0.isWhitespace } == true }
}
