import Observation
import SwiftUI

/// The typed message of a running call. The text stays until the host connection has taken it.
@Observable
@MainActor
final class LiveVoiceTypedReply {
    private(set) var isOpen = false
    /// The work card the person answers; nil for a general message.
    private(set) var subject: String?
    var text = "" {
        didSet { if text != oldValue { didFail = false } }
    }
    private(set) var isSending = false
    private(set) var didFail = false

    var canSend: Bool {
        !isSending && !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    func open(subject: String? = nil) {
        self.subject = subject
        isOpen = true
    }

    func close() {
        isOpen = false
        subject = nil
        didFail = false
    }

    func send(with controller: LiveVoiceV2SessionController) async {
        guard canSend else { return }
        let message = text
        isSending = true
        let sent = await controller.sendTypedInput(message)
        isSending = false
        guard sent else {
            didFail = true
            return
        }
        if text == message { text = "" }
        close()
    }
}

/// The inline message field above the call controls. Sending never hangs up.
struct LiveVoiceTypedReplyField: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var reply: LiveVoiceTypedReply
    let canType: Bool
    let onSend: () -> Void
    @FocusState private var isFocused: Bool

    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        let style = ComposerCapsuleStyle.resolved(for: palette)
        let isEnabled = canType && reply.canSend
        VStack(alignment: .leading, spacing: 4) {
            if let subject = reply.subject {
                Text(GoatL10n.sourceText("Reply about \(subject)", locale: language))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                    .padding(.horizontal, 12)
            }
            HStack(alignment: .bottom, spacing: 4) {
                Button { reply.close() } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Close message field", locale: language))

                TextField(
                    GoatL10n.sourceText("Message", locale: language),
                    text: $reply.text,
                    prompt: Text(GoatL10n.sourceText("Type a message", locale: language)).foregroundStyle(palette.foregroundMuted.color),
                    axis: .vertical
                )
                .textFieldStyle(.plain)
                .lineLimit(1...4)
                .font(.system(size: 16))
                .foregroundStyle(palette.foreground.color)
                .padding(.vertical, 12)
                .focused($isFocused)

                Button(action: onSend) {
                    Image(systemName: "arrow.up")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle((isEnabled ? style.sendEnabledForeground : style.sendDisabledForeground).color)
                        .frame(width: ComposerCapsuleStyle.actionCircleSize, height: ComposerCapsuleStyle.actionCircleSize)
                        .background((isEnabled ? style.sendEnabledBackground : style.sendDisabledBackground).color, in: Circle())
                        .goatMinTouchTarget()
                }
                .buttonStyle(OpaqueComposerActionButtonStyle())
                .disabled(!isEnabled)
                .accessibilityLabel(GoatL10n.sourceText("Send message", locale: language))
            }
            .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))

            if reply.didFail {
                Text(GoatL10n.sourceText("Not sent. Check the call and try again.", locale: language))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.danger.color)
                    .padding(.horizontal, 12)
            }
        }
        .onAppear { isFocused = true }
    }
}
