import SwiftUI

/// RN-parity horizontal filter strip (`PullRequestListFilters.tsx` + `PullRequestSavedViewsMenu.tsx`).
/// Exact chip order: Views, Filters, Environment (when >1), State, Involvement, Labels, Author.
public struct PullRequestsListFiltersView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @Bindable public var viewModel: PullRequestsViewModel
    public let onOpenFilterSearch: ((GoatPullRequestFilterSearchParams) -> Void)?

    public init(
        viewModel: PullRequestsViewModel,
        onOpenFilterSearch: ((GoatPullRequestFilterSearchParams) -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.onOpenFilterSearch = onOpenFilterSearch
    }

    private var controls: PullRequestListControls {
        viewModel.activeControls
    }

    private var selectedLabels: [String] {
        PullRequestListFormatting.distinctIgnoringCase(controls.filters.selectedLabels)
    }

    private var selectedAuthor: String? {
        guard let author = controls.filters.author, !author.isEmpty else { return nil }
        return author
    }

    private var labelOptions: [String] {
        Array(PullRequestListFormatting.distinctIgnoringCase(selectedLabels + viewModel.knownLabels).prefix(60))
    }

    private var authorOptions: [String] {
        let seeded: [String] = if let author = selectedAuthor, author.caseInsensitiveCompare("me") != .orderedSame {
            [author] + viewModel.knownAuthors
        } else {
            viewModel.knownAuthors
        }
        return Array(PullRequestListFormatting.distinctIgnoringCase(seeded).prefix(60))
    }

    private var activeFilterCount: Int {
        controls.activeFilterCount
    }

    private var canResetFilters: Bool {
        activeFilterCount > 0 || controls.sort != .updated
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var activeProjectLabel: String {
        if let projectId = controls.projectId, !projectId.isEmpty,
           let match = viewModel.visibleProjects.first(where: {
               $0.projectId == projectId
                   && (controls.projectEnvironmentId == nil || $0.environmentId == controls.projectEnvironmentId)
           }) {
            return match.name
        }
        return GoatL10n.string(.paletteHintProject, locale: effectiveLocale)
    }

    public var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            WorkspaceGlassGroup(spacing: 8) {
                HStack(spacing: 8) {
                    PullRequestSavedViewsMenuView(viewModel: viewModel)
                    moreFiltersMenu
                    if viewModel.environments.count > 1 {
                        environmentMenu
                    }
                    stateMenu
                    involvementMenu
                    labelsMenu
                    authorMenu
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        }
    }

    // MARK: - Filters Menu

    private var moreFiltersMenu: some View {
        Menu {
            Menu(controls.filters.draft?.label ?? "Drafts") {
                selectableButton("All drafts", isSelected: controls.filters.draft == nil) {
                    Task { await viewModel.updateControls { $0.filters.draft = nil } }
                }
                ForEach(PullRequestDraftFilter.allCases) { option in
                    selectableButton(option.label, isSelected: controls.filters.draft == option) {
                        Task { await viewModel.updateControls { $0.filters.draft = option } }
                    }
                }
            }

            Menu(controls.filters.review?.label ?? "Reviews") {
                selectableButton("All reviews", isSelected: controls.filters.review == nil) {
                    Task { await viewModel.updateControls { $0.filters.review = nil } }
                }
                ForEach(PullRequestReviewFilter.allCases) { option in
                    selectableButton(option.label, isSelected: controls.filters.review == option) {
                        Task { await viewModel.updateControls { $0.filters.review = option } }
                    }
                }
            }

            Menu(controls.filters.checks?.menuTitle ?? "Checks") {
                selectableButton("All checks", isSelected: controls.filters.checks == nil) {
                    Task { await viewModel.updateControls { $0.filters.checks = nil } }
                }
                ForEach(PullRequestChecksFilter.allCases) { option in
                    selectableButton(option.label, isSelected: controls.filters.checks == option) {
                        Task { await viewModel.updateControls { $0.filters.checks = option } }
                    }
                }
            }

            Menu(activeProjectLabel) {
                selectableButton("All projects", isSelected: controls.projectId == nil) {
                    Task {
                        await viewModel.updateControls {
                            $0.projectId = nil
                            $0.projectEnvironmentId = nil
                        }
                    }
                }
                ForEach(viewModel.visibleProjects) { project in
                    let isSelected = controls.projectId == project.projectId
                        && controls.projectEnvironmentId == project.environmentId
                    selectableButton(project.name, isSelected: isSelected) {
                        Task {
                            await viewModel.updateControls {
                                $0.projectId = project.projectId
                                $0.projectEnvironmentId = project.environmentId
                            }
                        }
                    }
                }
            }

            selectableButton("Include upstream repos", isSelected: controls.includeUpstream) {
                Task { await viewModel.updateControls { $0.includeUpstream.toggle() } }
            }

            Menu(controls.sort.label) {
                ForEach(PullRequestSortOrder.allCases) { option in
                    selectableButton(option.label, isSelected: controls.sort == option) {
                        Task { await viewModel.updateControls { $0.sort = option } }
                    }
                }
            }

            Divider()

            Button("Reset filters") {
                Task { await viewModel.resetFilters(clearEnvironment: false) }
            }
            .disabled(!canResetFilters)
        } label: {
            PullRequestFilterMenuChipLabel(
                title: activeFilterCount > 0 ? "\(activeFilterCount)" : "Filters",
                leadingSystemImage: "line.3.horizontal.decrease",
                isActive: activeFilterCount > 0
            )
        }
        .accessibilityLabel(activeFilterCount > 0 ? "Filters, \(activeFilterCount) active" : "More filters")
    }

    // MARK: - Environment Menu

    private var environmentMenu: some View {
        let currentLabel = viewModel.environments.first { $0.id == viewModel.selectedEnvironmentId }?.label
            ?? "All environments"
        return Menu {
            selectableButton("All environments", isSelected: viewModel.selectedEnvironmentId == nil) {
                Task { await viewModel.selectEnvironment(nil) }
            }
            ForEach(viewModel.environments) { env in
                selectableButton(env.label, isSelected: viewModel.selectedEnvironmentId == env.id) {
                    Task { await viewModel.selectEnvironment(env.id) }
                }
            }
        } label: {
            PullRequestFilterMenuChipLabel(title: currentLabel, isActive: false)
        }
        .accessibilityLabel("Choose pull request environment")
    }

    // MARK: - State & Involvement Menus

    private var stateMenu: some View {
        Menu {
            ForEach(PullRequestListStateFilter.allCases) { option in
                selectableButton(option.label, isSelected: controls.state == option) {
                    Task { await viewModel.updateControls { $0.state = option } }
                }
            }
        } label: {
            PullRequestFilterMenuChipLabel(title: controls.state.label, isActive: controls.state != .open)
        }
        .accessibilityLabel("Filter by state")
    }

    private var involvementMenu: some View {
        Menu {
            ForEach(PullRequestInvolvementFilter.allCases) { option in
                selectableButton(option.label, isSelected: controls.involvement == option) {
                    Task { await viewModel.updateControls { $0.involvement = option } }
                }
            }
        } label: {
            PullRequestFilterMenuChipLabel(title: controls.involvement.label, isActive: controls.involvement != .all)
        }
        .accessibilityLabel("Filter by involvement")
    }

    // MARK: - Labels & Author Menus

    private var labelsMenu: some View {
        let title = selectedLabels.isEmpty ? "Labels" : "Labels \(selectedLabels.count)"
        return Menu {
            Button {
                openFilterSearch(.labels)
            } label: {
                Label("Search labels…", systemImage: "magnifyingglass")
            }

            selectableButton("All labels", isSelected: selectedLabels.isEmpty) {
                viewModel.preferences.clearLabels()
                Task { await viewModel.load() }
            }

            if !labelOptions.isEmpty {
                Divider()
                ForEach(labelOptions, id: \.self) { label in
                    let isSelected = selectedLabels.contains { $0.caseInsensitiveCompare(label) == .orderedSame }
                    let hexColor = viewModel.labelColorsByLowercasedName[label.lowercased()]
                    Button {
                        viewModel.preferences.toggleLabel(label)
                        Task { await viewModel.load() }
                    } label: {
                        Label {
                            Text(label)
                        } icon: {
                            if isSelected {
                                Image(systemName: "checkmark")
                            } else if let hexColor {
                                Image(systemName: "circle.fill")
                                    .foregroundStyle(
                                        PullRequestColorHelper.color(hex: hexColor, fallback: palette.iconMuted.color)
                                    )
                            }
                        }
                    }
                }
            }
        } label: {
            PullRequestFilterMenuChipLabel(title: title, isActive: !selectedLabels.isEmpty)
        }
        .accessibilityLabel("Filter by label")
    }

    private var authorMenu: some View {
        let title: String = if let author = selectedAuthor {
            author.caseInsensitiveCompare("me") == .orderedSame ? "By you" : author
        } else {
            "Author"
        }
        return Menu {
            Button {
                openFilterSearch(.authors)
            } label: {
                Label("Search authors…", systemImage: "magnifyingglass")
            }

            selectableButton("All authors", isSelected: selectedAuthor == nil) {
                viewModel.preferences.setAuthor(nil)
                Task { await viewModel.load() }
            }

            selectableButton("Me", isSelected: selectedAuthor?.caseInsensitiveCompare("me") == .orderedSame) {
                viewModel.preferences.setAuthor("me")
                Task { await viewModel.load() }
            }

            if !authorOptions.isEmpty {
                Divider()
                ForEach(authorOptions, id: \.self) { login in
                    let isSelected = selectedAuthor?.caseInsensitiveCompare(login) == .orderedSame
                    selectableButton(login, isSelected: isSelected) {
                        viewModel.preferences.setAuthor(login)
                        Task { await viewModel.load() }
                    }
                }
            }
        } label: {
            PullRequestFilterMenuChipLabel(title: title, isActive: selectedAuthor != nil)
        }
        .accessibilityLabel("Filter by author")
    }

    private func openFilterSearch(_ kind: GoatPullRequestFilterSearchParams.Kind) {
        let params = viewModel.filterSearchParams(for: kind)
        if let onOpenFilterSearch {
            onOpenFilterSearch(params)
        } else {
            navigator?.navigate(.pullRequestFilterSearch(params))
        }
    }

    @ViewBuilder
    private func selectableButton(
        _ title: String,
        isSelected: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            if isSelected {
                Label(title, systemImage: "checkmark")
            } else {
                Text(title)
            }
        }
    }
}

