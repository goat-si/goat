import SwiftUI

/// Registers all 13 React Native pull request routes (`PullRequests`, `ThreadPullRequests`,
/// `PullRequest`, `PullRequestGuideStop`, `PullRequestFile`, `PullRequestFiles`,
/// `PullRequestReviewers`, `PullRequestLabels`, `PullRequestFilterSearch`,
/// `PullRequestDiscussion`, `PullRequestInlineComment`, `PullRequestReview`, `PullRequestEdit`)
/// into `GoatDestinationRegistry` with one shared `PullRequestCoordinatorStore`.
@MainActor
public enum PullRequestsDestinations {
    /// Every RN pull request route name owned by lane S12.
    public static let allRouteNames: [GoatRouteName] = [
        .pullRequests,
        .threadPullRequests,
        .pullRequest,
        .pullRequestGuideStop,
        .pullRequestFile,
        .pullRequestFiles,
        .pullRequestReviewers,
        .pullRequestLabels,
        .pullRequestFilterSearch,
        .pullRequestDiscussion,
        .pullRequestInlineComment,
        .pullRequestReview,
        .pullRequestEdit,
    ]

    public static func register(
        into registry: GoatDestinationRegistry,
        workspace: WorkspaceViewModel,
        preferences: PullRequestPreferencesStore = PullRequestPreferencesStore(settingsPreferences: .app),
        routingDefaults: UserDefaults = .standard
    ) {
        let routingStore = DevicePullRequestRoutingStore(
            defaults: routingDefaults,
            loadedMachines: { [weak workspace] in workspace?.snapshot?.machines }
        )
        let coordinator = PullRequestCoordinatorStore(
            client: workspace.client,
            routingStore: routingStore,
            preferences: preferences
        )
        register(into: registry, coordinator: coordinator)
    }

    public static func register(
        into registry: GoatDestinationRegistry,
        coordinator: PullRequestCoordinatorStore
    ) {
        registry.register(.pullRequests) { _ in
            PullRequestsRouteHolderView(coordinator: coordinator)
        }

        registry.registerPartial(.threadPullRequests) { route in
            guard case .threadPullRequests(let ref) = route else { return nil }
            return AnyView(ThreadPullRequestsSheetView(thread: ref, client: coordinator.underlyingClient))
        }

        registry.registerPartial(.pullRequest) { route in
            guard case .pullRequest(let environmentId, let projectId, let repository, let number, let host, let threadId, let navigationUrl) = route else {
                return nil
            }
            let target = GoatPullRequestTarget(
                environmentId: environmentId,
                projectId: projectId,
                repository: repository,
                number: number,
                host: host,
                threadId: threadId,
                navigationUrl: navigationUrl
            )
            return AnyView(PullRequestDetailView(target: target, coordinator: coordinator))
        }

        registry.registerPartial(.pullRequestGuideStop) { route in
            guard case .pullRequestGuideStop(let params) = route else { return nil }
            return AnyView(PullRequestGuideStopScreenView(params: params, coordinator: coordinator))
        }

        registry.registerPartial(.pullRequestFile) { route in
            guard case .pullRequestFile(let params) = route else { return nil }
            return AnyView(PullRequestFileScreenView(params: params, coordinator: coordinator))
        }

        registry.registerPartial(.pullRequestFiles) { route in
            guard case .pullRequestFiles(let params) = route else { return nil }
            return AnyView(PullRequestFilesSheetView(params: params, coordinator: coordinator))
        }

        registry.registerPartial(.pullRequestReviewers) { route in
            guard case .pullRequestReviewers(let target) = route else { return nil }
            return AnyView(PullRequestReviewersView(target: target, coordinator: coordinator))
        }

        registry.registerPartial(.pullRequestLabels) { route in
            guard case .pullRequestLabels(let target) = route else { return nil }
            return AnyView(PullRequestLabelsView(target: target, coordinator: coordinator))
        }

        registry.registerPartial(.pullRequestFilterSearch) { route in
            guard case .pullRequestFilterSearch(let params) = route else { return nil }
            return AnyView(PullRequestFilterSearchView(params: params, coordinator: coordinator))
        }

        registry.registerPartial(.pullRequestDiscussion) { route in
            guard case .pullRequestDiscussion(let params) = route else { return nil }
            return AnyView(PullRequestDiscussionRouteScreenView(params: params, coordinator: coordinator))
        }

        registry.registerPartial(.pullRequestInlineComment) { route in
            guard case .pullRequestInlineComment(let params) = route else { return nil }
            return AnyView(PullRequestInlineCommentRouteScreenView(params: params, coordinator: coordinator))
        }

        registry.registerPartial(.pullRequestReview) { route in
            guard case .pullRequestReview(let params) = route else { return nil }
            return AnyView(PullRequestReviewRouteScreenView(params: params, coordinator: coordinator))
        }

        registry.registerPartial(.pullRequestEdit) { route in
            guard case .pullRequestEdit(let params) = route else { return nil }
            return AnyView(PullRequestEditView(params: params, coordinator: coordinator))
        }
    }
}

/// Retains one `PullRequestsViewModel` across SwiftUI re-renders of the pushed `PullRequests` route.
private struct PullRequestsRouteHolderView: View {
    @State private var viewModel: PullRequestsViewModel

    init(coordinator: PullRequestCoordinatorStore) {
        _viewModel = State(initialValue: PullRequestsViewModel(coordinator: coordinator))
    }

    var body: some View {
        PullRequestsView(viewModel: viewModel)
    }
}

/// Parses a GitHub, GitLab, or Forgejo/Gitea pull/merge request URL into a `.pullRequest(...)` route
/// (RN `useOpenPullRequest.ts`, `pullRequestNavigation.ts`) so Thread Chrome and Threads lanes can open
/// PR links in one line when `navigator.canOpen(.pullRequest)` is true.
public enum PullRequestLinkParser {
    public static func route(
        fromURL rawURL: String,
        environmentId: String,
        projectId: String,
        threadId: String? = nil
    ) -> GoatRoute? {
        guard let url = URL(string: rawURL.trimmingCharacters(in: .whitespacesAndNewlines)),
              let host = url.host, !host.isEmpty else {
            return nil
        }
        let segments = url.pathComponents.filter { $0 != "/" && !$0.isEmpty }
        // GitHub / Forgejo: /<owner>/<repo>/pull/<number> or /pulls/<number>
        if segments.count >= 4,
           (segments[2] == "pull" || segments[2] == "pulls"),
           let number = Int(segments[3]), number > 0 {
            let repo = "\(segments[0])/\(segments[1])"
            return .pullRequest(
                environmentId: environmentId,
                projectId: projectId,
                repository: repo,
                number: number,
                host: host,
                threadId: threadId,
                navigationUrl: rawURL
            )
        }
        // GitLab: /<group...>/<repo>/-/merge_requests/<number>
        if let dashIdx = segments.firstIndex(of: "-"),
           dashIdx >= 2,
           segments.count > dashIdx + 2,
           segments[dashIdx + 1] == "merge_requests",
           let number = Int(segments[dashIdx + 2]), number > 0 {
            let repo = segments[0..<dashIdx].joined(separator: "/")
            return .pullRequest(
                environmentId: environmentId,
                projectId: projectId,
                repository: repo,
                number: number,
                host: host,
                threadId: threadId,
                navigationUrl: rawURL
            )
        }
        return nil
    }
}
