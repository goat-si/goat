import SwiftUI

/// The text editor of an artifact, with the choices after someone else saved first (ArtifactViewer.tsx code tab).
struct ArtifactEditorSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: ArtifactViewerModel
    @State private var confirmsDiscard = false

    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func t(_ key: ArtifactL10n.Key) -> String { ArtifactL10n.string(key, locale: language) }

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 12) {
                if let draft = model.draft {
                    notice(draft)
                    TextEditor(text: Binding(get: { model.draft?.text ?? "" }, set: { model.draft?.text = $0 }))
                        .font(.callout.monospaced())
                        .foregroundStyle(palette.foreground.color)
                        .scrollContentBackground(.hidden)
                        .autocorrectionDisabled()
                        #if os(iOS)
                        .textInputAutocapitalization(.never)
                        #endif
                        .padding(8)
                        .background(palette.card.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                        .accessibilityLabel(t(.text))
                        .accessibilityIdentifier("artifact-draft")
                }
            }
            .padding(16)
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(t(.editText))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionCancel, locale: language)) {
                        if model.draft?.isChanged == true { confirmsDiscard = true } else { model.endEditing() }
                    }
                    .disabled(model.actionBusy)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(GoatL10n.string(.actionSave, locale: language)) { Task { await model.saveDraft() } }
                        .disabled(!model.canSaveDraft)
                        .accessibilityIdentifier("artifact-draft-save")
                }
            }
        }
        .tint(palette.foreground.color)
        .interactiveDismissDisabled(model.draft?.isChanged == true || model.actionBusy)
        .alert(t(.discardTitle), isPresented: $confirmsDiscard) {
            Button(t(.discard), role: .destructive) { model.endEditing() }
            Button(t(.keepEditing), role: .cancel) {}
        }
        .onDisappear { model.endEditing() }
    }

    @ViewBuilder
    private func notice(_ draft: ArtifactDraft) -> some View {
        if let latest = draft.latest {
            Text(t(.latestContent) + " · v\(latest.version)").font(.footnote.weight(.semibold)).foregroundStyle(palette.foreground.color)
            ScrollView {
                Text(latest.text)
                    .font(.caption.monospaced())
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(12)
            }
            .frame(maxHeight: 180)
            .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            LibraryFlowLayout(spacing: 8) {
                LibraryCapsuleButton(t(.useLatest)) { model.useLatest() }
                LibraryCapsuleButton(ArtifactL10n.format(.keepDraft, locale: language, Int64(latest.version))) { model.keepDraft() }
            }
        } else if draft.hasConflict {
            line(t(.conflict))
            LibraryCapsuleButton(t(.openLatest)) { Task { await model.openLatest() } }
        } else if let newer = model.newerVersionThanDraft {
            line(ArtifactL10n.format(.newerVersion, locale: language, Int64(newer)))
            LibraryCapsuleButton(t(.openLatest)) { Task { await model.openLatest() } }
        }
        if draft.isTooLarge { line(t(.tooLarge)) }
        if let message = draft.errorMessage { line(message) }
    }

    private func line(_ text: String) -> some View {
        Text(text).font(.footnote).foregroundStyle(palette.foreground.color).fixedSize(horizontal: false, vertical: true)
    }
}
