import CoreGraphics
import Foundation

// Native port of the GOAT 2 remote browser live view (origin/goat2 apps/mobile/src/features/browser/**):
// frames, control state, tabs, status copy (liveViewStatus.ts) and diagnostics redaction.

public struct RemoteBrowserFrame: Equatable, Sendable {
    public var tabId: String?
    public var seq: Int
    public var width: Int
    public var height: Int
    public var viewportWidth: Int?
    public var viewportHeight: Int?
    public var mime: String
    public var data: Data
    public var capturedAtMs: Int64?
    /// The agent's cursor, normalized to the frame.
    public var cursor: RemoteBrowserNormalizedPoint?
    /// "hidden" and "yielded" hide the agent cursor.
    public var cursorPhase: String?

    public init(
        tabId: String?,
        seq: Int,
        width: Int,
        height: Int,
        viewportWidth: Int? = nil,
        viewportHeight: Int? = nil,
        mime: String = "image/jpeg",
        data: Data,
        capturedAtMs: Int64? = nil,
        cursor: RemoteBrowserNormalizedPoint? = nil,
        cursorPhase: String? = nil
    ) {
        self.tabId = tabId
        self.seq = seq
        self.width = width
        self.height = height
        self.viewportWidth = viewportWidth
        self.viewportHeight = viewportHeight
        self.mime = mime
        self.data = data
        self.capturedAtMs = capturedAtMs
        self.cursor = cursor
        self.cursorPhase = cursorPhase
    }
}

public enum RemoteBrowserFrameEvent: Equatable, Sendable {
    case frame(RemoteBrowserFrame)
    case unavailable(reason: String)
}

public enum RemoteBrowserController: String, Equatable, Sendable {
    case you
    case agent
    case anotherViewer
    case none

    /// normalizeLiveViewController.
    public init(wire: String?) {
        switch wire {
        case "you": self = .you
        case "agent": self = .agent
        case "anotherViewer", "another-viewer": self = .anotherViewer
        default: self = .none
        }
    }
}

public struct RemoteBrowserControlState: Equatable, Sendable {
    public var tabId: String?
    public var controller: RemoteBrowserController
    public var canOperate: Bool
    public var generation: Int
    public var viewportWidth: Int?
    public var viewportHeight: Int?

    public init(
        tabId: String?,
        controller: RemoteBrowserController,
        canOperate: Bool,
        generation: Int = 0,
        viewportWidth: Int? = nil,
        viewportHeight: Int? = nil
    ) {
        self.tabId = tabId
        self.controller = controller
        self.canOperate = canOperate
        self.generation = generation
        self.viewportWidth = viewportWidth
        self.viewportHeight = viewportHeight
    }
}

public enum RemoteBrowserTabOwner: String, Equatable, Sendable {
    case agent
    case person
}

/// A selectable browser tab. It never carries the page title or URL (liveViewStatus.ts Rule 6).
public struct RemoteBrowserTab: Equatable, Identifiable, Sendable {
    public var id: String
    public var owner: RemoteBrowserTabOwner

    public init(id: String, owner: RemoteBrowserTabOwner) {
        self.id = id
        self.owner = owner
    }
}

public enum RemoteBrowserTabs {
    /// Agent tabs first, then by id (selectGoat2BrowserTabs).
    public static func sorted(_ tabs: [RemoteBrowserTab]) -> [RemoteBrowserTab] {
        tabs.sorted { lhs, rhs in
            let lhsRank = lhs.owner == .agent ? 0 : 1
            let rhsRank = rhs.owner == .agent ? 0 : 1
            if lhsRank != rhsRank { return lhsRank < rhsRank }
            return lhs.id.compare(rhs.id, locale: Locale(identifier: "en_US_POSIX")) == .orderedAscending
        }
    }

    /// Keeps a still-open selection, otherwise falls back to the first tab.
    public static func resolveActive(_ tabs: [RemoteBrowserTab], selected: String?) -> String? {
        if let selected, tabs.contains(where: { $0.id == selected }) { return selected }
        return tabs.first?.id
    }
}

public enum RemoteBrowserSurface: Equatable, Sendable {
    case browser, desktop
    public var title: String { self == .browser ? "Browser" : "Desktop" }
    public var stopLabel: String { self == .browser ? "Stop browser control" : "Stop screen control" }
    public var textPlaceholder: String { self == .browser ? "Type into the browser..." : "Type text..." }
    public var stopFailure: String { self == .browser ? "Could not stop browser control." : "Could not stop computer use." }
    public var stopReason: String {
        self == .browser ? "Browser control stop requested from mobile live view" : "Emergency stop requested from mobile live view"
    }
}

// MARK: - Status

/// Why no live picture is shown (describeLiveViewUnavailable, browser surface).
public enum RemoteBrowserUnavailableReason: Equatable, Sendable {
    case privacyCurtain
    case personInControl
    case stopped
    case tabClosed
    case waitingForTab
    case screenRecordingNotGranted
    case appNotApproved
    case hostUnsupported
    case remoteUnsupported
    case permissionDenied
    case liveAccessOff
    case liveAccessViewOnly
    case liveAccessRevoked
    case disconnected
    case loadFailed

