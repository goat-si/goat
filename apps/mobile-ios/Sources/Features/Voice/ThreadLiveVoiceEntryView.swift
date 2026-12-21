import Observation
import SwiftUI

/// Pure trailing-slot entry resolution for Thread Detail Live Voice, matching RN
/// `ThreadComposer.tsx:1086-1091`, `LivePrimaryAction.tsx:17-41`, and `GlobalVoiceInputControl.tsx:42`.
///
/// Rules:
/// - Empty draft (no non-whitespace text, no staged attachments), not editing a queued message,
///   not a remote-machine thread (`goat2-remote:`), and valid local/host-scoped target -> `.liveVoice`.
/// - Any draft text, staged attachment, queued edit, or remote-machine thread -> `.standardSend`.
/// - When a Live Voice call is already active (minimized pill), the waveform trigger stays enabled
///   and re-expands the live overlay without restarting the session.
public enum ThreadLiveVoiceEntryPolicy: Equatable, Sendable {
    case liveVoice(target: LiveVoiceV2Target, enabled: Bool, isSessionActive: Bool)
    case standardSend

    public static func resolveTarget(
        threadID: String,
        machineID: String?,
        loadedMachineID: String?,
        threadTitle: String?
    ) -> LiveVoiceV2Target? {
        let trimmedThreadID = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedThreadID.isEmpty, !ThreadFloatingControlLogic.isRemoteMachineThread(trimmedThreadID) else {
            return nil
        }
        let parsedScope = HostScopedThreadID.parse(trimmedThreadID)
        let rawThreadID = (parsedScope?.threadID ?? trimmedThreadID).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !rawThreadID.isEmpty, !ThreadFloatingControlLogic.isRemoteMachineThread(rawThreadID) else {
            return nil
        }

        let candidates: [String?] = [
            parsedScope?.environmentID,
            machineID,
            loadedMachineID,
        ]
        guard let resolvedEnvID = candidates
            .compactMap({ $0?.trimmingCharacters(in: .whitespacesAndNewlines) })
            .first(where: { !$0.isEmpty }) else {
            return nil
        }

        let trimmedTitle = threadTitle?.trimmingCharacters(in: .whitespacesAndNewlines)
        let displayTitle = (trimmedTitle?.isEmpty == false) ? trimmedTitle! : "Live Voice"
        let target = LiveVoiceV2Target(
            environmentID: resolvedEnvID,
            threadID: rawThreadID,
            botID: nil,
            title: displayTitle
        )
        guard target.targetRef != nil else { return nil }
        return target
    }

    public static func resolve(
        threadID: String,
        machineID: String?,
        loadedMachineID: String?,
        threadTitle: String?,
        draftText: String,
        hasStagedAttachments: Bool,
        isEditingQueuedMessage: Bool,
        isThreadLoaded: Bool,
        isSending: Bool,
        isDictationBusy: Bool,
        connection: ComposerConnectionState,
        isMachineOffline: Bool = false,
        isStagingAttachments: Bool = false,
        awaitingQuestionAnswer: Bool,
        isSessionActive: Bool
    ) -> ThreadLiveVoiceEntryPolicy {
        let hasContent = !draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || hasStagedAttachments
        guard !hasContent, !isEditingQueuedMessage else {
            return .standardSend
        }
        guard let target = resolveTarget(
            threadID: threadID,
            machineID: machineID,
            loadedMachineID: loadedMachineID,
            threadTitle: threadTitle
        ) else {
            return .standardSend
        }

        let enabled = isSessionActive
            || (isThreadLoaded
                && !isSending
                && !isStagingAttachments
                && !isDictationBusy
                && connection.phase == .connected
                && !isMachineOffline
                && !awaitingQuestionAnswer)
        return .liveVoice(target: target, enabled: enabled, isSessionActive: isSessionActive)
    }
}

/// Fail-closed Live Voice provider used when a thread client does not conform to
/// `GoatCoreLiveVoiceProviding` (e.g., Preview mode); never silently falls back to dictation.
struct ThreadUnattachedLiveVoiceProvider: GoatCoreLiveVoiceProviding {
    private static let error = LiveVoiceV2Error.transportUnavailable(
        "Connect a paired computer to start a Live Voice conversation."
    )

