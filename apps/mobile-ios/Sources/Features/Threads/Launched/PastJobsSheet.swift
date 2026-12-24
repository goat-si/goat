import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The last line of the thread list. A tap opens the jobs that ended.
struct PastJobsLine: View {
    @Environment(\.locale) private var locale
    let hosts: [PastJobsCount]
    let onOpen: () -> Void

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Button(action: onOpen) {
            LineThatOpens(text: LaunchedText.pastJobs(hosts.reduce(0) { $0 + $1.count }, language))
                .padding(.horizontal, 20)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityHint(LaunchedText.text(.openPastJobs, language))
    }
}

/// The jobs that ended, 25 at a time.
struct PastJobsSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let model: PastJobsModel
    let machineName: (_ environmentID: String) -> String?
    let onOpen: (ExternalJobItem) -> Void
    let onClose: () -> Void

    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        let hosts = model.jobs.reduce(into: [String]()) { ids, item in if ids.last != item.environmentID { ids.append(item.environmentID) } }
        VStack(spacing: 0) {
            ThreadOrganizeSheetHeader(
                title: LaunchedText.text(.pastTitle, language), closeLabel: GoatL10n.string(.actionClose, locale: language), onClose: onClose
            )
            List {
                ForEach(hosts, id: \.self) { host in
                    // One computer needs no name.
                    if hosts.count > 1 {
                        ThreadListSectionLabel(label: machineName(host) ?? host)
                            .accessibilityAddTraits(.isHeader)
                            .launchedListRow()
                    }
                    let jobs = model.jobs.filter { $0.environmentID == host }
                    ForEach(jobs) { item in
                        ExternalJobRow(item: item, showsDivider: item.id != jobs.last?.id) { onOpen(item) }
                            .launchedListRow()
                            .task { await model.loadMoreIfNeeded(after: item) }
                    }
                }
                if model.jobs.isEmpty, model.end == .complete {
                    Text(LaunchedText.text(.pastEmpty, language))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(maxWidth: .infinity, minHeight: 120)
                        .launchedListRow()
                }
                LaunchedPageFooter(end: model.end, page: model.pagesLoaded, isOfJobs: true) { await model.loadMore() } onRetry: {
                    await model.loadMore()
                }
                .launchedListRow()
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
    }
}
