import Foundation
import Observation

/// Ends the call and clears provider key drafts when a composer-owned store is released. The app-wide
/// store lives as long as the app and never reaches this path.
private final class ThreadLiveVoiceDeinitCleanup: @unchecked Sendable {
    private let lock = NSLock()
    private var controller: LiveVoiceV2SessionController?
    private var byokViewModel: LiveVoiceByokViewModel?

    func update(controller: LiveVoiceV2SessionController?, byokViewModel: LiveVoiceByokViewModel?) {
        lock.withLock {
            self.controller = controller
            self.byokViewModel = byokViewModel
        }
    }

    func triggerCleanup(reason: String) {
        let (ctrl, byok) = lock.withLock { () -> (LiveVoiceV2SessionController?, LiveVoiceByokViewModel?) in
            let c = controller
            let b = byokViewModel
            controller = nil
            byokViewModel = nil
            return (c, b)
        }
        guard ctrl != nil || byok != nil else { return }
        Task { @MainActor in
            byok?.clearAllDraftSecrets()
            await ctrl?.endSession(reason: reason)
        }
    }
}

/// Owns one Live Voice v2 call across the full-screen call view and the floating pill (RN `state/liveCall.ts`,
/// `LiveOrb.tsx`).
///
/// `shared` is the app-wide call that keeps running while the person moves between threads. Composers use it only
/// when `liveVoiceOverlayMount` is installed at the app root, because that mount draws the pill that returns to the
/// call. Without the mount a composer owns a private store, and the call ends with its thread.
@Observable
@MainActor
public final class ThreadLiveVoiceSessionStore {
    public static let shared = ThreadLiveVoiceSessionStore()

    public private(set) var activeTarget: LiveVoiceV2Target?
    public private(set) var computerName: String?
    public private(set) var controller: LiveVoiceV2SessionController?
    public private(set) var byokViewModel: LiveVoiceByokViewModel?
    public var isExpanded: Bool = false
    /// The window whose root overlay draws this call's pill. Nil for a composer-owned store.
    public private(set) var hostID: UUID?
    /// The view that presents the expanded call: a window's root overlay, or a composer inside a sheet.
    public private(set) var presenterID: UUID?

    private let audioManagerFactory: () -> any LiveVoiceAudioSessionManaging
    private let permissionAuthorizer: any VoicePermissionAuthorizing
    private let deinitCleanup = ThreadLiveVoiceDeinitCleanup()
    private var startTask: Task<Void, Never>?

    public init(
        audioManagerFactory: @escaping () -> any LiveVoiceAudioSessionManaging = { AVFoundationLiveVoiceAudioManager() },
        permissionAuthorizer: any VoicePermissionAuthorizing = SystemVoicePermissionAuthorizer()
    ) {
        self.audioManagerFactory = audioManagerFactory
        self.permissionAuthorizer = permissionAuthorizer
    }

    deinit {
        deinitCleanup.triggerCleanup(reason: "store_deallocated")
    }

    // MARK: - Call state

    public var threadID: String? { activeTarget?.threadID }
    public var threadTitle: String? { activeTarget?.title }
    public var machineID: String? { activeTarget?.environmentID }
    public var elapsedSeconds: Int { controller?.elapsedSeconds ?? 0 }
    public var isMuted: Bool { controller?.isMuted ?? false }
    public var isSpeaking: Bool { controller?.phase == .speaking }

    /// True once the host session is up, until it drops or ends.
    public var isConnected: Bool {
        switch controller?.phase {
        case .listening, .thinking, .speaking: return true
        case .idle, .connecting, .reconnecting, .error, nil: return false
        }
    }

    /// True while a live voice session is connecting or active.
    public var isSessionActive: Bool {
        controller?.phase.isActiveSession ?? false
    }

    /// True when a call is minimized to its pill. A dropped call keeps the pill so it can be reopened.
    public var showsMinimizedPill: Bool {
        guard !isExpanded, activeTarget != nil, let phase = controller?.phase else { return false }
        return phase != .idle
    }