    func fetchLiveVoiceV2Capabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities { throw Self.error }
    func createLiveVoiceV2Session(environmentID: String, request: LiveVoiceV2StartRequest) async throws -> LiveVoiceV2Started { throw Self.error }
    func openLiveVoiceV2Socket(environmentID: String, sessionID: String) async throws -> any LiveVoiceSocketChannel { throw Self.error }
    func fetchLiveVoiceCapabilities(environmentID: String) async throws -> LiveVoiceCapabilitiesSnapshot { throw Self.error }
    func bargeInLiveVoiceSession(environmentID: String, sessionID: String, request: LiveVoiceBargeInRequest) async throws -> LiveVoiceBargeInResponse { throw Self.error }
    func stopLiveVoiceSession(environmentID: String, sessionID: String) async throws { throw Self.error }
    func fetchLiveVoiceByokProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot { throw Self.error }
    func saveLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider, apiKey: String) async throws -> LiveVoiceByokConfigSnapshot { throw Self.error }
    func removeLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider) async throws -> LiveVoiceByokConfigSnapshot { throw Self.error }
    func updateLiveVoiceByokSettings(environmentID: String, settings: LiveVoiceSettings) async throws -> LiveVoiceByokConfigSnapshot { throw Self.error }
    func fetchLiveVoiceByokProviderVoices(environmentID: String, provider: LiveVoiceByokProvider) async throws -> [LiveVoiceVoiceOption] { throw Self.error }
    func synthesizeLiveVoiceByokTts(environmentID: String, request: LiveVoiceTtsRequest) async throws -> Data { throw Self.error }
}

/// Thread-safe teardown box released on `ThreadLiveVoiceSessionStore.deinit` so popping the
/// owning thread screen always cleans up audio & secrets without relying on `.onDisappear`
/// (which fires spuriously on iOS when `.fullScreenCover` presents or child routes push).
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

/// `@Observable` coordinator owning one Thread Detail Live Voice v2 session across expanded
/// overlay and minimized floating pill states (`GlobalVoiceInputControl.tsx:42` / `LiveOrb.tsx`).
@Observable
@MainActor
public final class ThreadLiveVoiceSessionStore {
    public private(set) var activeTarget: LiveVoiceV2Target?
    public private(set) var computerName: String?
    public private(set) var controller: LiveVoiceV2SessionController?
    public private(set) var byokViewModel: LiveVoiceByokViewModel?
    public var isExpanded: Bool = false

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

    /// True while a live voice session is connecting or active.
    public var isSessionActive: Bool {
        guard let phase = controller?.phase else { return false }
        return phase.isActiveSession
    }

    /// True when a call is minimized to the compact floating pill above the thread composer.
    public var showsMinimizedPill: Bool {
        guard !isExpanded, activeTarget != nil, let phase = controller?.phase else { return false }
        return phase != .idle
    }

