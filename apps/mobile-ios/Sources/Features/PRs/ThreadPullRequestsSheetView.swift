import SwiftUI

/// Non-ScrollView content body for `ThreadPullRequestsSheetView` so `ImageRenderer` snapshot tests
/// can render linked PR chains and empty state cleanly in Light and Dark modes.
public struct ThreadPullRequestsContentView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.openURL) private var openURL

    public let links: [ThreadLinkedPullRequestRecord]
    public let isLoading: Bool
    public let onSelectLink: (ThreadLinkedPullRequestRecord) -> Void
    public let onToggleWatch: (ThreadLinkedPullRequestRecord) -> Void
    public let onUnlink: (ThreadLinkedPullRequestRecord) -> Void

    public init(
        links: [ThreadLinkedPullRequestRecord],
        isLoading: Bool = false,
        onSelectLink: @escaping (ThreadLinkedPullRequestRecord) -> Void = { _ in },
        onToggleWatch: @escaping (ThreadLinkedPullRequestRecord) -> Void = { _ in },
        onUnlink: @escaping (ThreadLinkedPullRequestRecord) -> Void = { _ in }
    ) {
        self.links = links
        self.isLoading = isLoading
        self.onSelectLink = onSelectLink
        self.onToggleWatch = onToggleWatch
        self.onUnlink = onUnlink
    }

    private var openCount: Int {
        links.filter(\.isOpenOrPending).count
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if isLoading && links.isEmpty {
                HStack {
                    Spacer()
                    ProgressView()
                        .tint(palette.primary.color)
                    Spacer()
                }
                .padding(.vertical, 36)
            } else if links.isEmpty {
                Text("No linked pull requests.")
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity)
                    .padding(.top, 24)
                    .padding(.bottom, 32)
            } else {
                Text("\(openCount) open · \(links.count) linked")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                    .padding(.top, 8)
                    .padding(.bottom, 6)

                let uniqueLinks = Self.deduplicatedLinks(links)
                let firstLinkID = uniqueLinks.first?.id
                let lastLinkID = uniqueLinks.last?.id
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(uniqueLinks) { link in
                        let isFirst = link.id == firstLinkID
                        let isLast = link.id == lastLinkID
                        ThreadLinkedPullRequestRowView(
                            link: link,
                            showSeparator: !isLast,
                            onSelect: { onSelectLink(link) },
                            onCopyLink: { PullRequestClipboardHelper.copy(link.url) },
                            onOpenInBrowser: {
                                if let url = URL(string: link.url) {
                                    openURL(url)
                                }
                            },
                            onToggleWatch: { onToggleWatch(link) },
                            onUnlink: { onUnlink(link) }
                        )
                        .background(
                            palette.card.color,
                            in: UnevenRoundedRectangle(
                                topLeadingRadius: isFirst ? 24 : 0,
                                bottomLeadingRadius: isLast ? 24 : 0,
                                bottomTrailingRadius: isLast ? 24 : 0,
                                topTrailingRadius: isFirst ? 24 : 0,
                                style: .continuous
                            )
                        )
                    }
                }
                .padding(.horizontal, 8)
                .padding(.bottom, 18)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.sheet.color)
    }

    private static func deduplicatedLinks(_ links: [ThreadLinkedPullRequestRecord]) -> [ThreadLinkedPullRequestRecord] {
        var seen = Set<String>()
        return links.filter { seen.insert($0.id).inserted }
    }
}

/// RN `LinkedPullRequestRow` (`LinkedPullRequestList.tsx:56-178`).
public struct ThreadLinkedPullRequestRowView: View {
    @Environment(\.goatPalette) private var palette
    public let link: ThreadLinkedPullRequestRecord
    public let showSeparator: Bool
    public let onSelect: () -> Void
    public let onCopyLink: () -> Void
    public let onOpenInBrowser: () -> Void
    public let onToggleWatch: () -> Void
    public let onUnlink: () -> Void

    public init(
        link: ThreadLinkedPullRequestRecord,
        showSeparator: Bool,
        onSelect: @escaping () -> Void,
        onCopyLink: @escaping () -> Void,
        onOpenInBrowser: @escaping () -> Void,
        onToggleWatch: @escaping () -> Void,
        onUnlink: @escaping () -> Void
    ) {
        self.link = link
        self.showSeparator = showSeparator
        self.onSelect = onSelect
        self.onCopyLink = onCopyLink
        self.onOpenInBrowser = onOpenInBrowser
        self.onToggleWatch = onToggleWatch
        self.onUnlink = onUnlink
    }

    private var leadingIndent: CGFloat {
        16 + CGFloat(min(max(link.depth, 0), 3)) * 16
    }

    private var checksIndicator: PullRequestIndicatorIcon? {
        guard link.isOpenOrPending else { return nil }
        return PullRequestIndicatorResolver.checksIndicator(for: link.checksState)
    }

