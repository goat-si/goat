import Foundation

/// Marketing-site legal documents (lib/legal-document-url.ts). Query and hash are ignored.
/// A trailing slash does not change the identity.
public enum LegalDocumentURL {
    public static let legal = URL(string: "https://goat-si.github.io/goat/legal")!
    public static let privacy = URL(string: "https://goat-si.github.io/goat/privacy-policy")!
    public static let terms = URL(string: "https://goat-si.github.io/goat/terms-of-service")!
    public static let security = URL(string: "https://goat-si.github.io/goat/security-policy")!

    public static func isAllowed(_ url: URL) -> Bool {
        guard let identity = identity(of: url) else { return false }
        return allowed.contains(identity)
    }

    private static var allowed: Set<String> { Set([legal, privacy, terms, security].compactMap(identity(of:))) }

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
