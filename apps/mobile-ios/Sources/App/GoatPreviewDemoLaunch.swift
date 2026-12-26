import Foundation

#if DEBUG
/// DEBUG-only launch argument that boots the app on the repository's preview client and fixtures
/// (`PreviewGoatCoreClient` with the build's own identity). Used for simulator contact sheets and design audits.
///
/// The whole type is compiled only in DEBUG, so a Release build cannot reference it or carry the argument.
/// `PreviewDemoLaunchReleaseGuardTests` keeps every reference inside `#if DEBUG`.
public enum GoatPreviewDemoLaunch {
    public static let argument = "-goat-preview-demo"

    public static func isRequested(arguments: [String] = ProcessInfo.processInfo.arguments) -> Bool {
        arguments.contains(argument)
    }

    /// Boots like a phone without a computer, for walking through the first launch and Demo Mode without the Rust core.
    public static let unpairedArgument = "-goat-preview-unpaired"

    public static func isUnpairedRequested(arguments: [String] = ProcessInfo.processInfo.arguments) -> Bool {
        arguments.contains(unpairedArgument)
    }

    public static func unpairedClient() -> any GoatCoreClientProtocol {
        PreviewGoatCoreClient(
            snapshot: WorkspaceSnapshot(
                accountInitials: "G", activeMachine: nil, machines: [], bots: [], threads: [], inboxItems: [], librarySections: []
            ),
            page2Threads: [], messagesByThreadID: [:]
        )
    }

    /// The running build's identity (P14A-02): the demo swaps the client for the preview one and keeps the bundle id,
    /// Pen channel and URL scheme of the build, so Settings > About and pairing describe the app that runs.
    public static func identity(
        infoDictionary: [String: Any]? = Bundle.main.infoDictionary,
        bundleIdentifier: String? = Bundle.main.bundleIdentifier
    ) -> GoatAppIdentity {
        GoatAppIdentity.from(infoDictionary: infoDictionary, bundleIdentifier: bundleIdentifier)
    }
}
#endif
