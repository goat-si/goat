import Foundation

extension PreviewGoatCoreClient {
    /// The demo launch lets a header Git action run for a few seconds so its running toast can be seen; tests and
    /// previews run without the launch argument and return at once.
    func previewGitActionPause(arguments: [String] = ProcessInfo.processInfo.arguments) async throws {
        try checkForcedError()
        #if DEBUG
        if arguments.contains("-goat-preview-demo") { // GoatPreviewDemoLaunch.argument; Protocols stays free of App types
            try await Task.sleep(for: .seconds(3))
        }
        #endif
    }

    /// The host's toast titles for a stacked action (RN `client-runtime/src/goat2/gitMethods.ts:197-209`).
    static func previewGitToastTitle(_ action: ThreadGitStackedAction, hadPullRequest: Bool) -> String {
        switch action {
        case .createPR, .commitPushPR: return hadPullRequest ? "Pull request updated" : "Pull request created"
        case .push, .commitPush: return "Changes pushed"
        case .commit: return "Changes committed"
        }
    }

    /// The host reports only the pull request the action created or updated (RN `gitMethods.ts:197-199,235-239`),
    /// so a commit or push on a branch that already has one offers no Open PR.
    static func previewGitResultPRURL(_ action: ThreadGitStackedAction, pr: ThreadGitPullRequestInfo?) -> String? {
        switch action {
        case .createPR, .commitPushPR: return pr?.url
        case .commit, .commitPush, .push: return nil
        }
    }
}
