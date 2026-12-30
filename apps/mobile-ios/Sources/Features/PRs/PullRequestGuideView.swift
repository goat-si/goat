import SwiftUI

// MARK: - Review Guide Notice State (RN reviewGuideState.ts + GuideNotice.tsx)

public enum PullRequestGuideNoticeKind: String, Sendable, Equatable {
    case writing, failed, unavailable, loading, stale, empty, ready
}

public struct PullRequestGuideNoticeModel: Sendable, Equatable {
    public let kind: PullRequestGuideNoticeKind; public let title: String; public let description: String
    public let action: String; public let startedLabel: String?; public let hasGuide: Bool; public let canWrite: Bool

    public static func resolve(envelope: PullRequestReviewGuideEnvelope?, isBusy: Bool, errorMessage: String?) -> PullRequestGuideNoticeModel {
        let guide = envelope?.guide
        let hasGuide = guide != nil, canWrite = envelope?.canWrite ?? false
        let isStale = guide != nil && envelope != nil && guide?.headSha != envelope?.currentHeadSha
        func make(_ kind: PullRequestGuideNoticeKind, _ title: String, _ desc: String, _ action: String, started: String? = nil) -> Self {
            .init(kind: kind, title: title, description: desc, action: action, startedLabel: started, hasGuide: hasGuide, canWrite: canWrite)
        }
        let writingDesc = hasGuide ? ForgeText.guideRewritingBody.string() : ForgeText.guideWritingBody.string()
        let writingAction = hasGuide ? ForgeText.guideRewritingAction.string() : ForgeText.guideWritingAction.string()
        if case .running(let started) = envelope?.runState { return make(.writing, ForgeText.guideRewriting.string(), writingDesc, writingAction, started: started) }
        if isBusy && envelope != nil { return make(.writing, ForgeText.guideRewriting.string(), writingDesc, writingAction) }
        if case .failed(let failedSha, let detail) = envelope?.runState, failedSha == envelope?.currentHeadSha { return make(.failed, ForgeText.guideWriteFailed.string(), detail, ForgeText.guideTryAgain.string()) }
        if let errorMessage, !errorMessage.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return make(.unavailable, ForgeText.guideRefreshFailed.string(), errorMessage, ForgeText.guideTryAgain.string()) }
        if envelope == nil { return make(.loading, ForgeText.guideTitle.string(), ForgeText.guideChecking.string(), ForgeText.guideLoading.string()) }
        if isStale { return make(.stale, ForgeText.guideStale.string(), ForgeText.guideStaleBody.string(), ForgeText.guideRewrite.string()) }
        if hasGuide { return make(.ready, ForgeText.guideTitle.string(), "", "") }
        return make(.empty, ForgeText.guideTitle.string(), ForgeText.guideEmptyBody.string(), ForgeText.guideWrite.string())
    }
}

private func guideStopPaths(_ stop: PullRequestGuideStop) -> [String] {
    var seen = Set<String>()
    return (stop.excerpts.map(\.path) + stop.notes.map(\.path) + stop.files.map(\.path)).filter { seen.insert($0).inserted }
}

// MARK: - Guide Notice Card

private struct PullRequestGuideNoticeCard: View {
    @Environment(\.goatPalette) private var palette
    let notice: PullRequestGuideNoticeModel
    let onRefresh: @MainActor () async -> Void
    let onGenerate: @MainActor () async -> Void

    private var isFailed: Bool { notice.kind == .failed || notice.kind == .unavailable }
    private var isBusy: Bool { notice.kind == .loading || notice.kind == .writing }