    private var reviewIndicator: PullRequestIndicatorIcon? {
        guard link.isOpenOrPending else { return nil }
        return PullRequestIndicatorResolver.reviewIndicator(
            decision: link.reviewDecision,
            viewerReviewRequested: false
        )
    }

    private var showsWatchingIndicator: Bool {
        link.isOpenOrPending && link.isWatching
    }

    private var canShowWatchAction: Bool {
        link.canWatch && (link.isWatching || link.isOpenOrPending)
    }

    public var body: some View {
        Button(action: onSelect) {
            HStack(alignment: .top, spacing: 12) {
                PullRequestStatusGlyphView(
                    state: link.state,
                    isDraft: link.isDraft,
                    mergeability: link.mergeability,
                    size: 16
                )
                .padding(.top, 2)

                VStack(alignment: .leading, spacing: 4) {
                    metaRow
                    Text(link.title ?? "Waiting for host state")
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                        .multilineTextAlignment(.leading)
                        .lineLimit(2)
                        .truncationMode(.tail)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.leading, leadingIndent)
            .padding(.trailing, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .overlay(alignment: .leading) {
            if link.depth > 0 {
                Rectangle()
                    .fill(palette.border.color)
                    .frame(width: 1)
                    .padding(.leading, leadingIndent - 8)
            }
        }
        .overlay(alignment: .bottom) {
            if showSeparator {
                Rectangle()
                    .fill(palette.hairlineColor)
                    .frame(height: GoatTokens.Layout.hairlineWidth)
                    .padding(.leading, leadingIndent + 32)
            }
        }
        .contextMenu {
            Section(PullRequestNumberFormatting.targetSubtitle(number: link.number, repository: link.repository)) {
                Button(action: onCopyLink) {
                    Label("Copy link", systemImage: "link")
                }

                Button(action: onOpenInBrowser) {
                    Label("Open in browser", systemImage: "safari")
                }

                if canShowWatchAction {
                    Button(action: onToggleWatch) {
                        Label(
                            link.isWatching ? "Stop watching" : "Watch for changes",
                            systemImage: link.isWatching ? "eye.slash" : "eye"
                        )
                    }
                }

                if link.canEdit {
                    Button(role: .destructive, action: onUnlink) {
                        Label(
                            link.source == "stack" ? "Dismiss from thread" : "Unlink from thread",
                            systemImage: "xmark"
                        )
                    }
                }
            }
        }
        .accessibilityLabel(accessibilitySummary)
        .accessibilityHint("Touch and hold for actions.")
    }

    private var metaRow: some View {
        HStack(spacing: 6) {
            if let author = link.author {
                PullRequestAvatarView(login: author.login, avatarUrl: author.avatarUrl, size: 16)
            }

            HStack(spacing: 4) {
                Text(link.repository)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(PullRequestNumberFormatting.numberTag(link.number))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.iconMuted.color)
                    .goatTabularDigits()
                    .lineLimit(1)
            }
            .layoutPriority(1)

            Spacer(minLength: 4)

            if let stack = link.stack {
                HStack(spacing: 3) {
                    Image(systemName: "square.3.layers.3d")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text("\(stack.total)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
            }

            if showsWatchingIndicator {
                Image(systemName: "eye")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.foregroundMuted.color)
            }

            if let checks = checksIndicator {
                Image(systemName: checks.symbolName)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(checks.color(in: palette))
            }

            if let review = reviewIndicator {
                Image(systemName: review.symbolName)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(review.color(in: palette))
            }

            if link.additions > 0 || link.deletions > 0 {
                PullRequestDiffStatsView(
                    additions: link.additions,
                    deletions: link.deletions,
                    compact: true
                )
            }

            if let updatedAtMs = link.updatedAtMs, updatedAtMs > 0 {
                Text(PullRequestTimeFormatting.relativeLabel(fromMs: updatedAtMs))
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.iconMuted.color)
                    .goatTabularDigits()
                    .lineLimit(1)
            }
        }
    }

    private var accessibilitySummary: String {
        var parts = [
            "Pull request \(link.number)",
            link.title ?? "waiting for host state",
            link.repository,
        ]
        if let state = link.state {
            parts.append(link.isDraft ? "Draft" : state.rawValue)
        }
        if showsWatchingIndicator {
            parts.append("watching")
        }
        if let checks = checksIndicator {
            parts.append(checks.accessibilityLabel)
        }
        if let review = reviewIndicator {
            parts.append(review.accessibilityLabel)
        }
        return parts.joined(separator: ", ")
    }
}

/// RN `ThreadPullRequestsSheet.tsx` for `.threadPullRequests`.
public struct ThreadPullRequestsSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    public let thread: GoatThreadRef
    public let client: any GoatCoreClientProtocol
    public let onDismiss: (() -> Void)?

    @State private var links: [ThreadLinkedPullRequestRecord]
    @State private var isLoading: Bool = false
    @State private var isLinkPromptPresented: Bool = false
    @State private var linkInputText: String = ""
    @State private var activeAlert: PullRequestListAlert?
    @State private var hasLoadedOnce: Bool

    public init(
        thread: GoatThreadRef,
        client: any GoatCoreClientProtocol,
        initialLinks: [ThreadLinkedPullRequestRecord]? = nil,
        onDismiss: (() -> Void)? = nil
    ) {
        self.thread = thread
        self.client = client
        self.onDismiss = onDismiss
        self._links = State(initialValue: initialLinks ?? [])
        self._hasLoadedOnce = State(initialValue: initialLinks != nil)
    }

    public init(
        thread: GoatThreadRef,
        coordinator: PullRequestCoordinatorStore,
        initialLinks: [ThreadLinkedPullRequestRecord]? = nil,
        onDismiss: (() -> Void)? = nil
    ) {
        self.init(
            thread: thread,
            client: coordinator.underlyingClient,
            initialLinks: initialLinks,
            onDismiss: onDismiss
        )
    }

    private var canLink: Bool {
        links.first?.canLink ?? true
    }

    public var body: some View {
        ScrollView {
            ThreadPullRequestsContentView(
                links: links,
                isLoading: isLoading,
                onSelectLink: handleOpenLink,
                onToggleWatch: { link in Task { await toggleWatch(link) } },
                onUnlink: { link in Task { await unlink(link) } }
            )
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle("Linked pull requests")
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button {
                    closeSheet()
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                }
                .accessibilityLabel("Close linked pull requests")
            }

            if canLink {
                ToolbarItem(placement: .primaryAction) {
                    Button {
                        linkInputText = ""
                        isLinkPromptPresented = true
                    } label: {
                        Image(systemName: "plus")
                            .font(.system(size: 16, weight: .medium))
                            .foregroundStyle(palette.icon.color)
                    }
                    .accessibilityLabel("Link pull request")
                }
            }
        }
        .task(id: thread) {
            if !hasLoadedOnce {
                await reloadLinks()
            }
        }
        .alert("Link pull request", isPresented: $isLinkPromptPresented) {
            TextField("Pull request URL or #42", text: $linkInputText)
                #if os(iOS)
                .textInputAutocapitalization(.never)
                #endif
                .autocorrectionDisabled(true)
            Button("Cancel", role: .cancel) {}
            Button("Link") {
                let candidate = linkInputText.trimmingCharacters(in: .whitespacesAndNewlines)
                Task { await linkPullRequest(input: candidate) }
            }
        } message: {
            Text("Paste a pull request URL, or enter 123 / #123 for this thread's repository.")
        }
        .alert(
            activeAlert?.title ?? "",
            isPresented: Binding(
                get: { activeAlert != nil },
                set: { if !$0 { activeAlert = nil } }
            )
        ) {
            Button("OK", role: .cancel) { activeAlert = nil }
        } message: {
            Text(activeAlert?.message ?? "")
        }
    }

