import SwiftUI

/// Native SwiftUI Forge Issues list, search, filter, and create surface (`U-P1-1`).
public struct ForgeIssuesListView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss

    @State private var viewModel: ForgeIssuesListViewModel
    @State private var selectedIssue: ForgeIssueListItem?
    @State private var showCreateSheet = false

    public init(client: any ForgeIssuesClientProtocol, initialProjects: [ForgeIssueProjectOption]? = nil) {
        self._viewModel = State(initialValue: ForgeIssuesListViewModel(client: client, initialProjects: initialProjects))
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    filterControls

                    if let created = viewModel.createdNotice {
                        noticeBanner(ForgeIssuesL10n.createdNotice(number: created.number, locale: effectiveLocale))
                    }

                    if viewModel.incomplete {
                        noticeBanner(ForgeIssuesL10n.incompleteNotice(locale: effectiveLocale))
                    }

                    if let error = viewModel.errorMessage, !viewModel.items.isEmpty {
                        HStack(spacing: 10) {
                            Text(error)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.danger.color)
                                .frame(maxWidth: .infinity, alignment: .leading)
                            GoatSecondaryButton(GoatL10n.string(.actionRetry, locale: effectiveLocale)) {
                                Task { await viewModel.load(reset: true) }
                            }
                        }
                        .padding(10)
                        .goatCardStyle(palette)
                    }

                    if viewModel.projects.isEmpty {
                        emptyCard(
                            title: ForgeIssuesL10n.noProjectsTitle(locale: effectiveLocale),
                            detail: ForgeIssuesL10n.noProjectsDetail(locale: effectiveLocale)
                        )
                    } else if viewModel.isLoading && viewModel.items.isEmpty {
                        GoatLoadingSkeletonView(label: ForgeIssuesL10n.title(locale: effectiveLocale), rowCount: 5)
                    } else if let error = viewModel.errorMessage, viewModel.items.isEmpty {
                        GoatErrorStateView(
                            title: ForgeIssuesL10n.title(locale: effectiveLocale),
                            message: error,
                            onRetry: { Task { await viewModel.load(reset: true) } }
                        )
                    } else if viewModel.items.isEmpty {
                        emptyCard(
                            title: ForgeIssuesL10n.emptyTitle(locale: effectiveLocale),
                            detail: ForgeIssuesL10n.emptyDetail(locale: effectiveLocale)
                        )
                    } else {
                        issuesListCard
                        if viewModel.hasMore {
                            GoatSecondaryButton(
                                ForgeIssuesL10n.loadMore(locale: effectiveLocale),
                                isFullWidth: true,
                                isDisabled: viewModel.isLoadingMore
                            ) {
                                Task { await viewModel.load(reset: false) }
                            }
                        }
                    }
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.vertical, 12)
            }
            .background(palette.screen.color.ignoresSafeArea())
            .refreshable { await viewModel.load(reset: true) }
            .searchable(
                text: $viewModel.searchQuery,
                prompt: ForgeIssuesL10n.searchPlaceholder(locale: effectiveLocale)
            )
            .onSubmit(of: .search) {
                Task { await viewModel.load(reset: true) }
            }
            .navigationTitle(ForgeIssuesL10n.title(locale: effectiveLocale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionDone, locale: effectiveLocale)) { dismiss() }
                }
                if viewModel.canCreateIssue {
                    ToolbarItem(placement: .primaryAction) {
                        Button {
                            showCreateSheet = true
                        } label: {
                            Image(systemName: "plus")
                        }
                        .accessibilityLabel(ForgeIssuesL10n.newIssue(locale: effectiveLocale))
                    }
                }
            }
            .navigationDestination(item: $selectedIssue) { item in
                if let project = viewModel.selectedProject {
                    ForgeIssueDetailView(
                        environmentID: project.environmentId,
                        cwd: project.workspaceRoot,
                        issueRef: item.ref,
                        client: viewModel.client,
                        onMutated: { Task { await viewModel.load(reset: true) } }
                    )
                }
            }
            .sheet(isPresented: $showCreateSheet) {
                ForgeIssueCreateSheet(viewModel: viewModel)
            }
            .task(id: viewModel.searchQuery) {
                let trimmed = viewModel.searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmed.isEmpty {
                    try? await Task.sleep(for: .milliseconds(220))
                }
                guard !Task.isCancelled else { return }
                await viewModel.load(reset: true)
            }
            .onChange(of: viewModel.selectedProjectID) { _, _ in
                viewModel.resetForProjectChange()
                Task { await viewModel.load(reset: true) }
            }
            .onChange(of: viewModel.stateFilter) { _, _ in
                Task { await viewModel.load(reset: true) }
            }
            .onChange(of: viewModel.assignedToMe) { _, _ in
                Task { await viewModel.load(reset: true) }
            }
        }
    }

    private var filterControls: some View {
        VStack(alignment: .leading, spacing: 8) {
            if viewModel.projects.count > 1 {
                Picker(
                    ForgeIssuesL10n.repositoryLabel(locale: effectiveLocale),
                    selection: Binding(
                        get: { viewModel.selectedProjectID ?? viewModel.projects.first?.id ?? "" },
                        set: { viewModel.selectedProjectID = $0 }
                    )
                ) {
                    ForEach(viewModel.projects) { project in
                        Text(project.title).tag(project.id)
                    }
                }
                .pickerStyle(.menu)
            }

            HStack(spacing: 8) {
                Picker(
                    ForgeIssuesL10n.title(locale: effectiveLocale),
                    selection: $viewModel.stateFilter
                ) {
                    ForEach(ForgeIssueState.allCases) { state in
                        Text(ForgeIssuesL10n.stateLabel(state, locale: effectiveLocale)).tag(state)
                    }
                }
                .pickerStyle(.segmented)

                Button {
                    viewModel.assignedToMe.toggle()
                } label: {
                    Text(ForgeIssuesL10n.assignedToMe(locale: effectiveLocale))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(viewModel.assignedToMe ? palette.primaryForeground.color : palette.foreground.color)
                        .padding(.horizontal, 10)
                        .frame(minHeight: 32)
                        .background(
                            Capsule(style: .continuous)
                                .fill(viewModel.assignedToMe ? palette.primary.color : palette.card.color)
                        )
                        .overlay(
                            Capsule(style: .continuous)
                                .strokeBorder(viewModel.assignedToMe ? Color.clear : palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                }
                .buttonStyle(.plain)
            }

            TextField(
                ForgeIssuesL10n.labelsPlaceholder(locale: effectiveLocale),
                text: $viewModel.labelsText
            )
            .font(GoatTokens.Typography.caption)
            .foregroundStyle(palette.foreground.color)
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .goatCardStyle(palette)
            .onSubmit {
                Task { await viewModel.load(reset: true) }
            }
        }
    }

    private var issuesListCard: some View {
        LazyVStack(alignment: .leading, spacing: 0) {
            ForEach(Array(viewModel.items.enumerated()), id: \.element.id) { index, item in
                if index > 0 {
                    Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
                }
                Button {
                    selectedIssue = item
                } label: {
                    issueRow(item)
                }
                .buttonStyle(.plain)
            }
        }
        .goatCardStyle(palette)
    }

    private func issueRow(_ item: ForgeIssueListItem) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: item.state == .open ? "circle.dotted" : "checkmark.circle.fill")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(item.state == .open ? palette.statusOnline.color : palette.prMerged.color)
                    .padding(.top, 2)
                VStack(alignment: .leading, spacing: 3) {
                    Text(verbatim: "#\(item.number) \(item.title)")
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                        .multilineTextAlignment(.leading)
                    Text(rowSubtitle(item))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
                Spacer(minLength: 4)
                Image(systemName: "chevron.right")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
            }
            if !item.labels.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(item.labels) { label in
                            ForgeIssueLabelPill(label: label)
                        }
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .contentShape(Rectangle())
    }

    private func rowSubtitle(_ item: ForgeIssueListItem) -> String {
        var parts = [ForgeIssuesL10n.stateLabel(item.state, locale: effectiveLocale)]
        if let author = item.author { parts.append("@\(author.login)") }
        if item.commentCount > 0 { parts.append("\(item.commentCount)") }
        return parts.joined(separator: " · ")
    }

    private func noticeBanner(_ text: String) -> some View {
        Text(text)
            .font(GoatTokens.Typography.caption)
            .foregroundStyle(palette.foregroundMuted.color)
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette)
    }

    private func emptyCard(title: String, detail: String) -> some View {
        VStack(spacing: 6) {
            Text(title)
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)
            Text(detail)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 36)
        .padding(.horizontal, 20)
        .goatCardStyle(palette)
    }
}

