import Foundation

#if DEBUG
/// DEBUG-only launch argument that boots the app on the repository's preview client and fixtures
/// (`PreviewGoatCoreClient` + `GoatAppIdentity.preview`, the same wiring as the `#Preview` in
/// `GoatAppRootView`). Used for simulator contact sheets and design audits.
///
/// The whole type is compiled only in DEBUG, so a Release build cannot reference it or carry the argument.
/// `PreviewDemoLaunchReleaseGuardTests` keeps every reference inside `#if DEBUG`.
public enum GoatPreviewDemoLaunch {
    public static let argument = "-goat-preview-demo"

    public static func isRequested(arguments: [String] = ProcessInfo.processInfo.arguments) -> Bool {
        arguments.contains(argument)
    }
}
#endif
