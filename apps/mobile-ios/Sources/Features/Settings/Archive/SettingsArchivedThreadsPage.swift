import SwiftUI

/// Archived threads (ArchivedThreadsScreen.tsx). Rows are not tappable.
/// RN puts Refresh in the header menu only on Android (:109-118) and uses pull-to-refresh on iOS.
/// This page keeps Refresh in the menu so the labeled action is reachable, and also refreshes on pull.
/// Delete is omitted because the client has no thread-delete call.
public struct SettingsArchivedThreadsPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsArchivedThreadsViewModel

    public init(model: SettingsArchivedThreadsViewModel) {
        self.model = model
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        List {
            if let errorTitle = model.errorTitle {
                Section {
                    SettingsArchiveErrorRow(title: errorTitle, message: model.errorMessage) {
                        Task { await model.refresh() }
                    }
                    .listRowBackground(palette.groupedCard.color)
                }
            }
            if let loading = model.loadingLabel {
                Section {
                    Text(loading).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                        .frame(maxWidth: .infinity)
                        .listRowBackground(Color.clear)
                }
            } else if let title = model.emptyTitle, let detail = model.emptyDetail {
                Section {
                    VStack(spacing: 6) {
                        Text(title).font(.body.weight(.semibold)).foregroundStyle(palette.foreground.color)
                        Text(detail).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                    }
                    .frame(maxWidth: .infinity)
                    .listRowBackground(Color.clear)
                }
            } else {
                let groups = Dictionary(grouping: model.rows, by: \.projectTitle)
                ForEach(groups.keys.sorted(), id: \.self) { project in
                    Section {
                        ForEach(groups[project] ?? []) { row in
                            VStack(alignment: .leading, spacing: 4) {
                                Text(row.title).font(.body.weight(.semibold)).foregroundStyle(palette.foreground.color)
                                if !row.subtitle.isEmpty {
                                    Text(row.subtitle).font(.caption).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                                }
                                if let remote = row.remoteNote {
                                    Text(remote).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                                }
                            }
                            .accessibilityElement(children: .combine)
                            .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                                if let label = model.unarchiveAccessibility(for: row.id) {
                                    Button(GoatL10n.string(.threadsUnarchive, locale: effectiveLocale)) { Task { await model.unarchive(row.id) } }
                                        .accessibilityLabel(label)
                                }
                            }
                            .listRowBackground(palette.groupedCard.color)
                        }
                    } header: {
                        Text(project)
                    }
                }
            }
            SettingsDeletedThreadsSection(model: model)
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .scrollContentBackground(.hidden)
        .background(palette.screen.color)
        .navigationTitle(SettingsRouteName.settingsArchive.localizedTitle(locale: effectiveLocale))
        .searchable(text: $model.searchQuery, prompt: "Search archived threads")
        .refreshable { await model.refresh() }
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Menu {
                    Menu(GoatL10n.string(.paletteHintEnvironment, locale: effectiveLocale)) {
                        Button("All environments") { model.selectEnvironment(nil) }
                        ForEach(model.environments) { environment in
                            Button(environment.label) { model.selectEnvironment(environment.id) }
                        }
                    }
                    Menu("Sort by archived date") {
                        Button("Newest first") { model.selectNewestFirst(true) }
                        Button("Oldest first") { model.selectNewestFirst(false) }
                    }
                    Button("Refresh archived threads") { Task { await model.refresh() } }
                } label: {
                    Image(systemName: "line.3.horizontal.decrease.circle")
                }
                .accessibilityLabel("Archived thread options")
            }
        }
        .task { await model.load() }
    }

}

/// The archive load error with Try again (RN ArchivedThreadsScreen.tsx error state).
struct SettingsArchiveErrorRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let title: String
    let message: String?
    let retry: () -> Void
    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(alignment: .leading, spacing: 8) {
            Text(title).font(.body.weight(.bold)).foregroundStyle(palette.danger.color)
            if let message {
                Text(message).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
            }
            Button(GoatL10n.string(.actionRetry, locale: effectiveLocale), action: retry)
        }
        // Text shares the row with the button: only the button acts (pass-12, RN runs only the pressed control).
        .buttonStyle(.settingsRowAction)
    }
}