// MARK: - Create Issue Sheet

private struct ForgeIssueCreateSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss

    @Bindable var viewModel: ForgeIssuesListViewModel
    @State private var title = ""
    @State private var bodyText = ""
    @State private var candidateQuery = ""
    @State private var selectedLabels: Set<String> = []
    @State private var selectedAssignees: Set<String> = []

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var canSubmit: Bool {
        !title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && (viewModel.createCapabilities?.create == true)
            && !viewModel.isCreating
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let error = viewModel.createErrorMessage {
                        Text(error)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                    }

                    TextField(ForgeIssuesL10n.createTitlePlaceholder(locale: effectiveLocale), text: $title)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .padding(12)
                        .goatCardStyle(palette)

                    TextEditor(text: $bodyText)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .scrollContentBackground(.hidden)
                        .frame(minHeight: 160)
                        .padding(10)
                        .goatCardStyle(palette)
                        .accessibilityLabel(ForgeIssuesL10n.createBodyPlaceholder(locale: effectiveLocale))

                    if viewModel.createCapabilities?.metadata == true {
                        TextField(
                            ForgeIssuesL10n.searchCandidatesPlaceholder(locale: effectiveLocale),
                            text: $candidateQuery
                        )
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 10)
                        .padding(.vertical, 8)
                        .goatCardStyle(palette)
                        .onSubmit {
                            Task { await viewModel.searchCreateCandidates(query: candidateQuery) }
                        }
                    }

                    if let candidates = viewModel.createCandidates {
                        if !candidates.labels.isEmpty {
                            candidateChipSection(
                                header: ForgeIssuesL10n.labelsHeading(locale: effectiveLocale),
                                values: candidates.labels,
                                selected: $selectedLabels
                            )
                        }
                        if !candidates.assignees.isEmpty {
                            candidateChipSection(
                                header: PullRequestExtendedL10n.assigneesTitle(locale: effectiveLocale),
                                values: candidates.assignees,
                                selected: $selectedAssignees
                            )
                        }
                    }
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(ForgeIssuesL10n.newIssue(locale: effectiveLocale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionCancel, locale: effectiveLocale)) { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(ForgeIssuesL10n.createAction(locale: effectiveLocale)) {
                        Task {
                            let created = await viewModel.createIssue(
                                title: title,
                                body: bodyText,
                                labels: Array(selectedLabels).sorted(),
                                assignees: Array(selectedAssignees).sorted()
                            )
                            if created != nil { dismiss() }
                        }
                    }
                    .disabled(!canSubmit)
                }
            }
            .task {
                await viewModel.prepareCreate()
            }
        }
    }

    private func candidateChipSection(
        header: String,
        values: [String],
        selected: Binding<Set<String>>
    ) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(header)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(values.prefix(30), id: \.self) { value in
                        let isSelected = selected.wrappedValue.contains(value)
                        Button {
                            if isSelected {
                                selected.wrappedValue.remove(value)
                            } else if selected.wrappedValue.count < 30 {
                                selected.wrappedValue.insert(value)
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
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
        }
    }
}

public struct ForgeIssueLabelPill: View {
    @Environment(\.goatPalette) private var palette
    public let label: ForgeIssueLabel

    public init(label: ForgeIssueLabel) {
        self.label = label
    }

    public var body: some View {
        HStack(spacing: 5) {
            Circle()
                .fill(parsedColor)
                .frame(width: 7, height: 7)
            Text(label.name)
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .background(palette.groupedCard.color)
        .clipShape(Capsule(style: .continuous))
        .overlay(Capsule(style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
    }

    private var parsedColor: Color {
        let hex = label.color.trimmingCharacters(in: CharacterSet(charactersIn: "# "))
        guard hex.count == 6, let value = UInt32(hex, radix: 16) else {
            return palette.foregroundMuted.color
        }
        return GoatHexColor(hex: value).color
    }
}