// MARK: - Saved Views Menu (RN PullRequestSavedViewsMenu.tsx)

public struct PullRequestSavedViewsMenuView: View {
    @Environment(\.locale) private var locale
    @Bindable public var viewModel: PullRequestsViewModel
    @State private var isSavePromptPresented = false
    @State private var isRenamePromptPresented = false
    @State private var isClearConfirmationPresented = false
    @State private var draftViewName = ""
    @State private var validationErrorMessage: String?

    public init(viewModel: PullRequestsViewModel) {
        self.viewModel = viewModel
    }

    private var preferences: PullRequestPreferencesStore {
        viewModel.preferences
    }

    private var scope: PullRequestSavedViewScope {
        viewModel.savedViewScope
    }

    private var selectedView: PullRequestSavedView? {
        if let id = viewModel.selectedSavedViewID,
           let match = preferences.savedViews.first(where: { $0.id == id }) {
            return match
        }
        return preferences.savedViews.first { scope.matches($0) }
    }

    private var isModified: Bool {
        guard let selectedView else { return false }
        return !scope.matches(selectedView)
    }

    private var chipTitle: String {
        guard let selectedView else { return "Views" }
        return isModified ? "\(selectedView.name) *" : selectedView.name
    }

    private var isAtLimit: Bool {
        preferences.savedViews.count >= PullRequestPreferencesStore.maxSavedViews
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        Menu {
            if preferences.savedViewsStatus == .overflow {
                Button("Some saved views are not shown.") {}
                    .disabled(true)
            }

            if preferences.savedViewsStatus == .unreadable {
                Button("Saved views could not be read.") {}
                    .disabled(true)
                Button("Clear saved views", role: .destructive) {
                    isClearConfirmationPresented = true
                }
            }

            if !preferences.savedViews.isEmpty {
                ForEach(preferences.savedViews) { view in
                    let isActive = selectedView?.id == view.id && !isModified
                    Button {
                        Task { await viewModel.applySavedView(view) }
                    } label: {
                        if isActive {
                            Label(view.name, systemImage: "checkmark")
                        } else {
                            Text(view.name)
                        }
                    }
                }
                Divider()
            }

            Button(isAtLimit ? "Limit reached, delete a view first" : "Save current view…") {
                draftViewName = scope.controls.involvement == .reviewing ? "PRs Requesting My Review" : ""
                isSavePromptPresented = true
            }
            .disabled(preferences.savedViewsStatus == .unreadable || isAtLimit)

            if let selectedView {
                if isModified {
                    Button("Update saved view") {
                        preferences.updateSavedView(
                            id: selectedView.id,
                            environmentId: scope.environmentId,
                            controls: scope.controls,
                            query: scope.query
                        )
                    }
                }
                Button("Rename view…") {
                    draftViewName = selectedView.name
                    isRenamePromptPresented = true
                }
                Button("Delete view", role: .destructive) {
                    preferences.deleteSavedView(id: selectedView.id)
                    viewModel.selectedSavedViewID = nil
                }
            }
        } label: {
            PullRequestFilterMenuChipLabel(title: chipTitle, isActive: selectedView != nil)
        }
        .accessibilityLabel("Saved pull request views")
        .alert("Save PR view", isPresented: $isSavePromptPresented) {
            TextField("View name", text: $draftViewName)
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) {}
            Button(GoatL10n.string(.actionSave, locale: effectiveLocale)) { saveNewView() }
        }
        .alert("Rename PR view", isPresented: $isRenamePromptPresented) {
            TextField("View name", text: $draftViewName)
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) {}
            Button(GoatL10n.string(.actionSave, locale: effectiveLocale)) { renameCurrentView() }
        }
        .alert(
            "Could not save view",
            isPresented: Binding(
                get: { validationErrorMessage != nil },
                set: { if !$0 { validationErrorMessage = nil } }
            )
        ) {
            Button("OK", role: .cancel) { validationErrorMessage = nil }
        } message: {
            Text(validationErrorMessage ?? "")
        }
        .confirmationDialog(
            "Clear saved views?",
            isPresented: $isClearConfirmationPresented,
            titleVisibility: .visible
        ) {
            Button("Clear saved views", role: .destructive) {
                preferences.clearUnreadableSavedViews()
                viewModel.selectedSavedViewID = nil
            }
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) {}
        } message: {
            Text("This removes the unreadable saved views.")
        }
    }

    private func saveNewView() {
        if let error = PullRequestListFormatting.validateSavedViewName(
            draftViewName,
            existing: preferences.savedViews
        ) {
            validationErrorMessage = error.message
            return
        }
        if let created = preferences.createSavedView(
            name: draftViewName,
            environmentId: scope.environmentId,
            controls: scope.controls,
            query: scope.query
        ) {
            viewModel.selectedSavedViewID = created.id
        }
    }

    private func renameCurrentView() {
        guard let selectedView else { return }
        if let error = PullRequestListFormatting.validateSavedViewName(
            draftViewName,
            existing: preferences.savedViews,
            excludingID: selectedView.id
        ) {
            validationErrorMessage = error.message
            return
        }
        _ = preferences.renameSavedView(id: selectedView.id, to: draftViewName)
    }
}

