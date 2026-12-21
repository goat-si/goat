import SwiftUI

/// RN `ThreadListFilters` (`ThreadListFilters.tsx:293-456`): Machine pill, Terminals, All projects, reset.
struct ThreadsFilterRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let machines: [MachineSummary]
    let selectedMachineName: String?
    let needsYouCount: Int
    /// Nil hides the Terminals chip (RN: hidden while searching unless selected).
    let terminalsCount: Int?
    let showsTerminalsChip: Bool
    let terminalsSelected: Bool
    let projects: [ThreadProjectOption]
    let selectedProject: String?
    let selectedProjectLabel: String?
    let showsReset: Bool
    let onMachines: () -> Void
    let onToggleTerminals: () -> Void
    let onSelectProject: (String?) -> Void
    let onReset: () -> Void
    @State private var projectSheetOpen = false

    /// RN `PROJECT_PICKER_SHEET_THRESHOLD`.
    static let projectSheetThreshold = 8

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                WorkspaceMachinePill(machine: nil, machines: machines, selectedMachineName: selectedMachineName,
                                     needsYouCount: needsYouCount, isActive: selectedMachineName != nil,
                                     onTap: onMachines)
                if showsTerminalsChip {
                    let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
                    let terminalsLabel = GoatL10n.string(
                        forKey: "threads_terminals",
                        defaultValue: "Terminals",
                        locale: effectiveLocale
                    )
                    Button(action: onToggleTerminals) {
                        RNCompactChip(label: terminalsCount.map { "\(terminalsLabel) \($0)" } ?? terminalsLabel,
                                      isSelected: terminalsSelected, isGlass: true) {
                            Image(systemName: "terminal")
                                .font(.footnote.weight(.medium))
                                .foregroundStyle(terminalsSelected ? palette.primaryForeground.color : palette.iconMuted.color)
                                .accessibilityHidden(true)
                        }
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(terminalsCount.map { "\(terminalsLabel), \($0)" } ?? terminalsLabel)
                    .accessibilityAddTraits(terminalsSelected ? .isSelected : [])
                }
                if !terminalsSelected { projectControl }
                if showsReset {
                    Button(action: onReset) {
                        Image(systemName: "xmark.circle.fill")
                            .font(.system(size: 18))
                            .foregroundStyle(palette.iconMuted.color)
                            .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Reset thread filters")
                }
            }
            .padding(.horizontal, 20)
            .padding(.top, 2)
            .padding(.bottom, 10)
        }
        .fixedSize(horizontal: false, vertical: true)
        .sheet(isPresented: $projectSheetOpen) {
            ThreadsProjectPickerSheet(projects: projects, selected: selectedProject, onSelect: onSelectProject)
                .environment(\.goatPalette, palette)
        }
    }

    @ViewBuilder
    private var projectControl: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let allProjectsLabel = GoatL10n.string(
            forKey: "threads_all_projects",
            defaultValue: "All projects",
            locale: effectiveLocale
        )
        let label = selectedProjectLabel ?? allProjectsLabel
        if projects.count > Self.projectSheetThreshold {
            Button { projectSheetOpen = true } label: {
                RNCompactChip(label: label, isSelected: selectedProject != nil, trailingSymbol: "chevron.down", isGlass: true)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Filter threads by project")
            // Shell hook (S1, P19Q-02): RN marks the project filter selected while a project filters (`ListFilterMenu.tsx:18`).
            .accessibilityAddTraits(selectedProject != nil ? .isSelected : [])
        } else {
            Menu {
                Section("Filter threads by project") {
                    Picker("Filter threads by project", selection: Binding(
                        get: { selectedProject },
                        set: { onSelectProject($0) }
                    )) {
                        Text(allProjectsLabel).tag(String?.none)
                        ForEach(projects, id: \.key) { Text($0.label).tag(String?.some($0.key)) }
                    }
                    .pickerStyle(.inline)
                    .labelsHidden()
                }
            } label: {
                RNCompactChip(label: label, isSelected: selectedProject != nil, trailingSymbol: "chevron.down", isGlass: true)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            }
            .menuStyle(.button)
            .buttonStyle(.plain)
            .menuIndicator(.hidden)
            .accessibilityLabel("Filter threads by project")
            .accessibilityValue(label)
            .accessibilityAddTraits(selectedProject != nil ? .isSelected : [])
        }
    }
}

/// RN `ProjectPickerSheet` (`ThreadListFilters.tsx:40-291`): searchable "Projects" form sheet; the query clears on close.
struct ThreadsProjectPickerSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    let projects: [ThreadProjectOption]
    let selected: String?
    let onSelect: (String?) -> Void
    @State private var query = ""

    private var matches: [ThreadProjectOption] {
        let needle = query.trimmingCharacters(in: .whitespaces).lowercased()
        return needle.isEmpty ? projects : projects.filter { $0.label.lowercased().contains(needle) }
    }

    var body: some View {
        NavigationStack {
            Group {
                if matches.isEmpty {
                    ThreadsMessageView(title: "No matching projects", detail: "Try a different search term.")
                } else {
                    List {
                        if query.trimmingCharacters(in: .whitespaces).isEmpty {
                            let allProjectsLabel = GoatL10n.string(
                                forKey: "threads_all_projects",
                                defaultValue: "All projects",
                                locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
                            )
                            row(allProjectsLabel, isSelected: selected == nil) { choose(nil) }
                        }
                        ForEach(matches, id: \.key) { project in
                            row(project.label, isSelected: selected == project.key) { choose(project.key) }
                        }
                    }
                    .listStyle(.plain)
                }
            }
            .searchable(text: $query, prompt: "Search projects")
            .toolbar {
                ToolbarItem(placement: .principal) {
                    HStack(spacing: 8) {
                        Text("Projects").font(.headline)
                        Text("\(projects.count)").font(.caption).foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                ToolbarItem(placement: .cancellationAction) {
                    Button { dismiss() } label: { Image(systemName: "xmark") }
                        .accessibilityLabel(
                            GoatL10n.string(.actionClose, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
                        )
                }
            }
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
        }
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
    }

    private func choose(_ project: String?) {
        onSelect(project)
        dismiss()
    }

    private func row(_ title: String, isSelected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack {
                Text(title).font(.body.weight(.medium)).foregroundStyle(palette.foreground.color)
                Spacer()
                if isSelected { Image(systemName: "checkmark").foregroundStyle(palette.foreground.color) }
            }
            .frame(minHeight: 48)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

/// RN `WorkspaceSearchField` for Threads: autofocus on open, clear refocuses, the search key dismisses the keyboard.
struct ThreadsSearchField: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Binding var text: String
    @FocusState private var focused: Bool

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            TextField(GoatL10n.string(.threadsSearchPlaceholder, locale: effectiveLocale), text: $text)
                .focused($focused)
                .submitLabel(.search)
                .onSubmit { focused = false }
                .textFieldStyle(.plain)
                #if os(iOS)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                #endif
            if !text.isEmpty {
                Button {
                    text = ""
                    focused = true
                } label: {
                    Image(systemName: "xmark.circle.fill").foregroundStyle(palette.iconMuted.color)
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Clear search")
            }
        }
        .padding(.leading, 16)
        .padding(.trailing, text.isEmpty ? 16 : 4)
        .frame(minHeight: 48)
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: 24, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 24, style: .continuous)
            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 8)
        .onAppear { focused = true }
    }
}
