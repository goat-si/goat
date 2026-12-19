import Foundation

extension PreviewGoatCoreClient {
    /// Emits phase-progress events while running a stacked preview Git action (`P11O-02`).
    public func runThreadGitAction(
        thread: GoatThreadRef,
        input: ThreadGitActionRequest,
        onProgress: (@MainActor @Sendable (ThreadGitActionProgressEvent) -> Void)?
    ) async throws -> ThreadGitActionOutcome {
        if let onProgress {
            await emitPreviewProgress(for: input.action, onProgress: onProgress)
        }
        return try await runThreadGitAction(thread: thread, input: input)
    }

    @MainActor
    private func emitPreviewProgress(
        for action: ThreadGitStackedAction,
        onProgress: @MainActor @Sendable (ThreadGitActionProgressEvent) -> Void
    ) {
        switch action {
        case .commit:
            onProgress(.phaseStarted(label: "Committing changes"))
        case .push:
            onProgress(.phaseStarted(label: "Pushing changes"))
        case .createPR:
            onProgress(.phaseStarted(label: "Creating pull request"))
        case .commitPush:
            onProgress(.phaseStarted(label: "Committing changes"))
            onProgress(.phaseStarted(label: "Pushing changes"))
        case .commitPushPR:
            onProgress(.phaseStarted(label: "Committing changes"))
            onProgress(.phaseStarted(label: "Pushing changes"))
            onProgress(.phaseStarted(label: "Creating pull request"))
        }
    }
}
