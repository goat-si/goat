import Foundation

public enum RemoteBrowserAddressFailure: Error, Equatable, Sendable {
    case empty
    case unsupported
    case tooLong

    /// LiveViewAddressBar.tsx copy; an empty field shows nothing.
    public var message: String? {
        switch self {
        case .empty: nil
        case .unsupported: RemoteBrowserL10n.string(.addressScheme)
        case .tooLong: RemoteBrowserL10n.string(.addressTooLong)
        }
    }
}

/// What the live view's address field sends (parseLiveViewAddress + normalizePreviewUrl): a bare host gets
/// https:// (http:// for loopback), every scheme other than http and https is refused, userinfo is dropped.
public enum RemoteBrowserAddress {
    /// The host refuses longer addresses (ScreenRelayUrl); counted in Unicode scalars like Array.from.
    public static let maxCharacters = 8192

    private static let knownNonWebSchemes: Set<String> = [
        "about:", "blob:", "chrome:", "data:", "file:", "ftp:", "javascript:", "mailto:",
        "sms:", "ssh:", "tel:", "view-source:", "ws:", "wss:",
    ]

    public static func parse(_ raw: String) -> Result<String, RemoteBrowserAddressFailure> {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return .failure(.empty) }
        if let scheme = leadingProtocol(trimmed), knownNonWebSchemes.contains(scheme) {
            return .failure(.unsupported)
        }
        let useHttp = matches(trimmed, #"^(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1?\])(?::|/|$)"#)
        let hasExplicitScheme = matches(trimmed, #"^[a-z][a-z\d+.-]*://"#)
        let candidate = hasExplicitScheme ? trimmed : "\(useHttp ? "http" : "https")://\(trimmed)"
        guard var components = URLComponents(string: candidate),
              let scheme = components.scheme?.lowercased(),
              scheme == "http" || scheme == "https",
              let host = components.percentEncodedHost, !host.isEmpty
        else {
            return .failure(.unsupported)
        }
        let lowerHost = host.lowercased()
        let loopback = isLoopbackHost(lowerHost) || lowerHost.hasSuffix(".localhost")
        if !hasExplicitScheme, !useHttp, loopback {
            // Re-parse rather than swap the scheme so an explicit :443 survives as a non-default http port.
            guard let reparsed = URLComponents(string: "http://\(trimmed)") else { return .failure(.unsupported) }
            components = reparsed
        }
        guard let serialized = serialize(components) else { return .failure(.unsupported) }
        if serialized.unicodeScalars.count > maxCharacters { return .failure(.tooLong) }
        return .success(serialized)
    }

    private static func serialize(_ components: URLComponents) -> String? {
        guard let scheme = components.scheme?.lowercased(), let host = components.percentEncodedHost?.lowercased(),
              !host.isEmpty
        else {
            return nil
        }
        var result = "\(scheme)://\(host)"
        if let port = components.port, !(scheme == "http" && port == 80), !(scheme == "https" && port == 443) {
            result += ":\(port)"
        }
        let path = components.percentEncodedPath
        result += path.isEmpty ? "/" : path
        if let query = components.percentEncodedQuery { result += "?\(query)" }
        if let fragment = components.percentEncodedFragment { result += "#\(fragment)" }
        return result
    }

    private static func leadingProtocol(_ value: String) -> String? {
        guard let range = value.range(of: #"^[A-Za-z][A-Za-z\d+.-]*:"#, options: .regularExpression) else {
            return nil
        }
        return value[range].lowercased()
    }

    private static func matches(_ value: String, _ pattern: String) -> Bool {
        value.range(of: pattern, options: [.regularExpression, .caseInsensitive]) != nil
    }

    private static func isLoopbackHost(_ host: String) -> Bool {
        if host == "localhost" || host == "[::1]" || host == "::1" { return true }
        let octets = host.split(separator: ".", omittingEmptySubsequences: false)
        return octets.count == 4 && octets[0] == "127" && octets.allSatisfy { UInt8($0) != nil }
    }
}