    public init(wireReason: String) {
        switch wireReason {
        case "private": self = .privacyCurtain
        case "paused", "person_in_control": self = .personInControl
        case "stopped": self = .stopped
        case "windowGone": self = .tabClosed
        case "windowUnknown": self = .waitingForTab
        case "screenRecordingNotGranted": self = .screenRecordingNotGranted
        case "appNotApproved": self = .appNotApproved
        case "host_unsupported", "unsupported", "not_available": self = .hostUnsupported
        case "remote_unsupported", "remote_preview_unsupported": self = .remoteUnsupported
        case "permission_denied", "not_authorized": self = .permissionDenied
        case "live_access_off": self = .liveAccessOff
        case "live_access_view_only": self = .liveAccessViewOnly
        case "live_access_revoked": self = .liveAccessRevoked
        case "disconnected": self = .disconnected
        default: self = .loadFailed
        }
    }

    public var symbolName: String {
        switch self {
        case .privacyCurtain, .screenRecordingNotGranted, .appNotApproved, .permissionDenied,
             .liveAccessOff, .liveAccessViewOnly, .liveAccessRevoked:
            "lock"
        case .personInControl: "person.crop.circle"
        case .stopped, .hostUnsupported, .remoteUnsupported: "slash.circle"
        case .tabClosed, .waitingForTab: "globe"
        case .disconnected: "wifi.slash"
        case .loadFailed: "exclamationmark.triangle"
        }
    }

    public var message: String {
        switch self {
        case .privacyCurtain: "Hidden for privacy while sensitive content is on screen."
        case .personInControl: "A person is in control"
        case .stopped: "Live view stopped."
        case .tabClosed: "This tab was closed."
        case .waitingForTab: "Waiting for browser tab..."
        case .screenRecordingNotGranted: "Allow Screen Recording on the host to view live frames."
        case .appNotApproved: "This app is not approved for the agent."
        case .hostUnsupported: "Live browser view is not enabled on this host."
        case .remoteUnsupported: "Update the paired host to view live frames from remote machines."
        case .permissionDenied: "This device does not have permission to view live frames."
        case .liveAccessOff: "This machine does not share its browser tabs with other devices."
        case .liveAccessViewOnly:
            "View only. This machine lets other devices watch its browser tabs but not control them."
        case .liveAccessRevoked: "Live access on this machine changed. Open the live view again."
        case .disconnected: "Browser viewer stopped. Reconnect to try again."
        case .loadFailed: "Browser viewer could not load. Reconnect to try again."
        }
    }

    public func message(for surface: RemoteBrowserSurface) -> String {
        guard surface == .desktop else { return message }
        switch self {
        case .stopped: return "Computer use stopped"
        case .tabClosed: return "The window is closed."
        case .waitingForTab: return "Waiting for the agent's window..."
        case .hostUnsupported: return "Live view is not supported on this host."
        case .liveAccessOff: return "This machine does not share its desktop with other devices."
        case .liveAccessViewOnly: return "View only. This machine lets other devices watch its desktop but not control it."
        default: return message
        }
    }
    public func symbolName(for surface: RemoteBrowserSurface) -> String {
        if surface == .desktop && (self == .tabClosed || self == .waitingForTab) { return "desktopcomputer" }
        return symbolName
    }

    /// Reasons that disable Take control (BrowserPreviewRouteScreen controlBlockedByReason).
    public var blocksControl: Bool {
        switch self {
        case .disconnected, .hostUnsupported, .remoteUnsupported, .permissionDenied, .stopped,
             .liveAccessOff, .liveAccessViewOnly, .liveAccessRevoked, .tabClosed:
            true
        default:
            false
        }
    }
}

// MARK: - Diagnostics redaction

/// Keeps page addresses, typed text and secrets out of diagnostics: URLs keep only scheme and host, and
/// bearer tokens, key=value secrets and long opaque runs become [redacted].
public enum RemoteBrowserRedactor {
    public static func redactURL(_ raw: String) -> String {
        guard let components = URLComponents(string: raw), let scheme = components.scheme?.lowercased(),
              let host = components.host?.lowercased(), !host.isEmpty
        else {
            return "[redacted-url]"
        }
        let hasDetail = !(components.percentEncodedPath.isEmpty || components.percentEncodedPath == "/")
            || components.query != nil || components.fragment != nil
        return "\(scheme)://\(host)/" + (hasDetail ? "[redacted]" : "")
    }

    public static func redact(_ message: String) -> String {
        var result = message
        result = replace(result, #"(?i)\b[a-z][a-z\d+.-]*://[^\s"'<>]+"#) { redactURL($0) }
        result = replace(result, #"(?i)\bbearer\s+[A-Za-z0-9._~+/=-]+"#) { _ in "Bearer [redacted]" }
        result = replace(
            result,
            #"(?i)\b(token|access_token|refresh_token|key|api_key|secret|password|passwd|auth|session|sig|signature|code)=([^\s&#]+)"#
        ) { match in
            let name = match.split(separator: "=", maxSplits: 1).first.map(String.init) ?? "value"
            return "\(name)=[redacted]"
        }
        result = replace(result, #"\b[A-Za-z0-9_-]{24,}(\.[A-Za-z0-9_-]+)*\b"#) { _ in "[redacted]" }
        return result
    }

    private static func replace(_ text: String, _ pattern: String, _ transform: (String) -> String) -> String {
        guard let regex = try? NSRegularExpression(pattern: pattern) else { return text }
        let source = text as NSString
        var output = ""
        var cursor = 0
        for match in regex.matches(in: text, range: NSRange(location: 0, length: source.length)) {
            output += source.substring(with: NSRange(location: cursor, length: match.range.location - cursor))
            output += transform(source.substring(with: match.range))
            cursor = match.range.location + match.range.length
        }
        output += source.substring(from: cursor)
        return output
    }
}