    var body: some View {
        if notice.kind != .ready {
            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 10) {
                    Image(systemName: isFailed ? "exclamationmark.circle" : (isBusy ? "clock" : "list.number"))
                        .font(.system(size: 18, weight: .medium))
                        .foregroundStyle(isFailed ? palette.danger.color : palette.iconMuted.color)
                    Text(notice.hasGuide ? notice.title : ForgeText.guideTitle.string())
                        .font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
                }
                Text(notice.description)
                    .font(GoatTokens.Typography.body).foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, minHeight: notice.hasGuide ? nil : 64, alignment: .topLeading)
                HStack(alignment: .center, spacing: 12) {
                    if notice.canWrite || isBusy || notice.kind == .unavailable {
                        if notice.hasGuide { GoatSecondaryButton(notice.action, isDisabled: isBusy) { triggerAction() } }
                        else { GoatPrimaryButton(notice.action, isDisabled: isBusy) { triggerAction() } }
                    } else {
                        Text(notice.kind == .failed ? ForgeText.guideFailedNoAccess.string() : ForgeText.guideNeedsAccess.string())
                            .font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 0)
                    if notice.kind == .writing, let started = notice.startedLabel, !started.isEmpty {
                        Text(ForgeText.guideStarted.format(GoatL10n.activeLocale, "\(started)")).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                    }
                }
            }
            .padding(notice.hasGuide ? 14 : 18)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        }
    }

    private func triggerAction() {
        Task { if notice.kind == .unavailable { await onRefresh() } else { await onGenerate() } }
    }
}

// MARK: - Guide Tab Content View

