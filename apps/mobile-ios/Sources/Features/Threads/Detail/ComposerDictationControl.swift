import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Mic between the model control and the trailing control (RN `ThreadComposer.tsx:1049-1058`,
/// `ComposerDictationControl.tsx:391-461`), driven by the 11C `VoiceInputViewModel` presentation.
struct ComposerDictationControl: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let voice: VoiceInputViewModel
    /// False in Demo Mode: dictation may download the system's speech model, and the demo uses no network.
    var isOffered = true
    let onStart: () -> Void
    let onConfirm: () -> Void
    let onCancel: () -> Void

    var body: some View {
        let presentation = voice.presentation
        let showsBoth = presentation.leadingAction == .cancel && presentation.trailingAction == .confirm
        HStack(spacing: showsBoth ? ComposerDictationLayout.cancelConfirmSpacing : 0) {
            if presentation.leadingAction == .cancel {
                iconButton(
                    "xmark", label: GoatL10n.sourceText("Cancel dictation", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
                    tint: palette.iconMuted.color, action: onCancel
                )
            }
            if presentation.trailingAction == .confirm {
                Button(action: onConfirm) {
                    ZStack {
                        // Filled ink disc: Confirm reads as the action, Cancel as a quiet mark beside it.
                        Circle()
                            .fill(presentation.confirmationEnabled ? palette.foreground.color : palette.groupedCard.color)
                            .frame(width: ComposerDictationLayout.confirmDiameter, height: ComposerDictationLayout.confirmDiameter)
                        if presentation.confirmationEnabled {
                            Image(systemName: "checkmark")
                                .font(.system(size: 14, weight: .semibold))
                                .foregroundStyle(palette.screen.color)
                        } else {
                            ProgressView().controlSize(.small)
                        }
                    }
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(!presentation.confirmationEnabled)
                .accessibilityLabel(
                    presentation.confirmationEnabled
                        ? GoatL10n.sourceText("Finish dictation", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
                        : (presentation.statusLabel ?? GoatL10n.sourceText("Preparing voice input", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                )
            } else if isOffered, voice.isAvailable {
                let opensSettings = ComposerDictationButtons.opensSettings(voice.state)
                iconButton("mic", label: opensSettings ? GoatL10n.sourceText("Open microphone settings", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : GoatL10n.sourceText("Start dictation", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) {
                    if opensSettings {
                        onCancel()
                        ComposerAttachmentPickers.openSettings()
                    } else {
                        onStart()
                    }
                }
            }
        }
    }

    private func iconButton(_ symbol: String, label: String, tint: Color? = nil, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 17, weight: .regular))
                .foregroundStyle(tint ?? palette.icon.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}

/// The recording pair's geometry. Cancel throws the recording away and Confirm keeps it, so their 44 pt touch areas never
/// touch: a slip of a point or two lands in the gap, not on the other button.
enum ComposerDictationLayout {
    static let cancelConfirmSpacing: CGFloat = 12
    static let confirmDiameter: CGFloat = 32
}

/// Dictation status above the capsule: "Preparing", "Recording m:ss on this device", "Transcribing…", or the error
/// with "Dismiss voice input error" (RN `ComposerDictationControl.tsx:316-378`).
struct ComposerDictationStatusRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let voice: VoiceInputViewModel

    var body: some View {
        let presentation = voice.presentation
        if let status = presentation.statusLabel, presentation.statusKind != nil {
            let isError = presentation.statusKind == .error || presentation.statusKind == .permissionDenied
            HStack(spacing: 6) {
                Text(status)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(isError ? palette.danger.color : palette.foregroundMuted.color)
                    .lineLimit(2)
                if isError {
                    Button {
                        voice.dismissError()
                    } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                            .goatMinTouchTarget()
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(GoatL10n.sourceText("Dismiss voice input error", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                }
            }
            .padding(.horizontal, 6)
            .accessibilityElement(children: .combine)
        }
    }
}

/// Which dictation buttons show and how VoiceOver names them (RN `ComposerDictationControl.tsx:391-461`,
/// `ThreadComposer.tsx:1171-1177`). Pure so every phase is testable without rendering.
public struct ComposerDictationButtons: Sendable, Equatable {
    public enum Primary: Sendable, Equatable {
        case mic(accessibilityLabel: String, opensSettings: Bool)
        case confirm(accessibilityLabel: String, enabled: Bool)
    }

    public let cancelAccessibilityLabel: String?
    public let primary: Primary?
    /// The send control is replaced by arrow.up "Stop and send" while recording.
    public let showsStopAndSend: Bool
    /// The normal send / steer / stop control is visible.
    public let showsSend: Bool

    /// RN: only a permanent microphone denial turns the mic into "Open microphone settings".
    public static func opensSettings(_ state: VoiceInputState) -> Bool {
        (state.phase == .error || state.phase == .permissionDenied) && state.errorAction == .openSettings
    }

    public static func resolve(state: VoiceInputState, isAvailable: Bool, elapsedSeconds: Int = 0) -> ComposerDictationButtons {
        let presentation = VoiceComposerPresentation.resolve(state: state, elapsedSeconds: elapsedSeconds)
        let primary: Primary?
        if presentation.trailingAction == .confirm {
            primary = .confirm(
                accessibilityLabel: presentation.confirmationEnabled
                    ? GoatL10n.sourceText("Finish dictation")
                    : (presentation.statusLabel ?? GoatL10n.sourceText("Preparing voice input")),
                enabled: presentation.confirmationEnabled
            )
        } else if isAvailable {
            let opensSettings = opensSettings(state)
            primary = .mic(
                accessibilityLabel: opensSettings
                    ? GoatL10n.sourceText("Open microphone settings") : GoatL10n.sourceText("Start dictation"),
                opensSettings: opensSettings
            )
        } else {
            primary = nil
        }
        return ComposerDictationButtons(
            cancelAccessibilityLabel: presentation.leadingAction == .cancel ? GoatL10n.sourceText("Cancel dictation") : nil,
            primary: primary,
            showsStopAndSend: !presentation.showsSend && state.phase == .recording,
            showsSend: presentation.showsSend
        )
    }
}

extension ComposerDictationButtons {
    /// Stop and send sends only when the recording became a committed, non-empty transcript, dictation is idle
    /// again and the draft can be sent (RN useVoiceInputController.ts:97-108).
    public static func shouldSendAfterStop(transcript: String?, phaseAfter: VoiceInputPhase, canSend: Bool) -> Bool {
        guard let transcript, !transcript.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
        return phaseAfter == .idle && canSend
    }
}

/// What fills the trailing slot next to the mic. An active run's Stop wins over dictation
/// (RN ThreadComposer.tsx:1162-1177); recording otherwise swaps Send for Stop and send.
public enum ComposerActionSlot: Sendable, Equatable {
    case trailing
    case stopAndSend
    case hidden

    public static func resolve(trailing: ComposerTrailingControl, dictation: ComposerDictationButtons) -> ComposerActionSlot {
        if case .stop = trailing { return .trailing }
        if dictation.showsSend { return .trailing }
        return dictation.showsStopAndSend ? .stopAndSend : .hidden
    }
}
