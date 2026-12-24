import Foundation
import Observation
import SwiftUI

/// The `#` search of an existing thread, over New Task's data source: the project from `loadNewTaskContext`,
/// the lookup and rows from `NewTaskComposerTriggerLogic`.
@MainActor
@Observable
final class ComposerPullRequestSearch {
    typealias Resolve = @MainActor () async throws -> NewTaskProjectOption?
    typealias Load = @MainActor (NewTaskProjectOption, String, Bool) async throws -> [PullRequestListEntry]

    private(set) var entries: [PullRequestListEntry] = []
    private(set) var errorMessage: String?
    private(set) var isLoading = false
    private var projectID = ""
    @ObservationIgnored private var generation: UInt64 = 0
    @ObservationIgnored private let resolveProject: Resolve
    @ObservationIgnored private let loadEntries: Load
    @ObservationIgnored private let debounce: Duration

    init(resolveProject: @escaping Resolve, load: @escaping Load, debounce: Duration = .milliseconds(160)) {
        self.resolveProject = resolveProject
        self.loadEntries = load
        self.debounce = debounce
    }

    /// The newest query wins; an older answer arriving late is dropped.
    func load(query: String, refresh: Bool) async {
        generation &+= 1
        let current = generation
        errorMessage = nil
        isLoading = true
        defer { if current == generation { isLoading = false } }
        if !refresh { try? await Task.sleep(for: debounce) }
        guard current == generation, !Task.isCancelled else { return }
        do {
            guard let project = try await resolveProject(), project.isGitRepository, !project.isScratch else {
                guard current == generation else { return }
                entries = []
                errorMessage = NewTaskComposerTriggerLogic.pullRequestsUnavailable
                return
            }
            let found = try await loadEntries(project, query, refresh)
            guard current == generation, !Task.isCancelled else { return }
            projectID = project.id
            entries = found
        } catch {
            guard current == generation, !Task.isCancelled, !(error is CancellationError) else { return }
            entries = []
            errorMessage = error.localizedDescription
        }
    }

    func rows(for trigger: ComposerTrigger) -> [ComposerTriggerRow] {
        NewTaskComposerTriggerLogic.pullRequestRows(trigger: trigger, entries: entries, projectID: projectID)
    }

    static func project(in context: NewTaskContextSnapshot, projectID: String, environmentID: String) -> NewTaskProjectOption? {
        context.projects.first { $0.id == projectID && $0.environmentId == environmentID }
    }
}

/// Mounts the pull request rows above the capsule while a `#` trigger is active.
struct ComposerPullRequestMenu: View {
    @Bindable var viewModel: ThreadDetailViewModel
    let cursorUTF16: Int
    let onApply: (_ text: String, _ cursorUTF16: Int) -> Void
    @State private var search: ComposerPullRequestSearch
    @State private var dismissedStart: Int?
    @State private var retryNonce: UInt64 = 0
    @State private var handledRetryNonce: UInt64 = 0

    init(
        viewModel: ThreadDetailViewModel,
        cursorUTF16: Int,
        onApply: @escaping (_ text: String, _ cursorUTF16: Int) -> Void
    ) {
        self.viewModel = viewModel
        self.cursorUTF16 = cursorUTF16
        self.onApply = onApply
        let vm = viewModel
        _search = State(initialValue: ComposerPullRequestSearch(
            resolveProject: {
                guard case .loaded(let detail) = vm.loadState else { return nil }
                let context = try await vm.client.loadNewTaskContext()
                return ComposerPullRequestSearch.project(
                    in: context, projectID: detail.summary.projectID, environmentID: vm.resolvedComposerEnvironmentID
                )
            },
            load: { project, query, refresh in
                try await NewTaskComposerTriggerLogic.loadPullRequests(
                    client: vm.client, project: project, query: query, refresh: refresh
                )
            }
        ))
    }

    private var trigger: ComposerTrigger? {
        guard let found = detectComposerTrigger(text: viewModel.composerTriggerText, cursorUTF16: cursorUTF16),
              found.kind == .pullRequest else { return nil }
        return found
    }

    var body: some View {
        Group {
            if let trigger, trigger.rangeStart != dismissedStart {
                ComposerTriggerMenuView(
                    kind: .pullRequest,
                    rows: search.rows(for: trigger),
                    emptyMessage: search.errorMessage
                        ?? composerTriggerEmptyMessage(kind: .pullRequest, isLoading: search.isLoading, query: trigger.query),
                    errorMessage: search.errorMessage,
                    onSelect: { row in
                        let applied = applyComposerTriggerAction(row.action, trigger: trigger, text: viewModel.composerText)
                        onApply(applied.text, applied.cursorUTF16)
                    },
                    onDismiss: { dismissedStart = trigger.rangeStart },
                    onRetry: search.errorMessage != nil ? { retryNonce &+= 1 } : nil
                )
                .task(id: "\(viewModel.threadID)|\(trigger.query)|\(retryNonce)") {
                    let isRetry = retryNonce != handledRetryNonce
                    handledRetryNonce = retryNonce
                    await search.load(query: trigger.query, refresh: isRetry)
                }
            }
        }
        .onChange(of: trigger?.rangeStart) { _, start in
            if start != dismissedStart { dismissedStart = nil }
        }
    }
}