    public func isPresentingCall(from presenterID: UUID) -> Bool {
        isExpanded && controller != nil && activeTarget != nil && self.presenterID == presenterID
    }

    // MARK: - Actions

    /// Starts a call for `target`. While a call runs this only expands it, whichever thread asked
    /// (RN `openLiveCall`, `state/liveCall.ts`): starting on another thread takes an explicit End first.
    public func openOrResume(
        target: LiveVoiceV2Target,
        computerName: String?,
        client: (any GoatCoreLiveVoiceProviding)?,
        hostID: UUID? = nil,
        presenterID: UUID? = nil
    ) {
        self.hostID = hostID
        self.presenterID = presenterID
        if isSessionActive, activeTarget != nil {
            isExpanded = true
            return
        }

        let previousController = controller
        let previousByok = byokViewModel
        startTask?.cancel()

        let resolvedClient: any GoatCoreLiveVoiceProviding = client ?? ThreadUnattachedLiveVoiceProvider()
        let nextController = LiveVoiceV2SessionController(
            client: resolvedClient,
            audioManager: audioManagerFactory(),
            permissionAuthorizer: permissionAuthorizer
        )
        let nextByok = LiveVoiceByokViewModel(
            client: resolvedClient,
            environmentID: target.environmentID
        )

        activeTarget = target
        self.computerName = computerName
        controller = nextController
        byokViewModel = nextByok
        deinitCleanup.update(controller: nextController, byokViewModel: nextByok)
        isExpanded = true

        startTask = Task { @MainActor [weak self] in
            if let previousController {
                previousByok?.clearAllDraftSecrets()
                await previousController.endSession(reason: "replaced_by_new_session")
            }
            guard !Task.isCancelled, let self, self.controller === nextController else { return }
            async let loadByok: Void = nextByok.load()
            await nextController.startBestPcmSession(target: target)
            _ = await loadByok
        }
    }

    public func minimize() {
        guard isSessionActive else {
            Task { await endAndDismiss(reason: "user_end") }
            return
        }
        isExpanded = false
    }

    /// Reopens the call. `presenterID` is the view whose pill was tapped; it presents the call from now on.
    public func expand(from presenterID: UUID? = nil) {
        guard controller != nil, activeTarget != nil else { return }
        if let presenterID { self.presenterID = presenterID }
        isExpanded = true
    }

    /// Opens a thread of the call's computer from a work card: the call shrinks to its pill and keeps running
    /// (RN `openLiveThread`, `liveNavigation.ts`).
    public func openThread(_ threadID: String, navigate: (GoatThreadRef) -> Void) {
        guard let machineID else { return }
        minimize()
        navigate(GoatThreadRef(environmentId: machineID, threadId: threadID))
    }

    /// The window's sheets closed. A call presented from inside one lost its presenter, so it goes to the root pill.
    public func presentedLayersDidClose(hostID: UUID) {
        guard self.hostID == hostID, presenterID != hostID, isExpanded else { return }
        minimize()
    }

    public func endAndDismiss(reason: String = "user_end") async {
        startTask?.cancel()
        startTask = nil
        let currentController = controller
        byokViewModel?.clearAllDraftSecrets()
        clearCall()
        await currentController?.endSession(reason: reason)
    }

    public func handleBackgroundTransition() async {
        startTask?.cancel()
        startTask = nil
        byokViewModel?.clearAllDraftSecrets()
        guard let currentController = controller else { return }
        await currentController.handleBackgroundTransition()
        if controller === currentController, !currentController.phase.isActiveSession {
            clearCall()
        }
    }

    private func clearCall() {
        isExpanded = false
        activeTarget = nil
        computerName = nil
        controller = nil
        byokViewModel = nil
        hostID = nil
        presenterID = nil
        deinitCleanup.update(controller: nil, byokViewModel: nil)
    }
}
