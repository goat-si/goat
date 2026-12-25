import Foundation

/// Marketing-site legal documents (lib/legal-document-url.ts). Query and hash are ignored.
/// A trailing slash does not change the identity.
public enum LegalDocumentURL {
    public static let legal = URL(string: "https://trygoat.ai/legal/")!
    public static let privacy = URL(string: "https://trygoat.ai/privacy-policy/")!
    public static let terms = URL(string: "https://trygoat.ai/terms-of-service/")!
    public static let security = URL(string: "https://trygoat.ai/security-policy/")!
    public static let accountDeletion = CloudAccountCopy.deleteAccountURL

    public static func isAllowed(_ url: URL) -> Bool {
        guard let identity = identity(of: url) else { return false }
        return allowed.contains(identity)
    }

    private static var allowed: Set<String> { Set([legal, privacy, terms, security, accountDeletion].compactMap(identity(of:))) }

    /// Where people reach a person when a page does not open: the contact address of the privacy policy.
    public static let contactEmail = "pos090001@gmail.com"
    public static let contactURL = URL(string: "mailto:\(contactEmail)")!

    /// origin + pathname, trailing slashes removed (legal-document-url.ts:39-48).
    static func identity(of url: URL) -> String? {
        guard let scheme = url.scheme?.lowercased(), scheme == "https" || scheme == "http" else { return nil }
        guard let host = url.host?.lowercased(), !host.isEmpty else { return nil }
        var path = url.path
        while path.count > 1 && path.hasSuffix("/") { path.removeLast() }
        if path.isEmpty { path = "/" }
        return "\(scheme)://\(host)\(path)"
    }
}
