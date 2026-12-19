import Foundation

public extension GoatCoreClientProtocol {
    func loadHostMemorySnapshot(environmentID: String) async throws -> GoatCoreMemorySnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadHostMemorySnapshot")
    }

    func readHostMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryFileDocument {
        throw GoatCoreError.coreBindingNotAttached(operation: "readHostMemoryFile")
    }

    func subscribeMemorySettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemorySettingsState, any Error> {
        throw GoatCoreError.coreBindingNotAttached(operation: "subscribeMemorySettings")
    }

    func updateMemorySettings(environmentID: String, patch: GoatCoreMemorySettingsPatch) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateMemorySettings")
    }

    func loadMemoryDreamProviders(environmentID: String) async throws -> [GoatCoreMemoryDreamProvider] {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadMemoryDreamProviders")
    }
}
