import SwiftUI

/// A page to start a session. With a session, the new one goes on from its branch.
private struct CloudStartRoute: Hashable {
    var sessionID: String?
}

/// The cloud sessions of one machine, and one session with its steps.
struct CloudAgentsSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable var model: CloudAgentsModel
    @State private var path = NavigationPath()

    var body: some View {
        NavigationStack(path: $path) {
            content
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(palette.sheet.color.ignoresSafeArea())
                .safeAreaInset(edge: .bottom, spacing: 0) {
                    if model.loadState == .loaded { newSession }
                }
                .navigationTitle(CloudAgentsText.title())
                #if os(iOS)
                .navigationBarTitleDisplayMode(.inline)
                #endif
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button(CloudAgentsText.close()) { dismiss() }
                    }
                    #if os(iOS)
                    ToolbarItem(placement: .principal) {
                        Text(CloudAgentsText.title())
                            .font(.headline)
                            .foregroundStyle(palette.foreground.color)
                            .accessibilityAddTraits(.isHeader)
                    }
                    #endif
                    ToolbarItem(placement: .primaryAction) {
                        Button { Task { await model.load() } } label: { Image(systemName: "arrow.clockwise") }
                            .accessibilityLabel(CloudAgentsText.refresh())
                            .disabled(model.loadState == .loading)
                    }
                }
                .navigationDestination(for: String.self) { id in
                    CloudAgentSessionPage(model: model, sessionID: id) { path.append(CloudStartRoute(sessionID: id)) }
                }
                .navigationDestination(for: CloudStartRoute.self) { route in
                    CloudStartPage(model: model.startPage(handoffFrom: route.sessionID)) { session in
                        model.add(session, handoffFrom: route.sessionID)
                        path = NavigationPath([session.id])
                        Task { await model.load() }
                    }
                }
                .task { if model.loadState == .idle { await model.load() } }
        }
        .modifier(CloudAgentsPrompt(model: model))
    }

    private var newSession: some View {
        GoatPrimaryButton(CloudStartText.newSession(), systemImage: "plus", isFullWidth: true) { path.append(CloudStartRoute()) }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.vertical, 10)
            .background(palette.sheet.color.ignoresSafeArea())
            .accessibilityIdentifier("cloud-new-session")
    }

    @ViewBuilder
    private var content: some View {
        switch model.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: CloudAgentsText.loading(), rowCount: 4)
        case .failed(let message):
            GoatErrorStateView(title: CloudAgentsText.loadFailed(), message: message, onRetry: { Task { await model.load() } })
        case .loaded where model.sessions.isEmpty:
            GoatEmptyStateView(symbolName: "cloud", title: CloudAgentsText.emptyTitle(), subtitle: CloudAgentsText.emptyBody())
        case .loaded:
            list
        }
    }

    private var list: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 10) {
                if let summary = CloudAgentsText.summary(needsYou: model.needsYou, working: model.working) {
                    Text(summary)
                        .font(.title3.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .padding(.bottom, 4)
                        .accessibilityAddTraits(.isHeader)
                }
                CloudAgentsNotice(text: model.notice)
                ForEach(model.sessions) { session in
                    NavigationLink(value: session.id) { row(session) }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("cloud-session-\(session.id)")
                }
                if model.nextCursor != nil {
                    GoatSecondaryButton(CloudAgentsText.more(), isFullWidth: true) { Task { await model.loadMore() } }
                }
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
        }
    }

    private func row(_ session: CloudAgentSession) -> some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 4) {
                Text(session.title ?? CloudAgentsText.untitled())
                    .font(.body.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(2)
                CloudAgentBadge(badge: session.badge)
                if let repository = session.repository {
                    Text(repository)
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Image(systemName: "chevron.right")
                .font(.footnote.weight(.semibold))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
        }
        .padding(14)
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

/// Only a session that waits for the person has a color. A failure is ink, as for threads.
private struct CloudAgentBadge: View {
    @Environment(\.goatPalette) private var palette
    let badge: CloudAgentSession.Badge

    var body: some View {
        let needsYou = badge.tone == "needs_you"
        let isLoud = needsYou || badge.tone == "failed"
        HStack(spacing: 6) {
            if needsYou {
                Circle().fill(palette.focus.color).frame(width: 7, height: 7).accessibilityHidden(true)
            }
            Text(CloudAgentsText.badge(badge.key))
                .font(.subheadline.weight(isLoud ? .medium : .regular))
                .foregroundStyle((isLoud ? palette.foreground : palette.foregroundMuted).color)
        }
    }
}

private struct CloudAgentsNotice: View {
    @Environment(\.goatPalette) private var palette
    let text: String?

    var body: some View {
        if let text {
            Text(text)
                .font(.footnote)
                .foregroundStyle(palette.danger.color)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("cloud-agents-notice")
        }
    }
}

struct CloudAgentSessionPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.openURL) private var openURL
    let model: CloudAgentsModel
    let sessionID: String
    var onHandOff: (() -> Void)?

    var body: some View {
        ScrollView {
            if let session = model.session(sessionID) {
                VStack(alignment: .leading, spacing: 18) {
                    header(session)
                    CloudAgentsNotice(text: model.notice)
                    if let notice = session.notice.flatMap(CloudAgentsText.notice) {
                        Text(notice)
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    pages(session)
                    steps(session)
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .background(palette.sheet.color.ignoresSafeArea())
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button { Task { await model.refresh(sessionID) } } label: { Image(systemName: "arrow.clockwise") }
                    .accessibilityLabel(CloudAgentsText.refresh())
                    .disabled(model.busySessionID != nil)
            }
        }
    }

    private func header(_ session: CloudAgentSession) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(session.title ?? CloudAgentsText.untitled())
                .font(.title2.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .accessibilityAddTraits(.isHeader)
            CloudAgentBadge(badge: session.badge)
            if let message = session.message {
                Text(message)
                    .font(.body)
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
            }
            let place = [session.repository, session.branch].compactMap { $0 }.joined(separator: " · ")
            let cost = CloudAgentsText.cost(spent: session.spentCents, limit: session.maxCostCents)
            ForEach(Array([place, session.accountName ?? "", cost ?? ""].enumerated()).filter { !$0.element.isEmpty }, id: \.offset) { _, line in
                Text(line)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
    }

    @ViewBuilder
    private func pages(_ session: CloudAgentSession) -> some View {
        let links = [(CloudAgentsText.openPullRequest(), session.pullRequestUrl), (CloudAgentsText.openPage(), session.url)]
            .compactMap { title, address in address.flatMap(URL.init(string:)).map { (title: title, url: $0) } }
        if !links.isEmpty {
            VStack(spacing: 10) {
                ForEach(links, id: \.title) { link in
                    GoatSecondaryButton(link.title, isFullWidth: true) { openURL(link.url) }
                }
            }
        }
    }

    private func steps(_ session: CloudAgentSession) -> some View {
        VStack(spacing: 10) {
            if session.repository != nil, let onHandOff {
                GoatSecondaryButton(CloudStartText.handOff(), isFullWidth: true, action: onHandOff)
                    .accessibilityIdentifier("cloud-hand-off")
            }
            ForEach(session.offered) { action in
                if let title = CloudAgentsText.action(action.action) {
                    GoatSecondaryButton(title, isDestructive: action.confirm == "ends_session", isFullWidth: true) {
                        Task { await model.choose(action, for: session) }
                    }
                    .disabled(model.busySessionID != nil)
                    .accessibilityIdentifier("cloud-step-\(action.action)")
                }
            }
        }
    }
}

/// Asks before a step that costs money or ends a session.
private struct CloudAgentsPrompt: ViewModifier {
    @Bindable var model: CloudAgentsModel

    func body(content: Content) -> some View {
        content.alert(
            model.prompt.flatMap { CloudAgentsText.action($0.action.action) } ?? "",
            isPresented: Binding(get: { model.prompt != nil }, set: { if !$0 { model.prompt = nil } }),
            presenting: model.prompt
        ) { prompt in
            if prompt.action.action == "raise_budget" {
                TextField(CloudAgentsText.newLimit(), text: $model.newLimit)
                    #if os(iOS)
                    .keyboardType(.decimalPad)
                    #endif
            }
            Button(CloudAgentsText.cancel(), role: .cancel) { model.prompt = nil }
            Button(
                CloudAgentsText.action(prompt.action.action) ?? "",
                role: prompt.action.confirm == "ends_session" ? .destructive : nil
            ) { Task { await model.agree(to: prompt) } }
        } message: { prompt in
            Text(CloudAgentsText.confirm(prompt.action.confirm))
        }
    }
}
