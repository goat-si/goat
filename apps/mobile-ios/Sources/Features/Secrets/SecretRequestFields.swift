import SwiftUI

extension SecretRequestForm {
    func isComplete(_ kind: SecretFieldKind) -> Bool {
        func filled(_ text: String) -> Bool { !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        return switch kind {
        case .value, .code: filled(value)
        case .login: filled(username) && filled(value)
        case .card: InboxViewModel.cardIsValid(card)
        }
    }

    func submission(_ kind: SecretFieldKind) -> InboxSecretSubmission {
        switch kind {
        case .value, .code: InboxSecretSubmission(value: value.trimmingCharacters(in: .whitespacesAndNewlines))
        case .login: InboxSecretSubmission(username: username, password: value, authenticatorKey: setupKey.isEmpty ? nil : setupKey)
        case .card: InboxSecretSubmission(card: card)
        }
    }

    /// A vault name from the agent's label. A label that is itself a key is never used.
    static func vaultName(for label: String) -> String {
        let words = label.uppercased().split { !($0.isASCII && ($0.isLetter || $0.isNumber)) }
        let name = String(words.joined(separator: "_").prefix(64))
        return ComposerSecretScanner.isValidName(name) ? name : "SECRET"
    }
}

struct SecretRequestFields: View {
    let kind: SecretFieldKind
    let placeholder: String?
    @Binding var form: SecretRequestForm

    var body: some View {
        VStack(spacing: 10) {
            switch kind {
            case .value:
                SecretEntryField(label: placeholder ?? SecretVaultL10n.pick("키 또는 비밀 값", "Key or secret value"), text: $form.value)
            case .code:
                SecretEntryField(label: placeholder ?? SecretVaultL10n.pick("코드", "Code"), text: $form.value, kind: .oneTimeCode, isMasked: false)
            case .login:
                SecretEntryField(label: SecretVaultL10n.pick("사용자 이름", "Username"), text: $form.username, kind: .username, isMasked: false)
                SecretEntryField(label: SecretVaultL10n.pick("비밀번호", "Password"), text: $form.value, kind: .password)
                SecretEntryField(label: SecretVaultL10n.pick("인증 앱 설정 키 (선택)", "Authenticator setup key (optional)"), text: $form.setupKey)
            case .card:
                SecretEntryField(label: SecretVaultL10n.pick("카드 번호", "Card number"), text: card("number"), kind: .number, isMasked: false, offersPaste: false)
                HStack(spacing: 10) {
                    SecretEntryField(label: "MM", text: card("expiryMonth"), kind: .number, isMasked: false, offersPaste: false)
                    SecretEntryField(label: "YYYY", text: card("expiryYear"), kind: .number, isMasked: false, offersPaste: false)
                    SecretEntryField(label: "CVC", text: card("cvc"), kind: .number, offersPaste: false)
                }
                SecretEntryField(label: SecretVaultL10n.pick("카드에 적힌 이름", "Name on card"), text: card("name"), isMasked: false, offersPaste: false)
            }
        }
    }

    private func card(_ field: String) -> Binding<String> {
        Binding(get: { form.card[field] ?? "" }, set: { form.card[field] = $0 })
    }
}

/// The page as the host saw it. The address stands outside the picture, because a page can draw any address inside it.
struct SecretPreviewFrame: View {
    @Environment(\.goatPalette) private var palette
    let details: SecretVaultDetails
    let origin: String?

    var body: some View {
        if let origin, let image = decoded {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    Image(systemName: "globe").font(.system(size: 12, weight: .medium)).accessibilityHidden(true)
                    Text(origin).goatScaledFont(size: 13, weight: .medium, design: .monospaced).lineLimit(1).truncationMode(.middle)
                }
                .foregroundStyle(palette.foreground.color)
                image
                    .resizable()
                    .scaledToFit()
                    .frame(maxWidth: .infinity, maxHeight: 220)
                    .background(palette.recessedTray.color)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
                    .accessibilityLabel(SecretVaultL10n.pick("\(origin) 페이지 미리보기", "Preview of the page at \(origin)"))
            }
        }
    }

    private var decoded: Image? {
        guard let data = details.previewImageData else { return nil }
        #if canImport(UIKit)
        return UIImage(data: data).map(Image.init(uiImage:))
        #else
        return NSImage(data: data).map(Image.init(nsImage:))
        #endif
    }
}
