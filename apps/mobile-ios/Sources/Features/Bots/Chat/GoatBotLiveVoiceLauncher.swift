import SwiftUI

/// Pure trailing-button resolution for `GoatBotComposerBar`, matching RN `GoatBotComposer.tsx:397-420`
/// and `LivePrimaryAction.tsx:24-39`:
/// - Active turn with empty draft -> `.stop`
/// - Active dictation recording -> `.stopAndSendDictation`
/// - Dictation transcribing/non-send phase -> `.hiddenDuringDictation`
/// - Empty draft + valid LiveVoiceV2 target -> `.liveVoice(target)` (launches `LiveVoiceV2OverlayView`, NEVER plain dictation)
/// - Non-empty draft (or no LiveVoiceV2 target) -> `.send(enabled:)`
public enum GoatBotComposerTrailingAction: Equatable, Sendable {
    case stop
    case stopAndSendDictation
    case hiddenDuringDictation
    case liveVoice(LiveVoiceV2Target, enabled: Bool)
    case send(enabled: Bool)

    public static func resolve(
        showsStop: Bool,
        staticLayout: Bool,
        dictationButtons: ComposerDictationButtons,
        hasDraft: Bool,
        chatCanSend: Bool,
        canSubmit: Bool,
        liveVoiceTarget: LiveVoiceV2Target?,
        dictationPhase: VoiceInputPhase
    ) -> GoatBotComposerTrailingAction {
        if showsStop {
            return .stop
        }
        if !staticLayout && dictationButtons.showsStopAndSend {
            return .stopAndSendDictation
        }
        if !staticLayout && !dictationButtons.showsSend {
            return .hiddenDuringDictation
        }
        if !hasDraft, let target = liveVoiceTarget {
            let micBusy = dictationPhase == .preparing
                || dictationPhase == .recording
                || dictationPhase == .transcribing
            let enabled = staticLayout ? chatCanSend : (chatCanSend && !micBusy)
            return .liveVoice(target, enabled: enabled)
        }
        return .send(enabled: canSubmit)
    }
}

/// Presentation item for launching `LiveVoiceV2OverlayView` from Bot Chat.
public struct GoatBotLiveVoicePresentation: Identifiable, Sendable, Equatable {
    public let id: String
    public let target: LiveVoiceV2Target
    public let computerName: String?

    public init(target: LiveVoiceV2Target, computerName: String?) {
        self.id = "\(target.environmentID)::\(target.targetRef ?? target.threadID)"
        self.target = target
        self.computerName = computerName
    }
}

/// Fail-closed Live Voice provider used only when the active client does not conform to
/// `GoatCoreLiveVoiceProviding` (e.g. Preview mode): never silently falls back to plain dictation.
struct GoatBotUnattachedLiveVoiceProvider: GoatCoreLiveVoiceProviding {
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

/// Owns the `LiveVoiceV2SessionController` and `LiveVoiceByokViewModel` for one Bot Chat Live Voice
/// presentation, starting the Live Voice v2 session on appear and tearing down audio + secrets cleanly on exit.
struct GoatBotLiveVoiceOverlayHost: View {
    @Environment(\.goatPalette) private var palette
    let presentation: GoatBotLiveVoicePresentation
    let onDismiss: () -> Void

    @State private var controller: LiveVoiceV2SessionController
    @State private var byokViewModel: LiveVoiceByokViewModel

    init(
        presentation: GoatBotLiveVoicePresentation,
        client: (any GoatCoreLiveVoiceProviding)?,
        onDismiss: @escaping () -> Void
    ) {
        self.presentation = presentation
        self.onDismiss = onDismiss
        let resolvedClient: any GoatCoreLiveVoiceProviding = client ?? GoatBotUnattachedLiveVoiceProvider()
        _controller = State(initialValue: LiveVoiceV2SessionController(client: resolvedClient))
        _byokViewModel = State(initialValue: LiveVoiceByokViewModel(
            client: resolvedClient,
            environmentID: presentation.target.environmentID
        ))
    }

    var body: some View {
        LiveVoiceV2OverlayView(
            controller: controller,
            byokViewModel: byokViewModel,
            target: presentation.target,
            computerName: presentation.computerName,
            onDismiss: onDismiss
        )
        .environment(\.goatPalette, palette)
        .task(id: presentation.id) {
            async let loadByok: Void = byokViewModel.load()
            await controller.startSession(
                target: presentation.target,
                offer: .localStt(format: .pcm16, sampleRateHz: 16_000)
            )
            _ = await loadByok
        }
        .onDisappear {
            byokViewModel.clearAllDraftSecrets()
            if controller.phase.isActiveSession {
                Task { await controller.endSession(reason: "user_end") }
            }
        }
    }
}

/// Platform-appropriate Live Voice v2 presentation (`.fullScreenCover` on iOS, `.sheet` on macOS).
struct GoatBotLiveVoicePresentationModifier: ViewModifier {
    @Binding var presentation: GoatBotLiveVoicePresentation?
    let client: (any GoatCoreLiveVoiceProviding)?
    let onDismiss: () -> Void

    func body(content: Content) -> some View {
        #if os(iOS)
        content.fullScreenCover(item: $presentation) { item in
            GoatBotLiveVoiceOverlayHost(presentation: item, client: client, onDismiss: onDismiss)
        }
        #else
        content.sheet(item: $presentation) { item in
            GoatBotLiveVoiceOverlayHost(presentation: item, client: client, onDismiss: onDismiss)
        }
        #endif
    }
}

/// Model picker sheet host extracted from `GoatBotChatView.swift` to keep every Chat file under 600 lines.
struct GoatBotModelPickerSheetHost: View {
    let viewModel: GoatBotFullViewModel

    var body: some View {
        let state = viewModel.activeModelState ?? viewModel.bot?.modelState
        let models = state?.availableModels ?? []
        let config = state?.configuration ?? ComposerConfiguration()
        ComposerModelPickerSheet(
            models: models,
            currentConfig: config,
            initialStage: .effort,
            canUpdateRuntime: state?.canUpdateRuntime ?? false,
            mode: .twoStage
        ) { nextConfig in
            viewModel.updateModel(nextConfig)
        }
    }
}