// MARK: - RN-Parity Glass Filter Menu Chip Chrome (`ListFilterMenu.tsx` + `Chip.tsx`)

public struct PullRequestFilterMenuChipLabel: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.reviewForceMaterialFallback) private var forceMaterialFallback
    public let title: String
    public let leadingSystemImage: String?
    public let isActive: Bool

    public init(title: String, leadingSystemImage: String? = nil, isActive: Bool) {
        self.title = title
        self.leadingSystemImage = leadingSystemImage
        self.isActive = isActive
    }

    /// RN `ListFilterMenu.tsx:33-34`: chips with a leading filter icon (`Filters`) omit the trailing chevron.
    public var showsTrailingChevron: Bool {
        leadingSystemImage == nil
    }

    public var body: some View {
        let textColor = isActive ? palette.primaryForeground.color : palette.foreground.color
        let iconColor = isActive ? palette.primaryForeground.color : palette.iconMuted.color

        chipVisual(textColor: textColor, iconColor: iconColor)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
    }

    @ViewBuilder
    private func chipVisual(textColor: Color, iconColor: Color) -> some View {
        let content = HStack(spacing: 6) {
            if let leadingSystemImage {
                Image(systemName: leadingSystemImage)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(iconColor)
            }
            Text(title)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(textColor)
                .lineLimit(1)
                .goatTabularDigits()
            if showsTrailingChevron {
                Image(systemName: "chevron.down")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(iconColor)
            }
        }
        .fixedSize(horizontal: true, vertical: false)
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
        .frame(minHeight: 34)

        #if os(iOS)
        if #available(iOS 26.0, *), !forceMaterialFallback {
            content
                .glassEffect(
                    isActive
                        ? .regular.tint(palette.primary.color).interactive()
                        : .regular.interactive(),
                    in: Capsule(style: .continuous)
                )
        } else {
            fallbackChipSurface(content)
        }
        #else
        fallbackChipSurface(content)
        #endif
    }

    private func fallbackChipSurface<Content: View>(_ content: Content) -> some View {
        content
            .background(
                Capsule(style: .continuous)
                    .fill(isActive ? palette.primary.color : palette.card.color)
            )
            .overlay(
                Capsule(style: .continuous)
                    .strokeBorder(
                        isActive ? Color.clear : palette.border.color,
                        lineWidth: isActive ? 0 : GoatTokens.Layout.borderWidth
                    )
            )
    }
}