    private func reloadLinks() async {
        isLoading = true
        defer { isLoading = false }
        do {
            links = try await client.loadThreadLinkedPullRequests(thread: thread)
            hasLoadedOnce = true
        } catch is CancellationError {
            return
        } catch {
            activeAlert = PullRequestListAlert(
                title: "Couldn't load linked pull requests",
                message: error.localizedDescription
            )
        }
    }

    private func linkPullRequest(input: String) async {
        guard !input.isEmpty else {
            activeAlert = PullRequestListAlert(
                title: "Couldn't link this pull request",
                message: "Use a pull request URL, 123, or #123."
            )
            return
        }
        do {
            links = try await client.linkThreadPullRequest(thread: thread, input: input)
        } catch {
            activeAlert = PullRequestListAlert(
                title: "Couldn't link this pull request",
                message: error.localizedDescription
            )
        }
    }

    private func toggleWatch(_ link: ThreadLinkedPullRequestRecord) async {
        do {
            links = try await client.setThreadPullRequestWatch(
                thread: thread,
                pullRequestURL: link.url,
                watching: !link.isWatching
            )
        } catch {
            activeAlert = PullRequestListAlert(
                title: "Couldn't change watching",
                message: error.localizedDescription
            )
        }
    }

    private func unlink(_ link: ThreadLinkedPullRequestRecord) async {
        do {
            links = try await client.unlinkThreadPullRequest(
                thread: thread,
                pullRequestURL: link.url
            )
        } catch {
            activeAlert = PullRequestListAlert(
                title: "Couldn't unlink this pull request",
                message: error.localizedDescription
            )
        }
    }

    private func handleOpenLink(_ link: ThreadLinkedPullRequestRecord) {
        let route = GoatRoute.pullRequest(
            environmentId: link.environmentId,
            projectId: link.projectId,
            repository: link.repository,
            number: link.number,
            host: link.host,
            threadId: thread.threadId,
            navigationUrl: link.url
        )
        if let navigator {
            navigator.dismissPresentation()
            navigator.navigate(route)
        } else {
            dismiss()
        }
    }

    private func closeSheet() {
        if let onDismiss {
            onDismiss()
        } else if let navigator {
            navigator.goBack()
        } else {
            dismiss()
        }
    }
}