    /// Starts a new Live Voice v2 session for `target`, or re-expands an active session on the
    /// same target without restarting audio or WebSocket media.
    public func openOrResume(
        target: LiveVoiceV2Target,
        computerName: String?,
        client: (any GoatCoreLiveVoiceProviding)?
    ) {
        if let existingTarget = activeTarget,
           existingTarget.environmentID == target.environmentID,
           existingTarget.targetRef == target.targetRef,
           let existingController = controller,
           existingController.phase.isActiveSession {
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
        guard controller?.phase.isActiveSession == true else {
            Task { await endAndDismiss(reason: "user_end") }
            return
        }
        isExpanded = false
    }

    public func expand() {
        guard controller != nil, activeTarget != nil else { return }
        isExpanded = true
    }

    public func endAndDismiss(reason: String = "user_end") async {
        startTask?.cancel()
        startTask = nil
        let currentController = controller
        let currentByok = byokViewModel
        isExpanded = false
        activeTarget = nil
        computerName = nil
        controller = nil
        byokViewModel = nil
        deinitCleanup.update(controller: nil, byokViewModel: nil)
        currentByok?.clearAllDraftSecrets()
        if let currentController {
            await currentController.endSession(reason: reason)
        }
    }

    public func handleBackgroundTransition() async {
        startTask?.cancel()
        startTask = nil
        byokViewModel?.clearAllDraftSecrets()
        guard let currentController = controller else { return }
        await currentController.handleBackgroundTransition()
        if !currentController.phase.isActiveSession {
            isExpanded = false
            activeTarget = nil
            computerName = nil
            controller = nil
            byokViewModel = nil
            deinitCleanup.update(controller: nil, byokViewModel: nil)
        }
    }
}

/// Tactile monochrome `"waveform"` Live Voice trigger rendered in the Thread Detail composer's
/// trailing action slot when the draft is empty (`LivePrimaryAction.tsx` + `DESIGN.md` `PHIL-03`).
public struct ThreadLiveVoiceEntryButton: View {
    @Environment(\.goatPalette) private var palette
    public let enabled: Bool
    public let isSessionActive: Bool
    public let action: () -> Void

    public init(
        enabled: Bool,
        isSessionActive: Bool,
        action: @escaping () -> Void
    ) {
        self.enabled = enabled
        self.isSessionActive = isSessionActive
        self.action = action
    }

    public var body: some View {
        let style = ComposerCapsuleStyle.resolved(for: palette)
        let fill = enabled ? style.sendEnabledBackground : style.sendDisabledBackground
        let ink = enabled ? style.sendEnabledForeground : style.sendDisabledForeground

        Button(action: action) {
            ZStack {
                Circle()
                    .fill(fill.color)
                    .frame(
                        width: ComposerCapsuleStyle.actionCircleSize,
                        height: ComposerCapsuleStyle.actionCircleSize
                    )
                Image(systemName: "waveform")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(ink.color)
            }
            .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(OpaqueComposerActionButtonStyle())
        .disabled(!enabled)
        .accessibilityLabel(isSessionActive ? "Open live voice" : "Start live voice")
        .accessibilityHint("Starts a live voice conversation for this thread")
    }
}

/// Compact floating pill shown above the Thread Detail composer when an active Live Voice call
/// is minimized, matching RN `GlobalVoiceInputControl.tsx:42` + `LiveCallPill` and Recessed
/// Precision (`INV-06` opaque card, `PHIL-03` tactile monochrome, `WCAG 2.2 AA`).
public struct ThreadLiveVoicePillView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Bindable public var store: ThreadLiveVoiceSessionStore

    public init(store: ThreadLiveVoiceSessionStore) {
        self.store = store
    }

    public var body: some View {
        if store.showsMinimizedPill, let controller = store.controller {
            pillBody(controller: controller)
        }
    }

