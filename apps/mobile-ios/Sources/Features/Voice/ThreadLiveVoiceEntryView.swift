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
        isSessionActive: Bool,
        isOffered: Bool = true
    ) -> ThreadLiveVoiceEntryPolicy {
        let hasContent = !draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || hasStagedAttachments
        guard isOffered, !hasContent, !isEditingQueuedMessage else {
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
    private static var error: LiveVoiceV2Error {
        .transportUnavailable(GoatL10n.sourceText("Connect a paired computer to start a Live Voice conversation."))
    }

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
        .accessibilityLabel(isSessionActive ? GoatL10n.sourceText("Open live voice") : GoatL10n.sourceText("Start live voice"))
        .accessibilityHint(GoatL10n.sourceText("Starts a live voice conversation for this thread"))
    }
}

/// The call pill inside the Thread Detail composer when no root overlay is mounted to draw `LiveCallPillView`.
public struct ThreadLiveVoicePillView: View {
    private let store: ThreadLiveVoiceSessionStore

    public init(store: ThreadLiveVoiceSessionStore) {
        self.store = store
    }

    public var body: some View {
        LiveCallPillView(store: store)
    }
}

/// Presents the expanded call (`.fullScreenCover` on iOS, `.sheet` on macOS) from the root overlay or from a composer.
///
/// It never ends the call from `.onDisappear`: presenting the cover and pushing pages both fire that.
struct ThreadLiveVoicePresentationModifier: ViewModifier {
    @Environment(\.goatPalette) private var palette
    @Environment(\.scenePhase) private var scenePhase
    let store: ThreadLiveVoiceSessionStore
    let presenterID: UUID
    /// Follows the app into the background and back. The root overlay does that from the app's own window.
    let ownsLifecycle: Bool
    /// Set only by a composer that owns its call: switching to another thread then ends it.
    var boundThreadID: String?
    let onOpenThread: ((GoatThreadRef) -> Void)?

    func body(content: Content) -> some View {
        presenting(content)
            .onChange(of: scenePhase) { _, next in
                guard ownsLifecycle else { return }
                if next == .background { Task { await store.handleBackgroundTransition() } }
                if next == .active { Task { await store.handleForegroundTransition() } }
            }
            .onChange(of: store.controller?.phase) { previous, next in
                // A new call begins idle too, in the place of one that had dropped.
                if next == .idle, previous?.isActiveSession == true { store.callDidGoIdle() }
            }
            .onChange(of: boundThreadID) { previous, next in
                guard previous != nil, next != nil else { return }
                Task { await store.endAndDismiss(reason: "thread_switched") }
            }
    }

    private func presenting(_ content: Content) -> some View {
        let presented = Binding<Bool>(
            get: { store.isPresentingCall(from: presenterID) },
            set: { next in
                if !next && store.isPresentingCall(from: presenterID) { store.minimize() }
            }
        )
        #if os(iOS)
        return content.fullScreenCover(isPresented: presented) { modalContent }
        #else
        return content.sheet(isPresented: presented) { modalContent }
        #endif
    }

    /// VoiceOver stays in the notice and the call. On iOS the app is in another window, see VoiceOverlayWindowHost.
    private var modalContent: some View {
        overlayContent
            .accessibilityElement(children: .contain)
            .accessibilityAddTraits(.isModal)
    }

    @ViewBuilder
    private var overlayContent: some View {
        if let target = store.activeTarget, store.awaitsStart {
            LiveVoiceNoticeView(
                target: target, computerName: store.computerName, provider: store.noticeProvider, chat: store.noticeChat,
                onStart: { store.startAfterNotice() },
                onCancel: { Task { await store.endAndDismiss() } }
            )
            .environment(\.goatPalette, palette)
        } else if let target = store.activeTarget, let ended = store.endedCall {
            LiveVoiceEndedCallView(
                call: ended, target: target, computerName: store.computerName,
                onCallAgain: { store.callAgain() },
                onClose: { Task { await store.endAndDismiss() } }
            )
            .environment(\.goatPalette, palette)
        } else if let controller = store.controller,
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
                },
                onEnd: { Task { await store.endCall() } },
                onOpenThread: onOpenThread.map { navigate in
                    { threadID in store.openThread(threadID, navigate: navigate) }
                },
                onAskAgain: store.needsNotice ? { store.showNotice() } : nil
            )
            .environment(\.goatPalette, palette)
        }
    }
}
