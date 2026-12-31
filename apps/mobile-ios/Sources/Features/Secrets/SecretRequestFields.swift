import SwiftUI

extension SecretRequestForm {
    func isComplete(_ kind: SecretFieldKind) -> Bool {
        func filled(_ text: String) -> Bool { !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        return switch kind {
        case .value, .code: filled(value)
        case .login: filled(username) && filled(value)
        case .card: savedCardID == nil ? InboxViewModel.cardIsValid(card) : card["cvc"]?.range(of: "^[0-9]{3,4}$", options: .regularExpression) != nil
        }
    }

    func submission(_ kind: SecretFieldKind) -> InboxSecretSubmission {
        switch kind {
        // As typed, like the web app: spaces can belong to a secret.
        case .value: InboxSecretSubmission(value: value)
        case .code: InboxSecretSubmission(value: value.trimmingCharacters(in: .whitespacesAndNewlines))
        case .login: InboxSecretSubmission(username: username, password: value, authenticatorKey: typedSetupKey)
        case .card: InboxSecretSubmission(card: card)
        }
    }

    private var typedSetupKey: String? {
        let key = setupKey.trimmingCharacters(in: .whitespacesAndNewlines)
        return key.isEmpty ? nil : key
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
            case .card where form.savedCardID != nil:
                // The code of the next card starts hidden.
                SecretEntryField(label: "CVC", text: card("cvc"), kind: .number, offersPaste: false).id(form.savedCardID)
            case .card:
                SecretEntryField(label: SecretVaultL10n.pick("카드 번호", "Card number"), text: card("number"), kind: .number, isMasked: false, offersPaste: false)
                HStack(spacing: 10) {
                    SecretEntryField(label: SecretVaultL10n.pick("MM", "MM"), text: card("expiryMonth"), kind: .number, isMasked: false, offersPaste: false)
                    SecretEntryField(label: SecretVaultL10n.pick("YYYY", "YYYY"), text: card("expiryYear"), kind: .number, isMasked: false, offersPaste: false)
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

/// The 1Password accounts a typed reference can be read from.
enum SecretReferenceAccounts: Equatable {
    case loading
    /// An older machine. It knows its one account by this name.
    case notReported
    case failed
    case list([OnePasswordAccount])

    static let onlyAccount = "1password"

    /// The account to name in the answer. Nil while there is a choice to make.
    func provider(chosen: String?) -> String? {
        switch self {
        case .loading, .failed: nil
        case .notReported: Self.onlyAccount
        case .list(let accounts): accounts.count == 1 ? accounts[0].id : accounts.first { $0.id == chosen }?.id
        }
    }
}

struct SecretReferenceAccountRow: View {
    @Environment(\.goatPalette) private var palette
    let accounts: SecretReferenceAccounts
    let machine: String
    @Binding var accountID: String?
    let onManage: (() -> Void)?

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            switch accounts {
            case .loading: text(SecretVaultL10n.pick("1Password 계정을 확인하는 중", "Checking the 1Password accounts"))
            case .notReported: text(SecretVaultL10n.pick("\(machine)의 1Password에서 값을 읽어요.", "The value is read by 1Password on \(machine)."))
            case .failed: text(SecretVaultL10n.pick("1Password 계정을 확인하지 못했어요. 창을 닫고 다시 열어 주세요.", "The 1Password accounts could not be checked. Close this and open it again."))
            case .list(let accounts) where accounts.isEmpty:
                text(SecretVaultL10n.pick("\(machine)에 1Password 계정이 없어요. 먼저 계정을 추가해 주세요.", "\(machine) has no 1Password account. Add one first."))
                if let onManage { SecretTextButton(title: SecretVaultL10n.pick("1Password 계정 열기", "Open 1Password accounts"), action: onManage) }
            case .list(let accounts) where accounts.count == 1:
                text(SecretVaultL10n.pick("1Password 계정 '\(accounts[0].title)'에서 읽어요.", "It is read from the 1Password account '\(accounts[0].title)'."))
            case .list(let accounts):
                SecretAccountMenu(accounts: accounts, accountID: $accountID)
            }
        }
    }

    private func text(_ text: String) -> some View {
        Text(text).goatScaledFont(size: 13).foregroundStyle(palette.foregroundMuted.color).fixedSize(horizontal: false, vertical: true)
    }
}

/// Which 1Password account, as one row that opens a menu.
struct SecretAccountMenu: View {
    @Environment(\.goatPalette) private var palette
    let accounts: [OnePasswordAccount]
    @Binding var accountID: String?

    var body: some View {
        Menu {
            Picker(SecretVaultL10n.pick("1Password 계정", "1Password account"), selection: $accountID) {
                ForEach(accounts) { Text($0.title).tag(Optional($0.id)) }
            }
        } label: {
            HStack(spacing: 8) {
                Text(SecretVaultL10n.pick("1Password 계정", "1Password account")).foregroundStyle(palette.foregroundMuted.color)
                Spacer(minLength: 8)
                Text(accounts.first { $0.id == accountID }?.title ?? SecretVaultL10n.pick("선택", "Choose")).foregroundStyle(palette.foreground.color)
                Image(systemName: "chevron.down").font(.system(size: 12, weight: .medium)).foregroundStyle(palette.iconMuted.color).accessibilityHidden(true)
            }
            .goatScaledFont(size: 15)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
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
