import SwiftUI

struct ThreadMcpAppFeedContext {
    let client: any GoatCoreMcpAppClient
    let viewModel: ThreadDetailViewModel
    /// The paired machine whose connection carries the app's frames (never serialized).
    let environmentID: String?
}
private struct ThreadMcpAppClientKey: EnvironmentKey {
    static let defaultValue: ThreadMcpAppFeedContext? = nil
}
private struct ThreadMcpAppFeedKey: EnvironmentKey {
    static let defaultValue: ThreadFeedSource? = nil
}
private struct ThreadMcpAppFeedGenerationKey: EnvironmentKey {
    static let defaultValue: UInt64 = 0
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
    var threadMcpAppFeedGeneration: UInt64 {
        get { self[ThreadMcpAppFeedGenerationKey.self] }
        set { self[ThreadMcpAppFeedGenerationKey.self] = newValue }
    }
}

func threadMcpEnvironmentID(machineID: String?, summaryMachineID: String) -> String? {
    let resolved = machineID ?? summaryMachineID
    return resolved.isEmpty ? nil : resolved
}
