import SwiftUI

/// Title, description, base branch and draft state of a new pull request. Whatever stays empty is left to the computer.
struct GitCreatePullRequestSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @State var draft: ThreadGitPullRequestDraft
    let title: String
    let locale: Locale
    let onCreate: (ThreadGitPullRequestDraft) -> Void
    @State private var asksToDiscard = false

    /// What the sheet opened with. A draft that failed earlier is kept, and opens again.
    @State private var opened: ThreadGitPullRequestDraft?

    private var hasUnsavedText: Bool { opened.map { $0 != draft } ?? false }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    GitFormField(title: ForgeText.fieldTitle.string(locale)) {
                        TextField(ForgeText.optional.string(locale), text: $draft.title)
                    }
                    GitFormField(title: ForgeText.fieldDescription.string(locale)) {
                        TextField(ForgeText.optional.string(locale), text: $draft.body, axis: .vertical)
                            .lineLimit(5...12)
                    }
                    GitFormField(title: ForgeText.fieldBase.string(locale)) {
                        TextField(ForgeText.defaultBranch.string(locale), text: $draft.baseBranch)
                            .autocorrectionDisabled(true)
                            #if os(iOS)
                            .textInputAutocapitalization(.never)
                            #endif
                    }
                    GitFormToggle(title: ForgeText.createAsDraft.string(locale), isOn: $draft.isDraft)
                    Text(ForgeText.emptyFieldsHint.string(locale))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                    GitSheetActionButton(title, systemImage: "arrow.up.right.circle") {
                        onCreate(draft)
                    }
                }
                .padding(20)
            }
            .scrollDismissesKeyboard(.interactively)
            .background(palette.sheet.color.ignoresSafeArea())
            .modifier(GitNativeSheetHeaderModifier(
                title: title, closeAccessibilityLabel: GitL10n.close(locale: locale), onClose: { if hasUnsavedText { asksToDiscard = true } else { dismiss() } }
            ))
        }
        .presentationBackground(palette.sheet.color)
        .goatKeepsUnsavedText(hasUnsavedText, asksToDiscard: $asksToDiscard) { dismiss() }
        .onAppear { opened = opened ?? draft }
    }
}
