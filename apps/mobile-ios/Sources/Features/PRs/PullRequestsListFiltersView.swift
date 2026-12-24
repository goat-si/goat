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

    private func localized(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: effectiveLocale) }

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
            // No glass group around the menus: iOS 26.1 can misplace the glass of a Menu inside one.
            HStack(spacing: WorkspaceChipMetrics.spacing) {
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
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        }
        .workspaceChipStripShadows()
    }

    // MARK: - Filters Menu

    private var moreFiltersMenu: some View {
        Menu {
            Menu(controls.filters.draft?.label(effectiveLocale) ?? localized("Drafts")) {
                selectableButton(localized("All drafts"), isSelected: controls.filters.draft == nil) {
                    Task { await viewModel.updateControls { $0.filters.draft = nil } }
                }
                ForEach(PullRequestDraftFilter.allCases) { option in
                    selectableButton(option.label(effectiveLocale), isSelected: controls.filters.draft == option) {
                        Task { await viewModel.updateControls { $0.filters.draft = option } }
                    }
                }
            }

            Menu(controls.filters.review?.label(effectiveLocale) ?? localized("Reviews")) {
                selectableButton(localized("All reviews"), isSelected: controls.filters.review == nil) {
                    Task { await viewModel.updateControls { $0.filters.review = nil } }
                }
                ForEach(PullRequestReviewFilter.allCases) { option in
                    selectableButton(option.label(effectiveLocale), isSelected: controls.filters.review == option) {
                        Task { await viewModel.updateControls { $0.filters.review = option } }
                    }
                }
            }

            Menu(controls.filters.checks?.menuTitle(effectiveLocale) ?? localized("Checks")) {
                selectableButton(localized("All checks"), isSelected: controls.filters.checks == nil) {
                    Task { await viewModel.updateControls { $0.filters.checks = nil } }
                }
                ForEach(PullRequestChecksFilter.allCases) { option in
                    selectableButton(option.label(effectiveLocale), isSelected: controls.filters.checks == option) {
                        Task { await viewModel.updateControls { $0.filters.checks = option } }
                    }
                }
            }

            Menu(activeProjectLabel) {
                selectableButton(localized("All projects"), isSelected: controls.projectId == nil) {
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

            selectableButton(localized("Include upstream repos"), isSelected: controls.includeUpstream) {
                Task { await viewModel.updateControls { $0.includeUpstream.toggle() } }
            }

            Menu(controls.sort.label(effectiveLocale)) {
                ForEach(PullRequestSortOrder.allCases) { option in
                    selectableButton(option.label(effectiveLocale), isSelected: controls.sort == option) {
                        Task { await viewModel.updateControls { $0.sort = option } }
                    }
                }
            }

            Divider()

            Button(localized("Reset filters")) {
                Task { await viewModel.resetFilters(clearEnvironment: false) }
            }
            .disabled(!canResetFilters)
        } label: {
            PullRequestFilterMenuChipLabel(
                title: activeFilterCount > 0 ? "\(activeFilterCount)" : localized("Filters"),
                leadingSystemImage: "line.3.horizontal.decrease",
                isActive: activeFilterCount > 0
            )
        }
        .workspaceChipMenu(isSelected: activeFilterCount > 0, isGlass: true)
        .accessibilityLabel(activeFilterCount > 0 ? localized("Filters, \(activeFilterCount) active") : localized("More filters"))
    }

    // MARK: - Environment Menu

    private var environmentMenu: some View {
        let currentLabel = viewModel.environments.first { $0.id == viewModel.selectedEnvironmentId }?.label
            ?? localized("All environments")
        return Menu {
            selectableButton(localized("All environments"), isSelected: viewModel.selectedEnvironmentId == nil) {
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
        .workspaceChipMenu(isSelected: false, isGlass: true)
        .accessibilityLabel(localized("Choose pull request environment"))
    }

    // MARK: - State & Involvement Menus

    private var stateMenu: some View {
        Menu {
            ForEach(PullRequestListStateFilter.allCases) { option in
                selectableButton(option.label(effectiveLocale), isSelected: controls.state == option) {
                    Task { await viewModel.updateControls { $0.state = option } }
                }
            }
        } label: {
            PullRequestFilterMenuChipLabel(title: controls.state.label(effectiveLocale), isActive: controls.state != .open)
        }
        .workspaceChipMenu(isSelected: controls.state != .open, isGlass: true)
        .accessibilityLabel(localized("Filter by state"))
    }

    private var involvementMenu: some View {
        Menu {
            ForEach(PullRequestInvolvementFilter.allCases) { option in
                selectableButton(option.label(effectiveLocale), isSelected: controls.involvement == option) {
                    Task { await viewModel.updateControls { $0.involvement = option } }
                }
            }
        } label: {
            PullRequestFilterMenuChipLabel(title: controls.involvement.label(effectiveLocale), isActive: controls.involvement != .all)
        }
        .workspaceChipMenu(isSelected: controls.involvement != .all, isGlass: true)
        .accessibilityLabel(localized("Filter by involvement"))
    }

    // MARK: - Labels & Author Menus

    private var labelsMenu: some View {
        let title = selectedLabels.isEmpty ? localized("Labels") : localized("Labels \(selectedLabels.count)")
        return Menu {
            Button {
                openFilterSearch(.labels)
            } label: {
                Label(localized("Search labels…"), systemImage: "magnifyingglass")
            }

            selectableButton(localized("All labels"), isSelected: selectedLabels.isEmpty) {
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
        .workspaceChipMenu(isSelected: !selectedLabels.isEmpty, isGlass: true)
        .accessibilityLabel(localized("Filter by label"))
    }

    private var authorMenu: some View {
        let title: String = if let author = selectedAuthor {
            author.caseInsensitiveCompare("me") == .orderedSame ? localized("By you") : author
        } else {
            localized("Author")
        }
        return Menu {
            Button {
                openFilterSearch(.authors)
            } label: {
                Label(localized("Search authors…"), systemImage: "magnifyingglass")
            }

            selectableButton(localized("All authors"), isSelected: selectedAuthor == nil) {
                viewModel.preferences.setAuthor(nil)
                Task { await viewModel.load() }
            }

            selectableButton(localized("Me"), isSelected: selectedAuthor?.caseInsensitiveCompare("me") == .orderedSame) {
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
        .workspaceChipMenu(isSelected: selectedAuthor != nil, isGlass: true)
        .accessibilityLabel(localized("Filter by author"))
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
        guard let selectedView else { return localized("Views") }
        return isModified ? "\(selectedView.name) *" : selectedView.name
    }

    private var isAtLimit: Bool {
        preferences.savedViews.count >= PullRequestPreferencesStore.maxSavedViews
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private func localized(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: effectiveLocale) }

    public var body: some View {
        Menu {
            if preferences.savedViewsStatus == .overflow {
                Button(localized("Some saved views are not shown.")) {}
                    .disabled(true)
            }

            if preferences.savedViewsStatus == .unreadable {
                Button(localized("Saved views could not be read.")) {}
                    .disabled(true)
                Button(localized("Clear saved views"), role: .destructive) {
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

            Button(isAtLimit ? localized("Limit reached, delete a view first") : localized("Save current view…")) {
                draftViewName = scope.controls.involvement == .reviewing ? localized("PRs Requesting My Review") : ""
                isSavePromptPresented = true
            }
            .disabled(preferences.savedViewsStatus == .unreadable || isAtLimit)

            if let selectedView {
                if isModified {
                    Button(localized("Update saved view")) {
                        preferences.updateSavedView(
                            id: selectedView.id,
                            environmentId: scope.environmentId,
                            controls: scope.controls,
                            query: scope.query
                        )
                    }
                }
                Button(localized("Rename view…")) {
                    draftViewName = selectedView.name
                    isRenamePromptPresented = true
                }
                Button(localized("Delete view"), role: .destructive) {
                    preferences.deleteSavedView(id: selectedView.id)
                    viewModel.selectedSavedViewID = nil
                }
            }
        } label: {
            PullRequestFilterMenuChipLabel(title: chipTitle, isActive: selectedView != nil)
        }
        .workspaceChipMenu(isSelected: selectedView != nil, isGlass: true)
        .accessibilityLabel(localized("Saved pull request views"))
        .alert(localized("Save PR view"), isPresented: $isSavePromptPresented) {
            TextField(localized("View name"), text: $draftViewName)
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) {}
            Button(GoatL10n.string(.actionSave, locale: effectiveLocale)) { saveNewView() }
        }
        .alert(localized("Rename PR view"), isPresented: $isRenamePromptPresented) {
            TextField(localized("View name"), text: $draftViewName)
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) {}
            Button(GoatL10n.string(.actionSave, locale: effectiveLocale)) { renameCurrentView() }
        }
        .alert(
            localized("Could not save view"),
            isPresented: Binding(
                get: { validationErrorMessage != nil },
                set: { if !$0 { validationErrorMessage = nil } }
            )
        ) {
            Button(localized("OK"), role: .cancel) { validationErrorMessage = nil }
        } message: {
            Text(validationErrorMessage ?? "")
        }
        .confirmationDialog(
            localized("Clear saved views?"),
            isPresented: $isClearConfirmationPresented,
            titleVisibility: .visible
        ) {
            Button(localized("Clear saved views"), role: .destructive) {
                preferences.clearUnreadableSavedViews()
                viewModel.selectedSavedViewID = nil
            }
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) {}
        } message: {
            Text(localized("This removes the unreadable saved views."))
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

// MARK: - Filter menu chip (ListFilterMenu.tsx, Chip.tsx)

/// The words and icons of a filter menu. The menu draws the pill (workspaceChipMenu).
public struct PullRequestFilterMenuChipLabel: View {
    public let title: String
    public let leadingSystemImage: String?
    public let isActive: Bool

    public init(title: String, leadingSystemImage: String? = nil, isActive: Bool) {
        self.title = title
        self.leadingSystemImage = leadingSystemImage
        self.isActive = isActive
    }

    /// RN ListFilterMenu.tsx:33-34: chips with a leading filter icon (Filters) omit the trailing chevron.
    public var showsTrailingChevron: Bool { leadingSystemImage == nil }

    public var body: some View {
        let chevron = showsTrailingChevron ? "chevron.down" : nil
        if let leadingSystemImage {
            WorkspaceChipLabel(label: title, systemImage: leadingSystemImage, isSelected: isActive, trailingSymbol: chevron)
        } else {
            WorkspaceChipLabel(label: title, isSelected: isActive, trailingSymbol: chevron)
        }
    }
}
