import SwiftUI

/// Private keys of the next message, above the composer. The editable text never holds a token or a link for them.
struct ComposerSecretChipStrip: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: ThreadDetailViewModel
    @State private var explained: UUID?

    var body: some View {
        let chips = viewModel.composerSecretChips
        let queued = viewModel.editingQueuedEntry.map { SentSecretReferences.names(in: SentSecretReferences.split($0.text).trailing) } ?? []
        if !chips.isEmpty || !queued.isEmpty {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(chips) { chip in
                        HStack(spacing: 0) {
                            Button { explained = chip.id } label: { SecretLockLabel(name: chip.name) }
                                .buttonStyle(.plain)
                                .popover(isPresented: Binding(get: { explained == chip.id }, set: { if !$0 { explained = nil } })) { explanation(chip) }
                            Button { viewModel.secretStore.remove(chip.id, from: viewModel.draftKey) } label: {
                                Image(systemName: "xmark")
                                    .font(.system(size: 10, weight: .semibold))
                                    .foregroundStyle(palette.iconMuted.color)
                                    .frame(width: 28, height: GoatTokens.Layout.minTouchTarget)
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
                ComposerAddSecretSheet(store: viewModel.secretStore, scope: scope)
            }
            .alert(SecretVaultL10n.pasteWarningTitle(), isPresented: shows(.found)) {
                if viewModel.editingQueuedEntry == nil {
                    Button(SecretVaultL10n.pick("비공개로 두기", "Keep private")) { viewModel.keepTypedSecretsPrivate() }
                }
                Button(SecretVaultL10n.pick("글로 보내기", "Send as text")) { Task { state.askAgain(scope) } }
                Button(SecretVaultL10n.pick("취소", "Cancel"), role: .cancel) { state.dismissWarning(scope) }
            } message: { Text(SecretVaultL10n.pasteWarningBody()) }
            .alert(SecretVaultL10n.pasteConfirmTitle(), isPresented: shows(.confirm)) {
                Button(SecretVaultL10n.pick("키를 글로 보내기", "Send the key as text"), role: .destructive) {
                    viewModel.approveTypedSecrets()
                    onSend()
                }
                Button(SecretVaultL10n.pick("취소", "Cancel"), role: .cancel) { state.dismissWarning(scope) }
            } message: { Text(SecretVaultL10n.pasteConfirmBody()) }
            .onAppear { viewModel.enterSecretScope() }
            .onDisappear { viewModel.leaveSecretScope() }
            .onChange(of: scenePhase) { _, phase in
                if phase == .active { viewModel.enterSecretScope() } else if phase == .background { viewModel.leaveSecretScope() }
            }
            .onChange(of: viewModel.openSecretRequestIDs) { _, open in SecretRequestDraftStore.shared.keepOnly(open, in: scope) }
    }

    private func shows(_ step: ComposerSecretState.Warning) -> Binding<Bool> {
        Binding(get: { state.warning(in: scope) == step }, set: { if !$0, state.warning(in: scope) == step { state.dismissWarning(scope) } })
    }
}
