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
    /// The orchestration operate scope for this device, independent of host capabilities.
    public var canOperate: Bool

    public init(previewFrames: Bool, liveControl: Bool, computerUseStop: Bool, canOperate: Bool = false) {
        self.previewFrames = previewFrames
        self.liveControl = liveControl
        self.computerUseStop = computerUseStop
        self.canOperate = canOperate
    }

    public init(wire: [String], canOperate: Bool = false) {
        let set = Set(wire)
        self.init(
            previewFrames: set.contains("browser_preview_frames"),
            liveControl: set.contains("live_view_control"),
            computerUseStop: set.contains("computer_use_stop"),
            canOperate: canOperate
        )
    }

    public static let all = RemoteBrowserCapabilities(previewFrames: true, liveControl: true, computerUseStop: true, canOperate: true)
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
        case .disconnected: RemoteBrowserL10n.string(.machineNotConnected)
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
public enum RemoteBrowserSessionState: Equatable, Sendable {
    case disconnected
    case connected(generation: UInt64)
}

public protocol RemoteBrowserServiceProtocol: Sendable {
    func sessionStates() -> AsyncStream<RemoteBrowserSessionState>
    func capabilities() async throws -> RemoteBrowserCapabilities
    func liveAccess(surface: RemoteBrowserSurface) async throws -> RemoteBrowserLiveAccess
    func listTabs(threadId: String) async throws -> [RemoteBrowserTab]
    func tabUpdates(threadId: String) -> AsyncStream<[RemoteBrowserTab]>
    /// Whether an agent step runs in the thread and whether agent control is stopped, now and after every change.
    func agentActivity(threadId: String) -> AsyncStream<RemoteBrowserAgentActivity>
    /// Stays open across a reconnect, like the RN frames atom (switchMap over the session): it reports
    /// unavailable("disconnected") while the session is gone and resumes frames when it returns.
    func frames(surface: RemoteBrowserSurface, threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserFrameEvent>
    /// The same at the highest rate the host has, for the full view. Small cards use `frames`.
    func fullViewFrames(surface: RemoteBrowserSurface, threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserFrameEvent>
    /// nil means the session closed and the host dropped every lease on it.
    func controlUpdates(surface: RemoteBrowserSurface, threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserControlState?>
    func takeControl(surface: RemoteBrowserSurface, threadId: String, tabId: String?) async throws -> RemoteBrowserControlState?
    func releaseControl(surface: RemoteBrowserSurface, threadId: String, tabId: String?) async throws -> RemoteBrowserControlState?
    /// Sends one input event and returns the session generation it went out on. With a non-nil session the event
    /// goes out only on that generation: if the connection has been replaced, the send throws .disconnected
    /// (checked against the connection used for the send, before anything is written to it). The rest of an
    /// action (a click's mouse-up) passes the generation its first event returned.
    @discardableResult
    func sendInput(
        surface: RemoteBrowserSurface, threadId: String, tabId: String?, event: RemoteBrowserInputEvent, session: UInt64?
    ) async throws -> UInt64
    /// A reply whose tabId differs from the request means the host opened the address in a new tab.
    func navigate(threadId: String, tabId: String?, url: String) async throws -> RemoteBrowserControlState?
    /// Opens the address in a tab of its own and returns that tab. No lease is needed or given.
    func openTab(threadId: String, url: String) async throws -> RemoteBrowserControlState?
    func stopBrowserControl(surface: RemoteBrowserSurface, reason: String) async throws
    /// Thread-scoped stop so remote-machine (`goat2-remote:`) live views forward `machine` to the
    /// target peer instead of stopping computer use on the local hub (`P1-26`).
    func stopBrowserControl(surface: RemoteBrowserSurface, threadId: String, reason: String) async throws
    /// Resumes computer use / remote browser control in-sheet (`resume_computer_use`, `U-P2-2`).
    func resumeBrowserControl(surface: RemoteBrowserSurface, threadId: String) async throws
    /// Closes one host-served browser tab (`live_view_close_tab`, `U-P0-4`).
    func closeTab(threadId: String, tabId: String) async throws
}

public extension RemoteBrowserServiceProtocol {
    func agentActivity(threadId: String) -> AsyncStream<RemoteBrowserAgentActivity> { AsyncStream { $0.finish() } }

    func fullViewFrames(surface: RemoteBrowserSurface, threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserFrameEvent> {
        frames(surface: surface, threadId: threadId, tabId: tabId)
    }

    func stopBrowserControl(surface: RemoteBrowserSurface, threadId: String, reason: String) async throws {
        _ = threadId
        try await stopBrowserControl(surface: surface, reason: reason)
    }

    func resumeBrowserControl(surface: RemoteBrowserSurface, threadId: String) async throws {
        _ = surface
        _ = threadId
        throw RemoteBrowserServiceError.refused(
            reason: "not_available",
            message: "Resume computer use is not available on this host."
        )
    }

    func openTab(threadId: String, url: String) async throws -> RemoteBrowserControlState? {
        throw RemoteBrowserServiceError.refused(reason: "not_available", message: RemoteBrowserL10n.string(.newTabUnavailable))
    }

    func closeTab(threadId: String, tabId: String) async throws {
        _ = threadId
        _ = tabId
        throw RemoteBrowserServiceError.refused(
            reason: "not_available",
            message: RemoteBrowserL10n.string(.closeTabUnavailable)
        )
    }
}
