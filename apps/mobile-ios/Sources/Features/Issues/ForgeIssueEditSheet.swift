import SwiftUI

/// Labels or people to choose from. Chosen values stay visible even when a search did not return them.
struct ForgeIssueCandidateChips: View {
    @Environment(\.goatPalette) private var palette
    static let limit = 30

    let header: String
    let values: [String]
    @Binding var selected: Set<String>

    static func ordered(_ values: [String], selected: Set<String>) -> [String] {
        selected.sorted() + values.filter { !selected.contains($0) }.prefix(limit)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(header)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(Self.ordered(values, selected: selected), id: \.self) { value in
                        let isSelected = selected.contains(value)
                        Button {
                            if isSelected {
                                selected.remove(value)
                            } else if selected.count < Self.limit {
                                selected.insert(value)
                            }
                        } label: {
                            Text(value)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foreground.color)
                                .padding(.horizontal, 10)
                                .padding(.vertical, 5)
                                .background(
                                    Capsule(style: .continuous)
                                        .fill(isSelected ? palette.primary.color : palette.groupedCard.color)
                                )
                                .goatMinTouchTarget()
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(isSelected ? .isSelected : [])
                    }
                }
            }
        }
    }
}

struct ForgeIssueEditSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.openURL) private var openURL
    @Environment(\.dismiss) private var dismiss

    private let viewModel: ForgeIssueDetailViewModel
    private let locale: Locale
    private let onSaved: () -> Void
    /// The issue the sheet opened with. The page behind can load a newer one, which these edits must not overwrite.
    @State private var original: ForgeIssueDetail?
    @State private var title: String
    @State private var bodyText: String
    @State private var labels: Set<String>
    @State private var assignees: Set<String>
    @State private var query = ""
    @State private var asksToDiscard = false

    init(viewModel: ForgeIssueDetailViewModel, locale: Locale, onSaved: @escaping () -> Void) {
        self.viewModel = viewModel
        self.locale = locale
        self.onSaved = onSaved
        let detail = viewModel.detail
        _original = State(initialValue: detail)
        _title = State(initialValue: detail?.title ?? "")
        _bodyText = State(initialValue: detail?.body ?? "")
        _labels = State(initialValue: Self.labels(of: detail))
        _assignees = State(initialValue: Self.assignees(of: detail))
    }

    private static func labels(of issue: ForgeIssueDetail?) -> Set<String> { Set(issue?.labels.map(\.name) ?? []) }
    private static func assignees(of issue: ForgeIssueDetail?) -> Set<String> { Set(issue?.assignees.map(\.login) ?? []) }

    private var isTruncated: Bool { original?.bodyTruncated == true }
    private var titleChanged: Bool { title != original?.title ?? "" }
    private var bodyChanged: Bool { !isTruncated && bodyText != original?.body ?? "" }
    private var labelsChanged: Bool { labels != Self.labels(of: original) }
    private var assigneesChanged: Bool { assignees != Self.assignees(of: original) }
    private var hasChanges: Bool { titleChanged || bodyChanged || labelsChanged || assigneesChanged }
    private var canSave: Bool { !viewModel.isSubmitting && !title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && hasChanges }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let actionError = viewModel.actionErrorMessage {
                        Text(ForgeIssuesL10n.error(actionError, locale: locale))
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                    }
                    TextField(ForgeIssuesL10n.createTitlePlaceholder(locale: locale), text: $title)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .padding(12)
                        .goatCardStyle(palette)
                    bodyEditor
                    metadataPickers
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(GoatL10n.string(.actionEdit, locale: locale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionCancel, locale: locale)) { if hasChanges { asksToDiscard = true } else { dismiss() } }
                        .disabled(viewModel.isSubmitting)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(GoatL10n.string(.actionSave, locale: locale)) { Task { await save() } }
                        .disabled(!canSave)
                }
            }
        }
        .goatKeepsUnsavedText(hasChanges, isBusy: viewModel.isSubmitting, asksToDiscard: $asksToDiscard) { dismiss() }
        .task { await viewModel.loadEditCandidates() }
    }

    @ViewBuilder
    private var bodyEditor: some View {
        if isTruncated {
            VStack(alignment: .leading, spacing: 6) {
                Text(ForgeIssuesL10n.truncatedBodyNotice(locale: locale))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                openOnWebButton
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette)
        } else {
            TextEditor(text: $bodyText)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .scrollContentBackground(.hidden)
                .frame(minHeight: 180)
                .padding(10)
                .goatCardStyle(palette)
                .accessibilityLabel(ForgeIssuesL10n.createBodyPlaceholder(locale: locale))
        }
    }

    @ViewBuilder
    private var metadataPickers: some View {
        if viewModel.canEditMetadata {
            TextField(ForgeIssuesL10n.searchCandidatesPlaceholder(locale: locale), text: $query)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 10)
                .padding(.vertical, 8)
                .goatCardStyle(palette)
                .onSubmit { Task { await viewModel.loadEditCandidates(query: query) } }
            let candidates = viewModel.editCandidates
            if !labels.isEmpty || candidates?.labels.isEmpty == false {
                ForgeIssueCandidateChips(
                    header: ForgeIssuesL10n.labelsHeading(locale: locale), values: candidates?.labels ?? [], selected: $labels
                )
            }
            if !assignees.isEmpty || candidates?.assignees.isEmpty == false {
                ForgeIssueCandidateChips(
                    header: PullRequestExtendedL10n.assigneesTitle(locale: locale),
                    values: candidates?.assignees ?? [], selected: $assignees
                )
            }
        } else if viewModel.hasTooMuchMetadata {
            VStack(alignment: .leading, spacing: 6) {
                Text(ForgeText.tooManyLabels.string(locale))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                openOnWebButton
            }
        }
    }

    @ViewBuilder
    private var openOnWebButton: some View {
        if let url = viewModel.detail?.safeHttpsURL {
            Button(ForgeIssuesL10n.openExternal(locale: locale)) { openURL(url) }
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.focus.color)
        }
    }

    private func save() async {
        let saved = await viewModel.update(
            title: titleChanged ? title : nil,
            body: bodyChanged ? bodyText : nil,
            labels: labelsChanged ? labels.sorted() : nil,
            assignees: assigneesChanged ? assignees.sorted() : nil
        )
        guard saved else { return }
        dismiss()
        onSaved()
    }
}
