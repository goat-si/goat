import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Every thread a coordinator started.
struct GroupSheetView<Row: View>: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: GroupSheetModel
    @ViewBuilder let row: (LaunchedThread, _ isDivided: Bool) -> Row
    let onOpenGroup: (LaunchedThread, LaunchedGroupCounts) -> Void
    let onMarkAllRead: () -> Void
    let onClose: () -> Void

    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        VStack(spacing: 0) {
            ThreadOrganizeSheetHeader(
                title: model.thread.title, subtitle: LaunchedText.summary(model.counts, language), subtitleLineLimit: 2,
                closeLabel: GoatL10n.string(.actionClose, locale: language), onClose: onClose, action: markAllRead
            )
            filters
            threads
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
    }

    private var filters: some View {
        Picker(LaunchedText.text("Show", "표시", language), selection: $model.filter) {
            ForEach([FfiGroupFilter.running, .unread, .all], id: \.self) { Text(LaunchedText.filter($0, language)).tag($0) }
        }
        .pickerStyle(.segmented)
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 8)
    }

    private var markAllRead: ThreadOrganizeSheetHeader.Action? {
        guard model.counts.unread > 0 else { return nil }
        return .init(label: LaunchedText.markAllRead(language), systemImage: "envelope.open", isEnabled: model.canMarkAllRead, run: onMarkAllRead)
    }

    private var threads: some View {
        List {
            ForEach(Array(model.threads.enumerated()), id: \.element.id) { index, thread in
                let nested = model.nestedCounts[thread.id].flatMap { $0.total > 0 ? $0 : nil }
                VStack(spacing: 0) {
                    row(thread, nested == nil && index + 1 < model.threads.count)
                    if let nested { LaunchedGroupLine(counts: nested) { onOpenGroup(thread, nested) } }
                }
                .launchedListRow()
                .task { await model.loadMoreIfNeeded(after: thread) }
            }
            if model.threads.isEmpty, !model.isShort || !(model.isLoading || model.loadFailed) {
                Text(LaunchedText.empty(model.filter, language))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, minHeight: 120)
                    .launchedListRow()
            }
            // A page that this filter does not wait for loads without a word.
            if model.isShort {
                LaunchedPageFooter(isLoading: model.isLoading, hasFailed: model.loadFailed) { Task { await model.loadMore() } }
                    .launchedListRow()
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .onChange(of: model.filter) { _, filter in
            // Unread may need more pages than the phone has loaded.
            if filter == .unread, model.isShort { Task { await model.loadMore() } }
        }
    }
}
