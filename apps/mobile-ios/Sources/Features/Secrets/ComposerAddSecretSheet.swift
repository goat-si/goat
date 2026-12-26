import SwiftUI

/// `+` > Secret and `/secret`: a key kept on this phone, or a 1Password reference. Both forms have the same height.
struct ComposerAddSecretSheet: View {
    enum Source: CaseIterable, Hashable { case value, onePassword }

    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    let store: PendingComposerSecretsStore
    let scope: String
    /// The 1Password accounts of the thread's machine. Empty when it reports none.
    var loadAccounts: () async -> [OnePasswordAccount] = { [] }
    @State private var accounts: [OnePasswordAccount] = []
    @State private var accountID: String?
    @State private var source = Source.value
    @State private var name = ""
    @State private var value = ""
    @State private var reference = ""

    private var trimmedName: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var canAdd: Bool {
        ComposerSecretScanner.isValidName(trimmedName)
            && (source == .value ? !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty : OnePasswordReference.isValid(reference))
    }

    var body: some View {
        ScrollView { content }
            .scrollBounceBehavior(.basedOnSize)
            .background(palette.sheet.color.ignoresSafeArea())
            .secretPrivacyCover()
            .presentationDetents([.medium, .large])
            .presentationDragIndicator(.visible)
            .onChange(of: name) { _, typed in moveKeyOutOfName(typed) }
            .task { accounts = await loadAccounts() }
            .onChange(of: accountID) { old, new in reference = Self.moved(reference, from: account(old), to: account(new)) }
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(SecretVaultL10n.pick("비공개 키 추가", "Add a private key"))
                .goatScaledFont(size: 20, weight: .semibold)
                .foregroundStyle(palette.foreground.color)
                .accessibilityAddTraits(.isHeader)
            Picker(SecretVaultL10n.pick("종류", "Source", context: "secret"), selection: $source) {
                Text(SecretVaultL10n.pick("값", "Value")).tag(Source.value)
                Text("1Password").tag(Source.onePassword)
            }
            .pickerStyle(.segmented)
            SecretEntryField(label: SecretVaultL10n.pick("이름 (예: OPENAI_API_KEY)", "Name (e.g. OPENAI_API_KEY)"), text: $name, isMasked: false, offersPaste: false)
            if source == .value {
                SecretEntryField(label: SecretVaultL10n.pick("키", "Key"), text: $value)
            } else {
                SecretEntryField(label: "op://vault/item/field", text: $reference, isMasked: false)
            }
            VStack(alignment: .leading, spacing: 4) {
                if source == .onePassword, accounts.count > 1 { SecretAccountMenu(accounts: accounts, accountID: $accountID) }
                Text(hint)
                    .goatScaledFont(size: 13)
                    .foregroundStyle(isNameRefused ? palette.danger.color : palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity, minHeight: accounts.count > 1 ? 116 : 68, alignment: .topLeading)
            SecretPillButton(title: SecretVaultL10n.pick("메시지에 추가", "Add to message"), isPrimary: true, isDisabled: !canAdd, fillsWidth: true, action: add)
        }
        .padding(24)
    }

    private func account(_ id: String?) -> OnePasswordAccount? { accounts.first { $0.id == id } }

    /// Starts the reference with the vault of the chosen account. What the person typed stays.
    static func moved(_ reference: String, from old: OnePasswordAccount?, to new: OnePasswordAccount?) -> String {
        func start(_ account: OnePasswordAccount?) -> String { account?.vault.map { "op://\($0)/" } ?? "" }
        let typed = reference.trimmingCharacters(in: .whitespacesAndNewlines)
        return typed.isEmpty || typed == start(old) ? start(new) : reference
    }

    private var isNameRefused: Bool { !trimmedName.isEmpty && !ComposerSecretScanner.isValidName(trimmedName) }

    private var hint: String {
        if isNameRefused {
            return SecretVaultL10n.pick("이름에는 영문, 숫자, 밑줄만 쓸 수 있고 숫자로 시작할 수 없어요.", "A name uses letters, digits and underscores, and does not start with a digit.")
        }
        return source == .value
            ? SecretVaultL10n.chipLifetime()
            : SecretVaultL10n.pick("메시지에는 이 참조만 들어가요. 값은 컴퓨터의 1Password에서 읽어요.", "The message carries only this reference. The value is read by 1Password on the computer.")
    }

    /// A key pasted into the name field goes where it belongs, so it can never be sent as a name.
    private func moveKeyOutOfName(_ typed: String) {
        guard source == .value, let match = ComposerSecretScanner.matches(in: typed).first else { return }
        if value.isEmpty { value = String(typed[match.range]) }
        name = match.suggestedName
    }

    private func add() {
        if source == .value {
            store.add(name: trimmedName, value: value.trimmingCharacters(in: .whitespacesAndNewlines), to: scope)
        } else {
            store.add(name: trimmedName, reference: reference.trimmingCharacters(in: .whitespacesAndNewlines), to: scope)
        }
        dismiss()
    }

    static func isOnePasswordReference(_ raw: String) -> Bool { OnePasswordReference.isValid(raw) }
}
