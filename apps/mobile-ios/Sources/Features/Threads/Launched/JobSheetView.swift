import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// One external job: what it made, what it needs from the person, and its threads.
struct JobSheetView<Row: View, Request: View>: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let model: JobSheetModel
    let requests: (LaunchedThread) -> [InboxDecisionItem]
    @ViewBuilder let row: (LaunchedThread, _ isDivided: Bool) -> Row
    @ViewBuilder let request: (InboxDecisionItem) -> Request
    let onOpenPullRequest: (FfiJobPullRequest) -> Void
    let onOpenArtifact: (FfiJobArtifact) -> Void
    let onMarkAllRead: () -> Void
    let onClose: () -> Void

    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        VStack(spacing: 0) {
            ThreadOrganizeSheetHeader(
                title: model.job.title, subtitle: subtitle, subtitleLineLimit: 2,
                closeLabel: GoatL10n.string(.actionClose, locale: language), onClose: onClose, action: markAllRead
            )
            List {
                ForEach(model.sections, id: \.self) { section($0) }
                LaunchedPageFooter(end: model.end, page: model.pagesLoaded) { await model.loadMore() } onRetry: { await model.retry() }
                    .launchedListRow()
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
    }

    @ViewBuilder
    private func section(_ section: JobSheetModel.Section) -> some View {
        switch section {
        case .made:
            JobChips(pullRequests: model.pullRequests, artifacts: model.artifacts, onOpenPullRequest: onOpenPullRequest, onOpenArtifact: onOpenArtifact)
                .launchedListRow()
        case .needsYou:
            header(LaunchedText.status(.needsYou, language))
            ForEach(model.needsYou) { needsYou($0) }
        case .running:
            header(LaunchedText.status(.running, language))
            rows(model.running)
        case .moreActive:
            Text(LaunchedText.text(.moreActive, language))
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.horizontal, 20)
                .padding(.vertical, 8)
                .launchedListRow()
        case .completed:
            header(LaunchedText.text(.completed, language))
            rows(model.completed)
        }
    }

    private var markAllRead: ThreadOrganizeSheetHeader.Action? {
        guard model.counts.unread > 0 else { return nil }
        return .init(label: LaunchedText.markAllRead(language), systemImage: "envelope.open", isEnabled: model.canMarkAllRead, run: onMarkAllRead)
    }

    private var subtitle: String {
        [model.job.clientLabel, LaunchedText.status(model.job.status, language)].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    private func header(_ title: String) -> some View {
        ThreadListSectionLabel(label: title)
            .accessibilityAddTraits(.isHeader)
            .launchedListRow()
    }

    private func rows(_ threads: [LaunchedThread]) -> some View {
        ForEach(Array(threads.enumerated()), id: \.element.id) { index, thread in
            row(thread, index + 1 < threads.count)
                .launchedListRow()
                .task { await model.loadMoreIfNeeded(after: thread) }
        }
    }

    /// The thread, with the cards of its open requests. A thread whose request is not in the Inbox opens with a tap.
    private func needsYou(_ thread: LaunchedThread) -> some View {
        let open = requests(thread)
        return VStack(alignment: .leading, spacing: 0) {
            row(thread, false)
            ForEach(open) { item in
                request(item)
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                    .padding(.bottom, 12)
            }
        }
        .launchedListRow()
    }
}

/// Pull requests and artifacts. A chip that does not fit goes to the next line.
private struct JobChips: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let pullRequests: [FfiJobPullRequest]
    let artifacts: [FfiJobArtifact]
    let onOpenPullRequest: (FfiJobPullRequest) -> Void
    let onOpenArtifact: (FfiJobArtifact) -> Void

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        // The touch targets of two lines meet, so the lines need no gap of their own.
        SettingsWrapFlowLayout(spacing: 8, lineSpacing: 0) {
            ForEach(pullRequests, id: \.url) { pull in
                chip("#\(pull.number)", symbol: Self.symbol(of: pull), label: LaunchedText.pullRequest(pull, language)) { onOpenPullRequest(pull) }
            }
            ForEach(artifacts, id: \.artifactId) { artifact in
                chip(artifact.title, symbol: "doc.text", label: LaunchedText.artifact(artifact, language)) { onOpenArtifact(artifact) }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
    }

    private static func symbol(of pull: FfiJobPullRequest) -> String {
        switch pull.state.lowercased() {
        case "merged": "arrow.triangle.merge"
        case "closed": "nosign"
        default: pull.isDraft ? "pencil" : "arrow.triangle.pull"
        }
    }

    private func chip(_ title: String, symbol: String, label: String, onOpen: @escaping () -> Void) -> some View {
        Button(action: onOpen) {
            HStack(spacing: 6) {
                Image(systemName: symbol)
                    .foregroundStyle(palette.iconMuted.color)
                Text(title)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .frame(maxWidth: 200)
                    .fixedSize(horizontal: true, vertical: false)
            }
            .font(.footnote.weight(.medium))
            .padding(.horizontal, 12)
            .padding(.vertical, 7)
            .background(RNWorkspaceSurfaces.rnSecondaryPill(for: palette), in: Capsule())
            // Keeps the lines apart when large text makes a chip taller than the touch target.
            .padding(.vertical, 3)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}
