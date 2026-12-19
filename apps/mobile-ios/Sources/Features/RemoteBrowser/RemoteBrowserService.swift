import Foundation

// MARK: - Contract

/// What the host says this phone may do (goat2.phoneCapabilities).
public struct RemoteBrowserCapabilities: Equatable, Sendable {
    /// browser_preview_frames: live JPEG frames of the agent's browser tabs.
    public var previewFrames: Bool
    /// live_view_control: take control, input, history, reload and opening an address.
    public var liveControl: Bool
    /// computer_use_stop: the Stop browser control button.
    public var computerUseStop: Bool

    public init(previewFrames: Bool, liveControl: Bool, computerUseStop: Bool) {
        self.previewFrames = previewFrames
        self.liveControl = liveControl
        self.computerUseStop = computerUseStop
    }

    public init(wire: [String]) {
        let set = Set(wire)
        self.init(
            previewFrames: set.contains("browser_preview_frames"),
            liveControl: set.contains("live_view_control"),
            computerUseStop: set.contains("computer_use_stop")
        )
    }

    public static let all = RemoteBrowserCapabilities(previewFrames: true, liveControl: true, computerUseStop: true)
}

/// The owner's remote live access setting for browser tabs (remoteLiveAccess.logic.ts): off blocks the picture,
/// view only shows it without control.
public enum RemoteBrowserLiveAccess: String, Equatable, Sendable {
    case watchAndControl
    case viewOnly
    case off
}

public enum RemoteBrowserServiceError: Error, Equatable, Sendable {
    /// The paired session closed (Goat2WireClosedError or a structured disconnected code).
    case disconnected
    /// The host refused with a structured reason (live_access_off, permission_denied, not_available, ...).
    case refused(reason: String, message: String)
    /// Any other failure, with the host's message.
    case failed(String)

    public var message: String {
        switch self {
        case .disconnected: "Machine is not connected."
        case let .refused(_, message): message
        case let .failed(message): message
        }
    }

    /// Only a structured disconnect clears pending releases (isLiveViewSessionClosedError).
    public var isSessionClosed: Bool { self == .disconnected }

    /// classifyLiveViewError.
    public var unavailableReason: RemoteBrowserUnavailableReason {
        switch self {
        case .disconnected: .disconnected
        case let .refused(reason, _): RemoteBrowserUnavailableReason(wireReason: reason)
        case .failed: .loadFailed
        }
    }
}

/// The host calls behind the remote browser screen. Each maps to one GOAT 2 RPC: goat2.phoneCapabilities,
/// the browser owners stream, goat2.subscribePreviewFrames (maxWidth 960, 200 ms), goat2.subscribeLiveViewControl,
/// goat2.liveViewTakeControl, goat2.liveViewReleaseControl, goat2.liveViewInput, goat2.liveViewNavigate and
/// stop_computer_use.
public protocol RemoteBrowserServiceProtocol: Sendable {
    func capabilities() async throws -> RemoteBrowserCapabilities
    func liveAccess() async throws -> RemoteBrowserLiveAccess
    func listTabs(threadId: String) async throws -> [RemoteBrowserTab]
    func tabUpdates(threadId: String) -> AsyncStream<[RemoteBrowserTab]>
    /// Stays open across a reconnect, like the RN frames atom (switchMap over the session): it reports
    /// unavailable("disconnected") while the session is gone and resumes frames when it returns.
    func frames(threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserFrameEvent>
    /// nil means the session closed and the host dropped every lease on it.
    func controlUpdates(threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserControlState?>
    func takeControl(threadId: String, tabId: String?) async throws -> RemoteBrowserControlState?
    func releaseControl(threadId: String, tabId: String?) async throws -> RemoteBrowserControlState?
    func sendInput(threadId: String, tabId: String?, event: RemoteBrowserInputEvent) async throws
    /// A reply whose tabId differs from the request means the host opened the address in a new tab.
    func navigate(threadId: String, tabId: String?, url: String) async throws -> RemoteBrowserControlState?
    func stopBrowserControl(reason: String) async throws
}
