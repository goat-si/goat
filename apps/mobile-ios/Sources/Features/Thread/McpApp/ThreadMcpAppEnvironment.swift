import SwiftUI

struct ThreadMcpAppFeedContext {
    let client: any GoatCoreMcpAppClient
    let viewModel: ThreadDetailViewModel
    let machine: GoatMcpAppMachine?
}
private struct ThreadMcpAppClientKey: EnvironmentKey {
    static let defaultValue: ThreadMcpAppFeedContext? = nil
}
private struct ThreadMcpAppFeedKey: EnvironmentKey {
    static let defaultValue: ThreadFeedSource? = nil
}
extension EnvironmentValues {
    var threadMcpAppContext: ThreadMcpAppFeedContext? {
        get { self[ThreadMcpAppClientKey.self] }
        set { self[ThreadMcpAppClientKey.self] = newValue }
    }
    var threadMcpAppFeed: ThreadFeedSource? {
        get { self[ThreadMcpAppFeedKey.self] }
        set { self[ThreadMcpAppFeedKey.self] = newValue }
    }
}
