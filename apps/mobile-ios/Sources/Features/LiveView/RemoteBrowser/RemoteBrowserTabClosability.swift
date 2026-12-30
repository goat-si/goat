import Foundation

/// Explicit closability state for one browser tab from a paired phone (`PHIL-04` invariant silhouette).
/// Keeps personal PC tabs visible in place with a clear explanation instead of silently hiding the button.
public enum RemoteBrowserTabClosability: Equatable, Sendable {
    case closable
    case blockedPersonalPcTab
    case unavailable

    public var isClosable: Bool { self == .closable }
    public var isBlockedPersonalPcTab: Bool { self == .blockedPersonalPcTab }

    /// Unified 1:1 truth table shared across iOS and Android:
    /// - Missing tab ID, non-browser surface, disconnected/tabClosed, or missing live-control capability -> `.unavailable`
    /// - Tab present in `tabs`: `.agent` -> `.closable`; `.person` -> `.blockedPersonalPcTab`; `.unknown` -> `.unavailable`
    /// - Tab absent from `tabs`: `!ownersReady` (no-list live host) -> `.closable`; `ownersReady` -> `.unavailable`
    public static func resolve(
        surface: RemoteBrowserSurface,
        isLive: Bool,
        capabilities: RemoteBrowserCapabilities,
        liveAccess: RemoteBrowserLiveAccess,
        tabId: String?,
        tabs: [RemoteBrowserTab],
        ownersReady: Bool,
        unavailableReason: RemoteBrowserUnavailableReason?
    ) -> RemoteBrowserTabClosability {
        guard surface == .browser,
              isLive,
              capabilities.liveControl,
              capabilities.canOperate,
              liveAccess == .watchAndControl,
              unavailableReason != .disconnected,
              unavailableReason != .tabClosed,
              let trimmed = tabId?.trimmingCharacters(in: .whitespacesAndNewlines),
              !trimmed.isEmpty
        else {
            return .unavailable
        }
        if let tab = tabs.first(where: { $0.id == trimmed }) {
            switch tab.owner {
            case .agent: return .closable
            case .person: return .blockedPersonalPcTab
            case .unknown: return .unavailable
            }
        }
        return ownersReady ? .unavailable : .closable
    }
}

/// Formats a known web URL down to its safe host (and non-default port) for the View Mode page pill,
/// never exposing paths, query strings, or credentials.
public enum RemoteBrowserHostURL {
    public static func displayHost(from rawURL: String?) -> String? {
        guard let raw = rawURL?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty,
              let components = URLComponents(string: raw),
              let scheme = components.scheme?.lowercased(), scheme == "http" || scheme == "https",
              let host = components.host?.lowercased(), !host.isEmpty
        else {
            return nil
        }
        if let port = components.port {
            let defaultPort = scheme == "http" ? 80 : 443
            if port != defaultPort { return "\(host):\(port)" }
        }
        return host
    }

    public static func externalURL(from rawURL: String?) -> URL? {
        guard let raw = rawURL?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty,
              let url = URL(string: raw),
              let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https",
              url.host?.isEmpty == false
        else {
            return nil
        }
        return url
    }
}
