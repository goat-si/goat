import SwiftUI

/// `+` > Secret and `/secret`: a key kept on this phone, or a 1Password reference. Both forms have the same height.
struct ComposerAddSecretSheet: View {
    enum Source: CaseIterable, Hashable { case value, onePassword }

    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    let store: PendingComposerSecretsStore
    let scope: String
    @State private var source = Source.value
    @State private var name = ""
    @State private var value = ""
    @State private var reference = ""

    private var trimmedName: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var canAdd: Bool {
        ComposerSecretScanner.isValidName(trimmedName)
            && (source == .value ? !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty : Self.isOnePasswordReference(reference))
    }

    var body: some View {
        ScrollView { content }
            .scrollBounceBehavior(.basedOnSize)
            .background(palette.sheet.color.ignoresSafeArea())
            .secretPrivacyCover()
            .presentationDetents([.medium, .large])
            .presentationDragIndicator(.visible)
            .onChange(of: name) { _, typed in moveKeyOutOfName(typed) }
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(SecretVaultL10n.pick("비공개 키 추가", "Add a private key"))
                .goatScaledFont(size: 20, weight: .semibold)
                .foregroundStyle(palette.foreground.color)
                .accessibilityAddTraits(.isHeader)
            Picker(SecretVaultL10n.pick("종류", "Source"), selection: $source) {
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
            Text(hint)
                .goatScaledFont(size: 13)
                .foregroundStyle(isNameRefused ? palette.danger.color : palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, minHeight: 68, alignment: .topLeading)
            SecretPillButton(title: SecretVaultL10n.pick("메시지에 추가", "Add to message"), isPrimary: true, isDisabled: !canAdd, fillsWidth: true, action: add)
        }
        .padding(24)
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

    /// `isOnePasswordReference` (packages/contracts/src/secretReference.ts).
    static func isOnePasswordReference(_ raw: String) -> Bool {
        let text = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard text.utf16.count <= 1024 else { return false }
        let name = "[A-Za-z0-9._-](?:[A-Za-z0-9 ._-]*[A-Za-z0-9._-])?"
        return text.range(of: "^op://\(name)(?:/\(name)){2,3}(?:\\?[a-z-]+=[A-Za-z0-9_-]+)?$", options: .regularExpression) != nil
    }
}
