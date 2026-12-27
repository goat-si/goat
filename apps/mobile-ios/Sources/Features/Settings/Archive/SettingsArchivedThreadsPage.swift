import SwiftUI

/// Archived threads (ArchivedThreadsScreen.tsx). Rows are not tappable.
/// RN puts Refresh in the header menu only on Android (:109-118) and uses pull-to-refresh on iOS.
/// This page keeps Refresh in the menu so the labeled action is reachable, and also refreshes on pull.
/// Swipe or touch and hold a row for Unarchive and a confirmed Delete. After a delete the page offers Undo for a while,
/// and the Recently deleted section keeps the thread for 7 days when the host does.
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
                            .opacity(model.deletingThreadID == row.id ? 0.5 : 1)
                            .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                                rowActions(row, locale: effectiveLocale)
                            }
                            .contextMenu {
                                rowActions(row, locale: effectiveLocale)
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
        .searchable(text: $model.searchQuery, prompt: GoatL10n.sourceText("Search archived threads", locale: effectiveLocale))
        .refreshable { await model.refresh() }
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Menu {
                    Menu(GoatL10n.string(.paletteHintEnvironment, locale: effectiveLocale)) {
                        Button(GoatL10n.sourceText("All environments", locale: effectiveLocale)) { model.selectEnvironment(nil) }
                        ForEach(model.environments) { environment in
                            Button(environment.label) { model.selectEnvironment(environment.id) }
                        }
                    }
                    Menu(GoatL10n.sourceText("Sort by archived date", locale: effectiveLocale)) {
                        Button(GoatL10n.sourceText("Newest first", locale: effectiveLocale)) { model.selectNewestFirst(true) }
                        Button(GoatL10n.sourceText("Oldest first", locale: effectiveLocale)) { model.selectNewestFirst(false) }
                    }
                    Button(GoatL10n.sourceText("Refresh archived threads", locale: effectiveLocale)) { Task { await model.refresh() } }
                } label: {
                    Image(systemName: "line.3.horizontal.decrease.circle")
                }
                .accessibilityLabel(GoatL10n.sourceText("Archived thread options", locale: effectiveLocale))
            }
        }
        .task { await model.load() }
        .safeAreaInset(edge: .bottom) {
            if let receipt = model.deleteUndo {
                SettingsArchiveUndoBar(
                    title: receipt.displayTitle(locale: effectiveLocale), locale: effectiveLocale,
                    undo: { Task { await model.undoDelete() } }
                )
                .task(id: receipt.id) {
                    do { try await Task.sleep(for: SettingsArchiveUndoBar.duration) } catch { return }
                    model.dismissDeleteUndo()
                }
            }
        }
        .alert(model.deletePrompt?.title ?? "", isPresented: Binding(
            get: { model.deletePrompt != nil }, set: { _ in }
        ), presenting: model.deletePrompt) { _ in
            Button(GoatL10n.string(.actionDelete, locale: effectiveLocale), role: .destructive) { Task { await model.confirmDelete() } }
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) { model.cancelDelete() }
        } message: { prompt in
            Text(prompt.message)
        }
        .alert(model.deleteFailure?.title ?? "", isPresented: Binding(
            get: { model.deleteFailure != nil }, set: { if !$0 { model.dismissDeleteFailure() } }
        ), presenting: model.deleteFailure) { _ in
            Button(GoatL10n.sourceText("OK", locale: effectiveLocale), role: .cancel) { model.dismissDeleteFailure() }
        } message: { failure in
            Text(failure.message)
        }
    }

    @ViewBuilder
    private func rowActions(_ row: SettingsArchivedThreadRow, locale: Locale) -> some View {
        let titles = model.swipeTitles(for: row.id)
        if let label = model.unarchiveAccessibility(for: row.id) {
            Button(GoatL10n.string(.threadsUnarchive, locale: locale)) { Task { await model.unarchive(row.id) } }
                .accessibilityLabel(label)
                .disabled(model.deletingThreadID == row.id)
        }
        if titles.contains("Delete") {
            // No destructive role: List would drop the row before the confirmation answers.
            Button(GoatL10n.string(.actionDelete, locale: locale)) { Task { await model.requestDelete(row.id, locale: locale) } }
                .tint(palette.danger.color)
                .accessibilityLabel(SettingsL10n.pair(en: "Delete \(row.title)", ko: "\(row.title) 삭제", locale: locale))
                .disabled(model.deletingThreadID != nil)
        }
    }
}

/// "Deleted thread" with Undo above the bottom edge, like the Threads list's undo notice.
struct SettingsArchiveUndoBar: View {
    static let duration: Duration = .seconds(8)
    @Environment(\.goatPalette) private var palette
    let title: String
    let locale: Locale
    let undo: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            Text(SettingsL10n.pair(en: "Deleted “\(title)”", ko: "“\(title)” 삭제됨", locale: locale))
                .font(.subheadline)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
            Spacer(minLength: 8)
            Button(action: undo) {
                Text(GoatL10n.string(.actionUndo, locale: locale))
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                    .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
        .padding(.leading, 16)
        .padding(.trailing, 8)
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(palette.hairlineColor, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .padding(.horizontal, 16)
        .padding(.bottom, 8)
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
