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

/// Hands a bot call to the voice store as soon as it is asked for. From there the call has its own life: it shrinks to
/// the pill and outlives this chat. Draws nothing.
struct GoatBotLiveVoiceOverlayHost: View {
    let presentation: GoatBotLiveVoicePresentation
    let client: (any GoatCoreLiveVoiceProviding)?
    var store: ThreadLiveVoiceSessionStore = .shared
    var presenterID: UUID?
    let onDismiss: () -> Void

    var body: some View {
        Color.clear
            .accessibilityHidden(true)
            .onAppear {
                if store === ThreadLiveVoiceSessionStore.shared, let core = client as? any GoatCoreClientProtocol {
                    GoatBotLiveVoiceMachineWatch.shared.follow(client: core)
                }
                store.openOrResume(
                    target: presentation.target, computerName: presentation.computerName, client: client, presenterID: presenterID
                )
                onDismiss()
            }
    }
}

/// Bot calls run in the app-wide store, as thread calls do. Without the root voice overlay nothing would draw the pill
/// elsewhere, so the call then belongs to this chat and ends with it.
struct GoatBotLiveVoicePresentationModifier: ViewModifier {
    @Environment(\.liveVoiceRootHostID) private var rootHostID
    let presentation: GoatBotLiveVoicePresentation?
    let chatID: String?
    let client: (any GoatCoreLiveVoiceProviding)?
    let onDismiss: () -> Void
    @State private var ownStore = ThreadLiveVoiceSessionStore()
    @State private var presenterID = UUID()

    private var store: ThreadLiveVoiceSessionStore { rootHostID == nil ? ownStore : .shared }

    func body(content: Content) -> some View {
        content
            .background {
                if let presentation {
                    GoatBotLiveVoiceOverlayHost(
                        presentation: presentation, client: client, store: store, presenterID: rootHostID ?? presenterID, onDismiss: onDismiss
                    )
                    .id(presentation.id)
                }
            }
            .overlay(alignment: .top) {
                if rootHostID == nil { ThreadLiveVoicePillView(store: ownStore).padding(.top, 8) }
            }
            .modifier(ThreadLiveVoicePresentationModifier(
                store: store, presenterID: presenterID, ownsLifecycle: rootHostID == nil,
                boundThreadID: rootHostID == nil ? chatID : nil, onOpenThread: nil
            ))
    }
}

/// Model picker sheet host extracted from `GoatBotChatView.swift` to keep every Chat file under 600 lines.
struct GoatBotModelPickerSheetHost: View {
    let viewModel: GoatBotFullViewModel

    private var favorites: ComposerFavoritesSource? {
        guard let client = viewModel.liveVoiceClient as? any GoatCoreClientProtocol, let machineID = viewModel.bot?.machineID else { return nil }
        return ComposerFavoritesSource(client: client, environmentID: machineID)
    }

    var body: some View {
        let state = viewModel.activeModelState ?? viewModel.bot?.modelState
        let models = state?.availableModels ?? []
        let config = state?.configuration ?? ComposerConfiguration()
        ComposerModelPickerSheet(
            models: models,
            currentConfig: config,
            initialStage: .effort,
            canUpdateRuntime: state?.canUpdateRuntime ?? false,
            mode: .twoStage,
            favorites: favorites
        ) { nextConfig in
            viewModel.updateModel(nextConfig)
        }
    }
}
