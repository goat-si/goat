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
            return AnyView(PullRequestGuideStopScreenView(params: params, coordinator: coordinator).opensForgeLinks(from: params.target, coordinator: coordinator))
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
            return AnyView(PullRequestDiscussionRouteScreenView(params: params, coordinator: coordinator).opensForgeLinks(from: params.target, coordinator: coordinator))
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

/// Parses a GitHub, GitLab, Forgejo/Gitea, or Bitbucket pull/merge request URL into a `.pullRequest(...)` route
/// (RN `useOpenPullRequest.ts`, `pullRequestNavigation.ts`) so Thread Chrome and Threads lanes can open
/// PR links in one line when `navigator.canOpen(.pullRequest)` is true.
public enum PullRequestLinkParser {
    public static func route(
        fromURL rawURL: String,
        environmentId: String,
        projectId: String,
        threadId: String? = nil
    ) -> GoatRoute? {
        guard let link = ForgeLink(rawURL), link.kind == .pullRequest else { return nil }
        return .pullRequest(
            environmentId: environmentId,
            projectId: projectId,
            repository: link.repository,
            number: link.number,
            host: link.host,
            threadId: threadId,
            navigationUrl: rawURL
        )
    }
}

extension GoatAppDestinations {
    /// One issue as its own page. The computer reads it through the project's folder, so a project it no longer has draws
    /// nothing and its link opens in the browser.
    static func registerIssueDetail(into registry: GoatDestinationRegistry, workspace: WorkspaceViewModel) {
        registry.registerPartial(.issueDetail) { [weak workspace] route in
            guard case .issueDetail(let environmentID, let projectID, let host, let repository, let number, let link, let threadID) = route,
                  let client = workspace?.client as? any ForgeIssuesClientProtocol,
                  let project = client.availableIssueProjects().first(where: { $0.environmentId == environmentID && $0.projectId == projectID })
            else { return nil }
            return AnyView(ForgeIssueDetailView(
                environmentID: environmentID, cwd: project.workspaceRoot,
                issueRef: ForgeIssueRef(host: host, repository: repository, number: number), threadID: threadID, client: client,
                onOpenPullRequest: { [weak workspace] in _ = workspace?.navigator.navigate($0) },
                onOpenIssue: { [weak workspace] issue, folder in
                    workspace?.navigator.openIssue(
                        issue, environmentID: environmentID, workspaceRoot: folder, threadID: threadID, projects: client.availableIssueProjects()
                    ) ?? false
                },
                webURL: link.flatMap(ThreadGitPullRequestRouting.allowedExternalWebURL)
            ))
        }
    }
}
