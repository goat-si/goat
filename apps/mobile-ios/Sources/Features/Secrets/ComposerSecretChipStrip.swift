import SwiftUI

/// Private keys of the next message, above the composer. The editable text never holds a token or a link for them.
struct ComposerSecretChipStrip: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: ThreadDetailViewModel
    @State private var explained: UUID?

    var body: some View {
        let chips = viewModel.composerSecretChips
        let queued = viewModel.editingQueuedEntry.map { SentSecretReferences.names(in: $0.text) } ?? []
        if !chips.isEmpty || !queued.isEmpty {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(chips) { chip in
                        HStack(spacing: 0) {
                            Button { explained = chip.id } label: {
                                SecretLockLabel(name: chip.name).frame(minHeight: GoatTokens.Layout.minTouchTarget).contentShape(Rectangle())
                            }
                                .buttonStyle(.plain)
                                .popover(isPresented: Binding(get: { explained == chip.id }, set: { if !$0 { explained = nil } })) { explanation(chip) }
                            Button { viewModel.secretStore.remove(chip.id, from: viewModel.draftKey) } label: {
                                Image(systemName: "xmark")
                                    .font(.system(size: 10, weight: .semibold))
                                    .foregroundStyle(palette.iconMuted.color)
                                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel(SecretVaultL10n.pick("\(chip.name) 제거", "Remove \(chip.name)"))
                        }
                    }
                    ForEach(queued, id: \.self) { SecretLockLabel(name: $0) }
                }
                .padding(.horizontal, ComposerCapsuleStyle.expandedEditorHorizontalPadding)
            }
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        }
    }

    private func explanation(_ chip: PendingComposerSecretChip) -> some View {
        let text = chip.source == .value
            ? SecretVaultL10n.chipLifetime()
            : SecretVaultL10n.pick("1Password 참조예요. 메시지에는 참조 주소만 들어가고 비밀번호는 들어가지 않아요.",
                                   "This is a 1Password reference. The message carries the reference, not the password.")
        return Text(text)
            .goatScaledFont(size: 14)
            .foregroundStyle(palette.foreground.color)
            .fixedSize(horizontal: false, vertical: true)
            .padding(16)
            .frame(width: 280)
            .presentationCompactAdaptation(.popover)
    }
}

/// Everything the composer needs for keys beyond the strip: the add sheet, the two step warning, and the 2 minute limit.
struct ComposerSecretSupport: ViewModifier {
    @Environment(\.scenePhase) private var scenePhase
    @Bindable var viewModel: ThreadDetailViewModel
    let onSend: () -> Void

    private var state: ComposerSecretState { .shared }
    private var scope: String { viewModel.draftKey }

    func body(content: Content) -> some View {
        content
            .sheet(isPresented: Binding(get: { state.addSheetScope == scope }, set: { if !$0 { state.addSheetScope = nil } })) {
                ComposerAddSecretSheet(store: viewModel.secretStore, scope: scope) {
                    if case .list(let accounts) = await viewModel.secretReferenceAccounts() { return accounts }
                    return []
                }
            }
            .modifier(SecretTextWarning(
                scope: scope, keepsPrivate: viewModel.editingQueuedEntry == nil, text: { viewModel.draftText },
                onHide: { viewModel.keepTypedSecretsPrivate() }, onSend: onSend
            ))
            .onAppear { viewModel.enterSecretScope() }
            .onDisappear { viewModel.leaveSecretScope() }
            .onChange(of: scenePhase) { _, phase in
                if phase == .active { viewModel.enterSecretScope() } else if phase == .background { viewModel.leaveSecretScope() }
            }
            .onChange(of: viewModel.openSecretRequestIDs) { _, open in SecretRequestDraftStore.shared.keepOnly(open, in: scope) }
    }
}

/// A typed answer to a question goes out as text too, so it gets the same two steps.
enum SecretAnswerText {
    static func scope(_ requestID: String, in place: String) -> String { "\(place)|answer|\(requestID)" }

    static func joined(_ answers: [String: ThreadUserInputAnswer]) -> String {
        answers.sorted { $0.key < $1.key }.compactMap { if case .text(let text) = $0.value { text } else { nil } }
            .joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    @MainActor
    static func allows(_ answers: [String: ThreadUserInputAnswer], in scope: String) -> Bool {
        ComposerSecretState.shared.allowsText(joined(answers), in: scope)
    }

    static func withoutKeys(_ text: String) -> String { ComposerSecretScanner.replacingSecrets(in: text) { $0.suggestedName } }
}

/// The two steps before a key goes out as text. Every composer uses this one, so it also asks before the first message to an AI provider.
struct SecretTextWarning: ViewModifier {
    let scope: String
    /// Whether the key can stay on this phone as a chip. Composers without chips can only take it out of the text.
    var keepsPrivate = false
    let text: () -> String
    let onHide: () -> Void
    let onSend: () -> Void

    private var state: ComposerSecretState { .shared }

    func body(content: Content) -> some View {
        content
            .modifier(AIDataConsentPrompt(scope: scope))
            .alert(SecretVaultL10n.pasteWarningTitle(), isPresented: shows(.found)) {
                Button(keepsPrivate ? SecretVaultL10n.pick("비공개로 두기", "Keep private") : SecretVaultL10n.pick("키 지우기", "Remove the key")) {
                    state.dismissWarning(scope)
                    onHide()
                }
                Button(SecretVaultL10n.pick("글로 보내기", "Send as text")) { Task { state.askAgain(scope) } }
                Button(SecretVaultL10n.pick("취소", "Cancel"), role: .cancel) { state.dismissWarning(scope) }
            } message: { Text(SecretVaultL10n.pasteWarningBody(keepsPrivate: keepsPrivate)) }
            .alert(SecretVaultL10n.pasteConfirmTitle(), isPresented: shows(.confirm)) {
                Button(SecretVaultL10n.pick("키를 글로 보내기", "Send the key as text"), role: .destructive) {
                    state.approve(text().trimmingCharacters(in: .whitespacesAndNewlines), in: scope)
                    onSend()
                }
                Button(SecretVaultL10n.pick("취소", "Cancel"), role: .cancel) { state.dismissWarning(scope) }
            } message: { Text(SecretVaultL10n.pasteConfirmBody()) }
    }

    private func shows(_ step: ComposerSecretState.Warning) -> Binding<Bool> {
        Binding(get: { state.warning(in: scope) == step }, set: { if !$0, state.warning(in: scope) == step { state.dismissWarning(scope) } })
    }
}
