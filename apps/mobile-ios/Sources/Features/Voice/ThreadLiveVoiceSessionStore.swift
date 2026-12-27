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
    /// The notice about the voice provider is showing, or a call moved to a computer where it needs its own start. No microphone is open.
    public private(set) var awaitsStart = false
    /// Who the notice names. Start waits while the computer is asked.
    private(set) var noticeProvider = LiveVoiceNoticeProvider.unknown
    /// The AI provider of the chat, which gets what the call sends there.
    private(set) var noticeChat: AIDataRecipient?
    @ObservationIgnored private var startsWhenAgreed = false
    /// Start was tapped on a computer without a voice provider. The call screen then sets one up.
    @ObservationIgnored private var opensSetup = false
    /// The call on screen started before anyone could be named.
    private var startedUnnamed = false
    @ObservationIgnored private var noticeTask: Task<Void, Never>?
    /// The call that just ended, readable until it is closed.
    public private(set) var endedCall: EndedLiveCall?
    /// What presents the call and draws its pill: a window's root overlay, or the composer that owns a private store.
    public private(set) var presenterID: UUID?

    private let audioManagerFactory: () -> any LiveVoiceAudioSessionManaging
    private let permissionAuthorizer: any VoicePermissionAuthorizing
    private let deinitCleanup = ThreadLiveVoiceDeinitCleanup()
    private let consent: LiveVoiceConsentStore?
    @ObservationIgnored private var client: (any GoatCoreLiveVoiceProviding)?
    private var startTask: Task<Void, Never>?
    /// The call is on its way to another thread. Its old session is closed and the new one is not up yet.
    private var isMoving = false
    @ObservationIgnored private var isInBackground = false

    public convenience init() {
        self.init(audioManagerFactory: { AVFoundationLiveVoiceAudioManager() }, consent: .shared)
    }

    /// Without `consent` a call starts at once.
    public init(
        audioManagerFactory: @escaping () -> any LiveVoiceAudioSessionManaging,
        permissionAuthorizer: any VoicePermissionAuthorizing = SystemVoicePermissionAuthorizer(),
        consent: LiveVoiceConsentStore? = nil
    ) {
        self.consent = consent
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
        isMoving || controller?.phase.isActiveSession ?? false
    }

    /// True when a call is minimized to its pill. A dropped call keeps the pill so it can be reopened.
    public var showsMinimizedPill: Bool {
        guard !isExpanded, activeTarget != nil else { return false }
        if awaitsStart || isMoving { return true }
        guard let phase = controller?.phase else { return false }
        return phase != .idle
    }

    /// True while there is a call, its notice or its summary to draw.
    public var hasContent: Bool { activeTarget != nil && (controller != nil || awaitsStart || endedCall != nil) }

    public func isPresentingCall(from presenterID: UUID) -> Bool {
        isExpanded && hasContent && self.presenterID == presenterID
    }

    // MARK: - Actions

    /// Starts a call for `target`. While a call runs this only expands it, whichever thread asked
    /// (RN `openLiveCall`, `state/liveCall.ts`): starting on another thread takes an explicit End first.
    /// The first call to a computer shows the notice, and `startAfterNotice` starts it.
    public func openOrResume(
        target: LiveVoiceV2Target,
        computerName: String?,
        client: (any GoatCoreLiveVoiceProviding)?,
        presenterID: UUID? = nil
    ) {
        self.presenterID = presenterID
        if isSessionActive, activeTarget != nil {
            isExpanded = true
            return
        }
        activeTarget = target
        self.computerName = computerName
        self.client = client
        endedCall = nil
        isExpanded = true
        startedUnnamed = false
        if needsNotice {
            waitForStart()
        } else if consent != nil, AIDataConsentGate.shared.isRequired {
            waitForStart(startsWhenAgreed: true)
        } else {
            start(target)
        }
    }

    /// The computer's voice provider was never named to the person.
    var needsNotice: Bool { startedUnnamed || activeTarget.flatMap { consent?.isAccepted(environmentID: $0.environmentID) } == false }

    func showNotice() { waitForStart() }

    /// Start call on the notice: this computer does not show it again. A notice that could not name who hears the call accepts nothing.
    /// It asks the computer once more instead.
    public func startAfterNotice() {
        guard awaitsStart, let target = activeTarget else { return }
        switch noticeProvider {
        case .loading, .checking: return
        case .unknown: return nameProvider()
        case .named, .computer:
            consent?.accept(environmentID: target.environmentID)
            // The notice names the chat's provider too, and what is said goes there as messages.
            if AIDataConsentGate.shared.isRequired, let noticeChat { AIDataConsentGate.shared.store.agree(to: noticeChat) }
        case .notSetUp:
            // A provider may have been set up on the computer since. Then the notice names it first.
            opensSetup = true
            return nameProvider()
        }
        start(target)
    }

    public func callAgain() {
        guard endedCall != nil, let target = activeTarget else { return }
        openOrResume(target: target, computerName: computerName, client: client, presenterID: presenterID)
    }

    private func waitForStart(startsWhenAgreed: Bool = false) {
        self.startsWhenAgreed = startsWhenAgreed
        opensSetup = false
        startedUnnamed = false
        startTask?.cancel()
        startTask = nil
        isMoving = false
        let previousController = controller
        byokViewModel?.clearAllDraftSecrets()
        controller = nil
        byokViewModel = nil
        deinitCleanup.update(controller: nil, byokViewModel: nil)
        awaitsStart = true
        nameProvider()
        if let previousController { Task { await previousController.endSession(reason: "replaced_by_new_session") } }
    }

    private func nameProvider() {
        noticeTask?.cancel()
        noticeChat = nil
        guard let client, let target = activeTarget else { noticeProvider = .unknown; return }
        noticeProvider = startsWhenAgreed ? .checking : .loading
        noticeTask = Task {
            async let answer = try? client.fetchLiveVoiceV2Capabilities(environmentID: target.environmentID)
            let chat = await Self.chatRecipient(of: target, computerName: computerName, client: client)
            guard isAsking(about: target), let current = activeTarget else { return }
            if startsWhenAgreed, !AIDataConsentGate.shared.needsQuestion(chat) {
                // A locked phone opens no microphone. The check runs again when the app is back.
                return isInBackground ? () : start(current)
            }
            startsWhenAgreed = false
            noticeProvider = .loading
            let capabilities = await answer
            guard isAsking(about: target) else { return }
            #if os(iOS)
            let hasWebRTC = true
            #else
            let hasWebRTC = false
            #endif
            noticeChat = chat
            noticeProvider = LiveVoiceNoticeProvider(capabilities, hasWebRTC: hasWebRTC, chosen: LiveVoiceCallParts().chosenTransport())
            let opens = opensSetup && noticeProvider == .notSetUp && !isInBackground
            opensSetup = false
            if opens, let current = activeTarget {
                startedUnnamed = consent != nil
                start(current)
            }
        }
    }

    /// The thread can change while the computer is asked. The notice then asks again about the new one.
    private func isAsking(about target: LiveVoiceV2Target) -> Bool {
        !Task.isCancelled && awaitsStart && activeTarget?.environmentID == target.environmentID && activeTarget?.threadID == target.threadID
    }

    private static func chatRecipient(
        of target: LiveVoiceV2Target, computerName: String?, client: any GoatCoreLiveVoiceProviding
    ) async -> AIDataRecipient {
        if let core = client as? any GoatCoreClientProtocol, let found = await ThreadAIProvider.find(
            threadID: HostScopedThreadID.format(environmentID: target.environmentID, threadID: target.threadID), computerID: target.environmentID, client: core
        ) { return found.recipient }
        return AIDataRecipient(computerID: target.environmentID, computerName: computerName, drivers: [])
    }

    /// A call that follows the person to another thread sends its words to that thread's provider.
    private func mayMove(to target: LiveVoiceV2Target) async -> Bool {
        guard checksMoves, let client else { return true }
        return !AIDataConsentGate.shared.needsQuestion(await Self.chatRecipient(of: target, computerName: computerName, client: client))
    }

    private var checksMoves: Bool { consent != nil && AIDataConsentGate.shared.isRequired }

    private func start(_ target: LiveVoiceV2Target) {
        awaitsStart = false
        isMoving = false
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

        controller = nextController
        byokViewModel = nextByok
        deinitCleanup.update(controller: nextController, byokViewModel: nextByok)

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

    public func expand() {
        guard hasContent else { return }
        isExpanded = true
    }

    /// Opens a thread of the call's computer from a work card: the call shrinks to its pill and keeps running
    /// (RN `openLiveThread`, `liveNavigation.ts`).
    public func openThread(_ threadID: String, navigate: (GoatThreadRef) -> Void) {
        guard let machineID else { return }
        minimize()
        navigate(GoatThreadRef(environmentId: machineID, threadId: threadID))
    }

    /// Voice follows the thread the person opens (RN `viewLiveThread`). A bot's call stays with its bot. Another
    /// computer never gets the microphone unasked: the old session closes and the pill offers to start there.
    public func followOpenedThread(_ thread: GoatThreadRef) {
        guard let current = activeTarget, current.botID == nil, endedCall == nil, awaitsStart || isSessionActive,
              let target = ThreadLiveVoiceEntryPolicy.resolveTarget(
                  threadID: thread.threadId, machineID: thread.environmentId, loadedMachineID: nil, threadTitle: nil
              ),
              target.threadID != current.threadID || target.environmentID != current.environmentID
        else { return }
        activeTarget = target
        if target.environmentID != current.environmentID {
            computerName = nil
            waitForStart()
        } else if awaitsStart {
            nameProvider()
        } else if let controller {
            let previous = startTask
            previous?.cancel()
            isMoving = true
            startTask = Task { @MainActor [weak self] in
                // One at a time: a move that is still closing its old session must not reopen over this one.
                await previous?.value
                guard !Task.isCancelled else { return }
                if self?.checksMoves == true {
                    // Words for the new thread must not reach the old one while its provider is looked up.
                    await controller.endSession(reason: "replaced_by_new_session")
                }
                let isAgreed = await self?.mayMove(to: target) ?? false
                guard !Task.isCancelled else { return }
                guard isAgreed else { self?.waitForStart(); return }
                await controller.startBestPcmSession(target: target, continuesCall: true)
                guard !Task.isCancelled, let self else { return }
                self.isMoving = false
                if self.isInBackground { await controller.handleBackgroundTransition() }
            }
        }
        Task { await nameTarget(target) }
    }

    /// The route carries no title, so the call takes it from the thread.
    private func nameTarget(_ target: LiveVoiceV2Target) async {
        guard let core = client as? any GoatCoreClientProtocol,
              let thread = try? await core.loadThreadDetail(
                  threadID: "\(target.environmentID)::\(target.threadID)",
                  machineID: target.environmentID
              ).summary,
              activeTarget == target else { return }
        computerName = thread.machineName
        guard !thread.title.isEmpty else { return }
        activeTarget = LiveVoiceV2Target(environmentID: target.environmentID, threadID: target.threadID, title: thread.title)
    }

    /// End from the call screen: what was said stays readable until it is closed (RN `endLiveCall(true)`).
    public func endCall() async {
        guard let current = controller, let ended = EndedLiveCall(current) else { return await endAndDismiss() }
        showSummary(ended)
        await current.endSession(reason: "user_end")
    }

    /// The computer ended the call by itself. Behind the pill it just goes away; on screen its words stay.
    func callDidGoIdle() {
        guard !isMoving, let current = controller, current.phase == .idle else { return }
        guard isExpanded, let ended = EndedLiveCall(current) else { return clearCall() }
        showSummary(ended)
    }

    private func showSummary(_ ended: EndedLiveCall) {
        startTask?.cancel()
        startTask = nil
        isMoving = false
        byokViewModel?.clearAllDraftSecrets()
        controller = nil
        byokViewModel = nil
        deinitCleanup.update(controller: nil, byokViewModel: nil)
        endedCall = ended
        isExpanded = true
    }

    public func endAndDismiss(reason: String = "user_end") async {
        startTask?.cancel()
        startTask = nil
        let currentController = controller
        byokViewModel?.clearAllDraftSecrets()
        clearCall()
        await currentController?.endSession(reason: reason)
    }

    /// A locked phone or another app closes the microphone. The call itself goes on (RN liveConversation.ts).
    public func handleBackgroundTransition() async {
        isInBackground = true
        byokViewModel?.clearAllDraftSecrets()
        guard let currentController = controller, !isMoving || currentController.phase.isActiveSession else { return }
        if !isSessionActive {
            startTask?.cancel()
            startTask = nil
        }
        await currentController.handleBackgroundTransition()
        if controller === currentController, !currentController.phase.isActiveSession {
            clearCall()
        }
    }

    public func handleForegroundTransition() async {
        isInBackground = false
        if awaitsStart, startsWhenAgreed { nameProvider() }
        await controller?.handleForegroundTransition()
    }

    private func clearCall() {
        isExpanded = false
        awaitsStart = false
        isMoving = false
        endedCall = nil
        client = nil
        activeTarget = nil
        computerName = nil
        controller = nil
        byokViewModel = nil
        presenterID = nil
        deinitCleanup.update(controller: nil, byokViewModel: nil)
    }
}
