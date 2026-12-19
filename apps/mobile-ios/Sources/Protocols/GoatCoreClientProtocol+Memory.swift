import Foundation

public extension GoatCoreClientProtocol {
    func loadHostMemorySnapshot(environmentID: String) async throws -> GoatCoreMemorySnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadHostMemorySnapshot")
    }

    func readHostMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryFileDocument {
        throw GoatCoreError.coreBindingNotAttached(operation: "readHostMemoryFile")
    }
}