public struct PullRequestGuideTabContentView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    public let target: GoatPullRequestTarget; public let coordinator: PullRequestCoordinatorStore
    public let envelope: PullRequestReviewGuideEnvelope?; public let isBusy: Bool; public let errorMessage: String?
    public let onRefresh: @MainActor () async -> Void; public let onGenerate: @MainActor () async -> Void

    public init(
        target: GoatPullRequestTarget,
        coordinator: PullRequestCoordinatorStore,
        envelope: PullRequestReviewGuideEnvelope?,
        isBusy: Bool,
        errorMessage: String?,
        onRefresh: @escaping @MainActor () async -> Void,
        onGenerate: @escaping @MainActor () async -> Void
    ) {
        self.target = target; self.coordinator = coordinator; self.envelope = envelope
        self.isBusy = isBusy; self.errorMessage = errorMessage; self.onRefresh = onRefresh; self.onGenerate = onGenerate
    }

    private var notice: PullRequestGuideNoticeModel {
        PullRequestGuideNoticeModel.resolve(envelope: envelope, isBusy: isBusy, errorMessage: errorMessage)
    }

    private var canRewriteFromMenu: Bool {
        guard let envelope, envelope.canWrite, notice.kind == .ready else { return false }
        return !isBusy
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            if envelope?.enabled == false {
                Text(ForgeText.guideDisabled.string())
                    .font(GoatTokens.Typography.body).foregroundStyle(palette.foregroundMuted.color)
            } else {
                PullRequestGuideNoticeCard(notice: notice, onRefresh: onRefresh, onGenerate: onGenerate)
                if let guide = envelope?.guide { guideOutline(guide) }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func guideOutline(_ guide: PullRequestReviewGuide) -> some View {
        let uniqueFileCount = max(guide.fileCount, Set(guide.stops.flatMap(guideStopPaths)).count)
        let stopsLabel = guide.stops.count == 1 ? GoatL10n.sourceText("1 stop") : GoatL10n.sourceText("\(guide.stops.count) stops")
        let filesLabel = uniqueFileCount == 1 ? GoatL10n.sourceText("through 1 file") : GoatL10n.sourceText("through \(uniqueFileCount) files")

        return VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .center, spacing: 8) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(stopsLabel).font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color).goatTabularDigits()
                    Text(filesLabel).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).goatTabularDigits()
                }
                Spacer(minLength: 8)
                Menu {
                    Button { coordinator.preferences.toggleCodeWordBreak() } label: {
                        Label(ForgeText.wordWrap.string(), systemImage: coordinator.preferences.codeWordBreak ? "checkmark" : "text.alignleft")
                    }
                    if canRewriteFromMenu {
                        Button { Task { await onGenerate() } } label: {
                            Label(ForgeText.guideRewrite.string(), systemImage: "arrow.clockwise")
                        }
                    }
                } label: {
                    Image(systemName: "ellipsis")
                        .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color).goatMinTouchTarget()
                }
                .accessibilityLabel(ForgeText.guideOptions.string())
            }

            if let intro = guide.stops.first?.summary, !intro.isEmpty {
                ThreadMarkdownRendererView(markdown: intro, isMutedProse: false, insideBorderedSurface: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }

            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(guide.stops.enumerated()), id: \.offset) { position, stop in
                    timelineStopRow(guide: guide, stop: stop, position: position, isLast: position == guide.stops.count - 1)
                }
            }

            if !guide.stops.isEmpty {
                HStack { Spacer(minLength: 0); GoatSecondaryButton(ForgeText.guideStartTour.string(), systemImage: "arrow.right") { openStop(guide: guide, position: 0) } }
            }
        }
    }

    private func timelineStopRow(guide: PullRequestReviewGuide, stop: PullRequestGuideStop, position: Int, isLast: Bool) -> some View {
        let paths = guideStopPaths(stop)
        let firstName = paths.first.map(PullRequestFilterRules.fileBasename) ?? ForgeText.guideContext.string()
        let subtitle = paths.count > 1 ? "\(firstName) +\(paths.count - 1)" : firstName

        return Button { openStop(guide: guide, position: position) } label: {
            HStack(alignment: .top, spacing: 14) {
                VStack(spacing: 0) {
                    Text("\(position + 1)")
                        .font(GoatTokens.Typography.caption).foregroundStyle(palette.foreground.color).goatTabularDigits()
                        .frame(width: 30, height: 30).background(palette.groupedCard.color).clipShape(Circle())
                        .overlay(Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                    if !isLast {
                        Rectangle().fill(palette.hairlineColor).frame(width: 1).frame(minHeight: 24, maxHeight: .infinity)
                    }
                }
                .frame(width: 30)

                VStack(alignment: .leading, spacing: 4) {
                    Text(stop.title).font(GoatTokens.Typography.rowTitle).foregroundStyle(palette.foreground.color).multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                    HStack(spacing: 6) {
                        if stop.attention != nil { Image(systemName: "eye").font(.system(size: 13, weight: .medium)).foregroundStyle(palette.warning.color) }
                        Text(subtitle).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                    }
                }
                .padding(.top, 2).padding(.bottom, isLast ? 4 : 20).frame(maxWidth: .infinity, alignment: .leading)
                Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(palette.iconMuted.color).padding(.top, 8)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(ForgeText.guideStopNamed.format(GoatL10n.activeLocale, "\(position + 1)", stop.title))
    }

    private func openStop(guide: PullRequestReviewGuide, position: Int) {
        navigator?.navigate(.pullRequestGuideStop(GoatPullRequestGuideStopParams(
            target: target, position: position, guideHeadSha: guide.headSha, guideGeneratedAt: guide.generatedAt
        )))
    }
}

// MARK: - Guide Stop Content View (Non-ScrollView for ImageRenderer Snapshots)

public struct PullRequestGuideStopContentView: View {
    @Environment(\.goatPalette) private var palette

    public let target: GoatPullRequestTarget; public let params: GoatPullRequestGuideStopParams
    public let envelope: PullRequestReviewGuideEnvelope?; public let diffFiles: [DiffFileDetail]
    public let isLoadingDiff: Bool; public let diffError: String?; public let errorMessage: String?
    public let canReview: Bool; public let wordWrap: Bool
    public let onRefreshGuide: @MainActor () async -> Void; public let onGenerateGuide: @MainActor () async -> Void
    public let onOpenExcerpt: ((PullRequestGuideExcerpt) -> Void)?; public let onOpenFile: ((String) -> Void)?
    public let onAdvance: (() -> Void)?

    public init(
        target: GoatPullRequestTarget, params: GoatPullRequestGuideStopParams, envelope: PullRequestReviewGuideEnvelope?,
        diffFiles: [DiffFileDetail] = [], isLoadingDiff: Bool = false, diffError: String? = nil,
        errorMessage: String? = nil, canReview: Bool = true, wordWrap: Bool = true,
        onRefreshGuide: @escaping @MainActor () async -> Void = {}, onGenerateGuide: @escaping @MainActor () async -> Void = {},
        onOpenExcerpt: ((PullRequestGuideExcerpt) -> Void)? = nil, onOpenFile: ((String) -> Void)? = nil, onAdvance: (() -> Void)? = nil
    ) {
        self.target = target; self.params = params; self.envelope = envelope; self.diffFiles = diffFiles
        self.isLoadingDiff = isLoadingDiff; self.diffError = diffError; self.errorMessage = errorMessage
        self.canReview = canReview; self.wordWrap = wordWrap; self.onRefreshGuide = onRefreshGuide
        self.onGenerateGuide = onGenerateGuide; self.onOpenExcerpt = onOpenExcerpt; self.onOpenFile = onOpenFile; self.onAdvance = onAdvance
    }

    private var guide: PullRequestReviewGuide? { envelope?.guide }
    private var isStale: Bool { guard let guide, let envelope else { return false }; return guide.headSha != envelope.currentHeadSha }
    private var changedGuide: Bool {
        guard let guide else { return false }
        return guide.headSha != params.guideHeadSha || guide.generatedAt != params.guideGeneratedAt
    }
    private var clampedPosition: Int {
        guard let guide, !guide.stops.isEmpty else { return max(0, params.position) }
        return max(0, min(params.position, guide.stops.count - 1))
    }
    private var currentStop: PullRequestGuideStop? {
        guard let guide, guide.stops.indices.contains(clampedPosition) else { return nil }
        return guide.stops[clampedPosition]
    }
    private var notice: PullRequestGuideNoticeModel {
        PullRequestGuideNoticeModel.resolve(envelope: envelope, isBusy: false, errorMessage: errorMessage)
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            if envelope?.enabled == false {
                Text(ForgeText.guideDisabled.string()).font(GoatTokens.Typography.body).foregroundStyle(palette.foregroundMuted.color)
            } else if changedGuide {
                Text(ForgeText.guideRewritten.string()).font(GoatTokens.Typography.body).foregroundStyle(palette.foregroundMuted.color)
            } else if let stop = currentStop, let guide {
                PullRequestGuideNoticeCard(notice: notice, onRefresh: onRefreshGuide, onGenerate: onGenerateGuide)
                Text(stop.title).font(.system(size: 22, weight: .semibold)).foregroundStyle(palette.foreground.color).fixedSize(horizontal: false, vertical: true)
                if !stop.summary.isEmpty {
                    ThreadMarkdownRendererView(markdown: stop.summary, isMutedProse: false, insideBorderedSurface: false)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                if let attention = stop.attention { attentionCard(attention) }
                if isStale {
                    Text(ForgeText.guideExcerptsHidden.string())
                        .font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                } else {
                    ForEach(Array(stop.excerpts.enumerated()), id: \.offset) { excerptCard($1) }
                }
                if let diffError, !diffError.isEmpty {
                    Text(diffError).font(GoatTokens.Typography.caption).foregroundStyle(palette.danger.color)
                }
                if !stop.notes.isEmpty { notesSection(stop.notes) }
                if !stop.files.isEmpty { filesSection(stop.files) }
                if !stop.questions.isEmpty { questionsSection(stop.questions) }
                advanceFooter(guide: guide)
            } else {
                Text(errorMessage ?? ForgeText.guideLoadingStop.string()).font(GoatTokens.Typography.body).foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(GoatTokens.Layout.screenHorizontalPadding)
    }

    private func attentionCard(_ attention: PullRequestGuideAttention) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Image(systemName: "eye").font(.system(size: 16, weight: .medium)).foregroundStyle(palette.iconMuted.color)
                Text(attention.kind.label).font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
            }
            Text(attention.note).font(GoatTokens.Typography.body).foregroundStyle(palette.foreground.color).fixedSize(horizontal: false, vertical: true)
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
    }

    private func excerptCard(_ excerpt: PullRequestGuideExcerpt) -> some View {
        let matchedLines = excerptLines(for: excerpt)
        return VStack(alignment: .leading, spacing: 8) {
            if let caption = excerpt.caption, !caption.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Text(caption).font(GoatTokens.Typography.body).foregroundStyle(palette.foreground.color).fixedSize(horizontal: false, vertical: true)
            }
            VStack(alignment: .leading, spacing: 0) {
                Button { onOpenExcerpt?(excerpt) } label: {
                    HStack(spacing: 8) {
                        Text(excerpt.path).font(GoatTokens.Typography.mono).foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1).truncationMode(.middle).frame(maxWidth: .infinity, alignment: .leading)
                        Text(PullRequestNumberFormatting.lineRange(start: excerpt.start, end: excerpt.end)).font(GoatTokens.Typography.badge).foregroundStyle(palette.foregroundMuted.color).goatTabularDigits()
                        Image(systemName: "arrow.up.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(palette.iconMuted.color)
                    }
                    .padding(.horizontal, 12).padding(.vertical, 10)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget).background(palette.groupedCard.color).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
                if !matchedLines.isEmpty {
                    Button { onOpenExcerpt?(excerpt) } label: {
                        VStack(alignment: .leading, spacing: 0) { ForEach(matchedLines) { excerptLineRow($0) } }
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .buttonStyle(.plain)
                } else {
                    let fallbackMessage = isLoadingDiff
                        ? ForgeText.loadingNamed.format(GoatL10n.activeLocale, excerpt.path)
                        : ForgeText.excerptMissing.format(GoatL10n.activeLocale, "\(excerpt.path):\(PullRequestNumberFormatting.lineRange(start: excerpt.start, end: excerpt.end))")
                    Text(fallbackMessage)
                        .font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).padding(12)
                }
            }
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        }
    }

    private func excerptLineRow(_ line: DiffLineItem) -> some View {
        let number = line.newLine ?? line.oldLine
        let (prefix, bg, fg): (String, Color, Color) = switch line.kind {
        case .addition: ("+", palette.diffAddSurface.color, palette.diffAddForeground.color)
        case .deletion: ("-", palette.diffRemoveSurface.color, palette.diffRemoveForeground.color)
        case .context: (" ", palette.card.color, palette.foreground.color)
        case .noNewline: ("\\", palette.groupedCard.color, palette.foregroundMuted.color)
        }
        return HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(number.map(String.init) ?? "")
                .font(GoatTokens.Typography.mono).foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits().frame(width: 32, alignment: .trailing)
            Text("\(prefix)\(line.content)")
                .font(GoatTokens.Typography.mono).foregroundStyle(fg)
                .lineLimit(wordWrap ? nil : 1).frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 8).padding(.vertical, 3).background(bg)
    }

    private func excerptLines(for excerpt: PullRequestGuideExcerpt) -> [DiffLineItem] {
        guard let file = diffFiles.first(where: { $0.summary.path == excerpt.path || $0.summary.oldPath == excerpt.path }) else { return [] }
        let allLines = file.hunks.flatMap(\.lines)
        let filtered = allLines.filter { line in
            let lineNum = (excerpt.side == "old" || excerpt.side == "left") ? line.oldLine : (line.newLine ?? line.oldLine)
            guard let lineNum else { return false }
            return lineNum >= excerpt.start && lineNum <= excerpt.end
        }
        return filtered.isEmpty ? Array(allLines.prefix(8)) : filtered
    }

    private func notesSection(_ notes: [PullRequestGuideNote]) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(ForgeText.guideNotes.string()).font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
            ForEach(Array(notes.enumerated()), id: \.offset) { index, note in
                let letter = UnicodeScalar(65 + (index % 26)).map(String.init) ?? "\(index + 1)"
                HStack(alignment: .top, spacing: 12) {
                    Text(letter).font(GoatTokens.Typography.badge).foregroundStyle(palette.foreground.color)
                        .frame(width: 28, height: 28).background(palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                    VStack(alignment: .leading, spacing: 4) {
                        Text(note.title).font(GoatTokens.Typography.rowTitle).foregroundStyle(palette.foreground.color)
                        Text(PullRequestNumberFormatting.lineLocation(path: note.path, line: note.line))
                            .font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).goatTabularDigits()
                        Text(note.body).font(GoatTokens.Typography.body).foregroundStyle(palette.foreground.color).fixedSize(horizontal: false, vertical: true)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
    }

    private func filesSection(_ files: [PullRequestGuideFileRef]) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(ForgeText.guideFiles.string()).font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(files.enumerated()), id: \.offset) { index, file in
                    if index > 0 { Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth) }
                    Button { onOpenFile?(file.path) } label: {
                        HStack(spacing: 10) {
                            Image(systemName: "doc").font(.system(size: 15, weight: .medium)).foregroundStyle(palette.iconMuted.color)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(file.path).font(GoatTokens.Typography.rowTitle).foregroundStyle(palette.foreground.color).lineLimit(1).truncationMode(.middle)
                                if let note = file.note, !note.isEmpty {
                                    Text(note).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).fixedSize(horizontal: false, vertical: true)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(palette.iconMuted.color)
                        }
                        .padding(.horizontal, 14).padding(.vertical, 12).frame(minHeight: GoatTokens.Layout.minTouchTarget).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
            .goatCardStyle(palette)
        }
    }

    private func questionsSection(_ questions: [String]) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(ForgeText.guideQuestions.string()).font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
            ForEach(Array(questions.enumerated()), id: \.offset) { _, question in
                HStack(alignment: .top, spacing: 8) {
                    Text("\u{2022}").font(GoatTokens.Typography.body).foregroundStyle(palette.foregroundMuted.color)
                    Text(question).font(GoatTokens.Typography.body).foregroundStyle(palette.foreground.color).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    private func advanceFooter(guide: PullRequestReviewGuide) -> some View {
        let hasNext = clampedPosition < guide.stops.count - 1
        let eyebrow = hasNext ? ForgeText.guideNextOf.format(GoatL10n.activeLocale, "\(clampedPosition + 2)", "\(guide.stops.count)") : ForgeText.guideEnd.string()
        let title = hasNext ? guide.stops[clampedPosition + 1].title : (canReview ? ForgeText.guideFinishReview.string() : ForgeText.guideFinishTour.string())
        return VStack(spacing: 0) {
            Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth).padding(.bottom, 16)
            Button { onAdvance?() } label: {
                HStack(spacing: 14) {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(eyebrow).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).goatTabularDigits()
                        Text(title).font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color).multilineTextAlignment(.leading)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    Image(systemName: hasNext ? "arrow.right" : "checkmark")
                        .font(.system(size: 18, weight: .semibold)).foregroundStyle(palette.primaryForeground.color)
                        .frame(width: 44, height: 44).background(palette.primary.color).clipShape(Circle())
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(hasNext ? ForgeText.guideNextStop.string() : (canReview ? ForgeText.guideFinishReview.string() : ForgeText.guideFinishTour.string()))
        }
        .padding(.top, 8)
    }
}

// MARK: - Guide Stop Pushed Screen

public struct PullRequestGuideStopScreenView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    public let params: GoatPullRequestGuideStopParams
    public let coordinator: PullRequestCoordinatorStore

    @State private var envelope: PullRequestReviewGuideEnvelope?; @State private var detail: PullRequestDetailRecord?
    @State private var diffFiles: [DiffFileDetail] = []; @State private var isLoadingDiff = false
    @State private var diffError: String?; @State private var errorMessage: String?

    public init(params: GoatPullRequestGuideStopParams, coordinator: PullRequestCoordinatorStore) {
        self.params = params; self.coordinator = coordinator
    }

    private var navTitle: String {
        let total = envelope?.guide.map { "\($0.stops.count)" } ?? "\u{2026}"
        return ForgeText.guideStopOf.format(GoatL10n.activeLocale, "\(params.position + 1)", total)
    }

    private var canReview: Bool {
        guard let detail else { return false }
        return !detail.capabilities.reviewPermissions.verdicts.isEmpty && detail.entry.headSha == params.guideHeadSha
    }

    public var body: some View {
        ScrollView {
            PullRequestGuideStopContentView(
                target: params.target, params: params, envelope: envelope, diffFiles: diffFiles,
                isLoadingDiff: isLoadingDiff, diffError: diffError, errorMessage: errorMessage,
                canReview: canReview, wordWrap: coordinator.preferences.codeWordBreak,
                onRefreshGuide: { await loadAll() }, onGenerateGuide: { await generateGuide() },
                onOpenExcerpt: { excerpt in
                    navigator?.navigate(.pullRequestFile(GoatPullRequestFileParams(
                        target: params.target, path: excerpt.path,
                        fileSelectionId: "guide:\(params.position):\(excerpt.path):\(excerpt.start)",
                        focus: GoatPullRequestDiffFocus(side: excerpt.side, start: excerpt.start, end: excerpt.end)
                    )))
                },
                onOpenFile: { path in navigator?.navigate(.pullRequestFile(GoatPullRequestFileParams(target: params.target, path: path))) },
                onAdvance: { advanceTour() }
            )
        }
        .background(palette.screen.color.ignoresSafeArea())
        .navigationTitle(navTitle)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Menu {
                    Button { coordinator.preferences.toggleCodeWordBreak() } label: {
                        Label(ForgeText.wordWrap.string(), systemImage: coordinator.preferences.codeWordBreak ? "checkmark" : "text.alignleft")
                    }
                } label: {
                    Image(systemName: "ellipsis").font(.system(size: GoatTokens.Layout.headerIconSize, weight: .semibold)).foregroundStyle(palette.icon.color).goatMinTouchTarget()
                }
                .accessibilityLabel(ForgeText.guideOptions.string())
            }
        }
        .task { await loadAll() }
    }

    private func loadAll() async {
        errorMessage = nil; diffError = nil
        do {
            async let guideTask = coordinator.client.loadPullRequestReviewGuide(target: params.target)
            async let detailTask = coordinator.client.loadPullRequestDetailV2(target: params.target)
            envelope = try await guideTask
            detail = try? await detailTask
        } catch {
            errorMessage = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: ForgeText.failedGuide.string())
            return
        }
        guard envelope?.enabled == true else { return }
        await loadNeededDiffPages()
    }

    private func loadNeededDiffPages() async {
        isLoadingDiff = true; defer { isLoadingDiff = false }
        var loaded: [DiffFileDetail] = []; var cursor: String?
        let wantedPaths: Set<String> = {
            guard let guide = envelope?.guide, guide.stops.indices.contains(params.position) else { return [] }
            return Set(guideStopPaths(guide.stops[params.position]))
        }()
        do {
            for _ in 0..<6 {
                let page = try await coordinator.client.loadPullRequestDiff(target: params.target, commit: nil, cursor: cursor)
                loaded.append(contentsOf: page.files); diffFiles = loaded
                if wantedPaths.isSubset(of: Set(loaded.map(\.summary.path))) || page.nextCursor == nil { break }
                cursor = page.nextCursor
            }
        } catch {
            diffError = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: ForgeText.guideExcerptsFailed.string())
        }
    }

    private func generateGuide() async {
        do { envelope = try await coordinator.client.generatePullRequestReviewGuide(target: params.target) }
        catch { errorMessage = ReviewAndDecisionsFormatting.actionErrorMessage(error, fallback: ForgeText.failedGenerateGuide.string()) }
    }

    private func advanceTour() {
        guard let guide = envelope?.guide else { return }
        if params.position < guide.stops.count - 1 {
            navigator?.navigate(.pullRequestGuideStop(GoatPullRequestGuideStopParams(
                target: params.target, position: params.position + 1, guideHeadSha: params.guideHeadSha, guideGeneratedAt: params.guideGeneratedAt
            )))
        } else if canReview {
            navigator?.navigate(.pullRequestReview(GoatPullRequestReviewParams(target: params.target, mode: .review)))
        } else {
            while navigator?.path.last?.name == .pullRequestGuideStop {
                navigator?.goBack()
            }
        }
    }
}
