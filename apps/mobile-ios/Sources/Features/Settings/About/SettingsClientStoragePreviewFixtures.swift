#if DEBUG
import Foundation

/// Preview and evidence fixtures only.
public enum SettingsClientStoragePreviewFixtures {
    @MainActor
    private final class FixedStorage: ClientStorageServing {
        var snapshot: ClientStorageSnapshot
        init(_ snapshot: ClientStorageSnapshot) { self.snapshot = snapshot }
        func load() async throws -> ClientStorageSnapshot { snapshot }
        func clearAll() async throws -> ClientStorageSnapshot {
            snapshot = ClientStorageSnapshot(environments: [], payloadBytes: 0, recordCount: 0)
            return snapshot
        }
        func clearEnvironment(_ id: String) async throws -> ClientStorageSnapshot {
            snapshot.environments.removeAll { $0.id == id }
            return snapshot
        }
    }

    @MainActor
    public static func populated() -> SettingsClientStorageViewModel {
        SettingsClientStorageViewModel(service: FixedStorage(ClientStorageSnapshot(
            environments: [
                ClientStorageEnvironment(id: "studio", label: "Mac Studio", payloadBytes: 18_350_080, symbol: "desktopcomputer"),
                ClientStorageEnvironment(id: "laptop", label: "MacBook Pro", payloadBytes: 2_516_582, symbol: "laptopcomputer"),
            ],
            payloadBytes: 20_866_662,
            recordCount: 2
        )))
    }

    @MainActor
    public static func empty() -> SettingsClientStorageViewModel {
        SettingsClientStorageViewModel(service: FixedStorage(ClientStorageSnapshot(environments: [], payloadBytes: 0, recordCount: 0)))
    }
}
#endif