    private func pillBody(controller: LiveVoiceV2SessionController) -> some View {
        let isError = controller.phase == .error
        let statusText: String = {
            if controller.isMuted && controller.phase.isActiveSession { return "Muted" }
            return controller.phase.displayLabel
        }()
        let symbolName: String = {
            if isError { return "exclamationmark.triangle.fill" }
            if controller.isMuted && controller.phase.isActiveSession { return "mic.slash.fill" }
            if controller.phase == .speaking { return "waveform.badge.mic" }
            if controller.phase == .connecting || controller.phase == .reconnecting || controller.phase == .thinking {
                return "ellipsis"
            }
            return "waveform"
        }()

        return HStack(spacing: 10) {
            Button {
                store.expand()
            } label: {
                HStack(spacing: 8) {
                    ZStack {
                        Circle()
                            .fill(isError ? palette.danger.color : (controller.isMuted ? palette.groupedCard.color : palette.primary.color))
                            .frame(width: 28, height: 28)
                        Image(systemName: symbolName)
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(
                                (isError || !controller.isMuted)
                                    ? palette.primaryForeground.color
                                    : palette.foreground.color
                            )
                    }

                    VStack(alignment: .leading, spacing: 1) {
                        Text(statusText)
                            .font(GoatTokens.Typography.pill)
                            .foregroundStyle(isError ? palette.danger.color : palette.foreground.color)
                            .lineLimit(1)

                        if controller.phase.isActiveSession {
                            Text(VoiceComposerPresentation.formatElapsed(controller.elapsedSeconds))
                                .font(GoatTokens.Typography.badge)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .goatTabularDigits()
                                .lineLimit(1)
                        }
                    }

                    Spacer(minLength: 0)
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Expand live voice, \(statusText)")

            if controller.canBargeIn {
                Button {
                    Task { await controller.bargeIn(reason: "pill_barge_in") }
                } label: {
                    Image(systemName: "hand.raised.fill")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(palette.primaryForeground.color)
                        .frame(width: 34, height: 34)
                        .background(palette.primary.color, in: Circle())
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Stop speaking")
            } else if controller.phase.isActiveSession {
                Button {
                    Task { await controller.toggleMute() }
                } label: {
                    Image(systemName: controller.isMuted ? "mic.slash.fill" : "mic.fill")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(controller.isMuted ? palette.primaryForeground.color : palette.foreground.color)
                        .frame(width: 34, height: 34)
                        .background(controller.isMuted ? palette.primary.color : palette.groupedCard.color, in: Circle())
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(controller.isMuted ? "Unmute" : "Mute")
            }

            Button {
                Task { await store.endAndDismiss(reason: "user_end") }
            } label: {
                Image(systemName: "phone.down.fill")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(palette.primaryForeground.color)
                    .frame(width: 34, height: 34)
                    .background(palette.danger.color, in: Circle())
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("End live voice")
        }
        .padding(.leading, 10)
        .padding(.trailing, 6)
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .animation(reduceMotion ? nil : .snappy(duration: 0.16), value: controller.phase)
    }
}

/// Platform-appropriate presentation host for Thread Detail Live Voice v2 (`.fullScreenCover` on
/// iOS, `.sheet` on macOS). Owns single-source background teardown and thread-switch cleanup,
/// deliberately omitting `.onDisappear` teardown so presenting `.fullScreenCover` or pushing
/// child thread routes while minimized never kills the active call.
struct ThreadLiveVoicePresentationModifier: ViewModifier {
    @Environment(\.goatPalette) private var palette
    @Environment(\.scenePhase) private var scenePhase
    @Bindable var store: ThreadLiveVoiceSessionStore
    let threadID: String

    func body(content: Content) -> some View {
        let presented = Binding<Bool>(
            get: { store.isExpanded && store.controller != nil && store.activeTarget != nil },
            set: { next in
                if !next && store.isExpanded {
                    store.minimize()
                }
            }
        )

        #if os(iOS)
        content
            .fullScreenCover(isPresented: presented) { overlayContent }
            .onChange(of: scenePhase) { _, next in
                if next == .background {
                    Task { await store.handleBackgroundTransition() }
                }
            }
            .onChange(of: threadID) { oldID, newID in
                if oldID != newID {
                    Task { await store.endAndDismiss(reason: "thread_switched") }
                }
            }
        #else
        content
            .sheet(isPresented: presented) { overlayContent }
            .onChange(of: scenePhase) { _, next in
                if next == .background {
                    Task { await store.handleBackgroundTransition() }
                }
            }
            .onChange(of: threadID) { oldID, newID in
                if oldID != newID {
                    Task { await store.endAndDismiss(reason: "thread_switched") }
                }
            }
        #endif
    }

    @ViewBuilder
    private var overlayContent: some View {
        if let controller = store.controller,
           let byokViewModel = store.byokViewModel,
           let target = store.activeTarget {
            LiveVoiceV2OverlayView(
                controller: controller,
                byokViewModel: byokViewModel,
                target: target,
                computerName: store.computerName,
                handlesBackgroundTransitions: false,
                onMinimize: { store.minimize() },
                onDismiss: {
                    Task { await store.endAndDismiss(reason: "user_end") }
                }
            )
            .environment(\.goatPalette, palette)
        }
    }
}
