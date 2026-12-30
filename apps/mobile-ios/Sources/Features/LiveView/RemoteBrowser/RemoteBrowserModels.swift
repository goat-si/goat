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
    /// The computer cannot say who has the tab, or whether it is still open: its app is away (relay/tab_relay.rs).
    case unknown
}

/// A selectable browser tab. The tab list never shows the page title or URL (liveViewStatus.ts Rule 6). A tab of an agent carries
/// them for `@tab:`, where the person picks the page.
public struct RemoteBrowserTab: Equatable, Identifiable, Sendable {
    public var id: String
    public var owner: RemoteBrowserTabOwner

    public var title: String?
    public var url: String?

    public init(id: String, owner: RemoteBrowserTabOwner, title: String? = nil, url: String? = nil) {
        self.id = id
        self.owner = owner
        self.title = title
        self.url = url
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

    /// The tabs to show. One the computer cannot vouch for stays only while it is on screen.
    public static func shown(_ tabs: [RemoteBrowserTab], keeping activeId: String? = nil) -> [RemoteBrowserTab] {
        tabs.filter { $0.owner != .unknown || $0.id == activeId }
    }

    /// Keeps a still-open selection, otherwise falls back to the first tab.
    public static func resolveActive(_ tabs: [RemoteBrowserTab], selected: String?) -> String? {
        if let selected, tabs.contains(where: { $0.id == selected }) { return selected }
        return tabs.first?.id
    }
}

public enum RemoteBrowserSurface: Equatable, Sendable {
    case browser, desktop
    public var title: String { title(locale: .current) }
    public func title(locale: Locale) -> String { RemoteBrowserL10n.string(self == .browser ? .titleBrowser : .titleDesktop, locale: locale) }
    public var stopLabel: String { stopLabel(locale: .current) }
    public func stopLabel(locale: Locale) -> String { RemoteBrowserL10n.string(self == .browser ? .stopBrowser : .stopDesktop, locale: locale) }
    public var textPlaceholder: String { textPlaceholder(locale: .current) }
    public func textPlaceholder(locale: Locale) -> String { RemoteBrowserL10n.string(self == .browser ? .typeBrowser : .typeDesktop, locale: locale) }
    public var stopFailure: String { RemoteBrowserL10n.string(self == .browser ? .stopFailedBrowser : .stopFailedDesktop) }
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
    /// The agent's run ended. Nothing was stopped, so there is nothing to resume.
    case finished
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
        case .finished: "checkmark.circle"
        case .tabClosed, .waitingForTab: "globe"
        case .disconnected: "wifi.slash"
        case .loadFailed: "exclamationmark.triangle"
        }
    }

    public var message: String { message(for: .browser) }

    public func message(for surface: RemoteBrowserSurface, locale: Locale = GoatL10n.activeLocale) -> String {
        let desktop = surface == .desktop
        let key: RemoteBrowserL10n.Key = switch self {
        case .privacyCurtain: .curtain
        case .personInControl: .personInControl
        case .stopped: desktop ? .stoppedDesktop : .stoppedBrowser
        case .finished: desktop ? .finishedDesktop : .finishedBrowser
        case .tabClosed: desktop ? .noWindow : .tabClosed
        case .waitingForTab: desktop ? .waitingWindow : .waitingTab
        case .screenRecordingNotGranted: .screenRecording
        case .appNotApproved: .appNotApproved
        case .hostUnsupported: desktop ? .unsupportedDesktop : .unsupportedBrowser
        case .remoteUnsupported: .unsupportedRemote
        case .permissionDenied: .permissionDenied
        case .liveAccessOff: desktop ? .offDesktop : .offBrowser
        case .liveAccessViewOnly: desktop ? .viewOnlyDesktop : .viewOnlyBrowser
        case .liveAccessRevoked: .accessChanged
        case .disconnected: .reconnecting
        case .loadFailed: .loadFailed
        }
        return RemoteBrowserL10n.string(key, locale: locale)
    }

    public func symbolName(for surface: RemoteBrowserSurface) -> String {
        if surface == .desktop, self == .tabClosed || self == .waitingForTab { return "desktopcomputer" }
        return symbolName
    }

    /// Reasons that disable Take control (BrowserPreviewRouteScreen controlBlockedByReason).
    public var blocksControl: Bool {
        switch self {
        case .disconnected, .hostUnsupported, .remoteUnsupported, .permissionDenied, .stopped, .finished,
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
