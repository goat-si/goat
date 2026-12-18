import Foundation
import Observation

/// Presentation ViewModel for the Library & Settings tab managing connected machines,
/// `safe_generic` lock-screen notification privacy, appearance preference, volatile cache clearing,
/// and diagnostics / cutover inspection.
@Observable
@MainActor
public final class LibraryViewModel {
    public private(set) var settingsState: LibrarySettingsLoadState = .idle
    public private(set) var cacheClearState: VolatileCacheClearState = .idle
    public private(set) var actionErrorMessage: String?

    private var privacyWriteGeneration: UInt64 = 0
    private var pendingPrivacyWrite: NotificationPrivacyMode?
    private var isDrainingPrivacyWrites: Bool = false
    private var appearanceWriteGeneration: UInt64 = 0

    public init() {}

    public var settings: LibrarySettingsSnapshot? {
        if case .loaded(let snapshot) = settingsState {
            return snapshot
        }
        return nil
    }

    public var notificationPrivacy: NotificationPrivacyMode {
        settings?.notificationPrivacy ?? .safeGeneric
    }

    public var appearance: AppearancePreference {
        settings?.appearance ?? .system
    }

    public func load(using client: any GoatCoreClientProtocol, identity: GoatAppIdentity) async {
        settingsState = .loading
        actionErrorMessage = nil
        do {
            let loaded = try await client.loadLibrarySettings(identity: identity)
            settingsState = .loaded(loaded)
        } catch {
            settingsState = .failed(error.localizedDescription)
        }
    }

    /// Serializes persistent privacy writes so rapid toggles execute in order without racing the backend.
    public func updateNotificationPrivacy(
        _ mode: NotificationPrivacyMode,
        using client: any GoatCoreClientProtocol
    ) async {
        privacyWriteGeneration &+= 1
        pendingPrivacyWrite = mode
        guard !isDrainingPrivacyWrites else { return }
        isDrainingPrivacyWrites = true
        defer { isDrainingPrivacyWrites = false }

        while let nextMode = pendingPrivacyWrite {
            pendingPrivacyWrite = nil
            let gen = privacyWriteGeneration
            actionErrorMessage = nil
            do {
                let saved = try await client.updateNotificationPrivacy(nextMode)
                if gen == privacyWriteGeneration, case .loaded(let existing) = settingsState {
                    settingsState = .loaded(
                        LibrarySettingsSnapshot(
                            notificationPrivacy: saved,
                            appearance: existing.appearance,
                            storage: existing.storage,
                            diagnostics: existing.diagnostics
                        )
                    )
                }
            } catch {
                if gen == privacyWriteGeneration {
                    actionErrorMessage = error.localizedDescription
                }
            }
        }
    }

    public func updateAppearance(
        _ preference: AppearancePreference,
        using client: any GoatCoreClientProtocol
    ) async -> AppearancePreference? {
        appearanceWriteGeneration &+= 1
        let gen = appearanceWriteGeneration
        actionErrorMessage = nil
        do {
            let saved = try await client.updateAppearancePreference(preference)
            guard gen == appearanceWriteGeneration else { return nil }
            if case .loaded(let existing) = settingsState {
                settingsState = .loaded(
                    LibrarySettingsSnapshot(
                        notificationPrivacy: existing.notificationPrivacy,
                        appearance: saved,
                        storage: existing.storage,
                        diagnostics: existing.diagnostics
                    )
                )
            }
            return saved
        } catch {
            guard gen == appearanceWriteGeneration else { return nil }
            actionErrorMessage = error.localizedDescription
            return nil
        }
    }

    public func clearVolatileCache(using client: any GoatCoreClientProtocol) async {
        guard cacheClearState != .clearing else { return }
        cacheClearState = .clearing
        actionErrorMessage = nil
        do {
            let updatedStorage = try await client.clearVolatileCache()
            if case .loaded(let existing) = settingsState {
                settingsState = .loaded(
                    LibrarySettingsSnapshot(
                        notificationPrivacy: existing.notificationPrivacy,
                        appearance: existing.appearance,
                        storage: updatedStorage,
                        diagnostics: existing.diagnostics
                    )
                )
            }
            cacheClearState = .cleared(preservedDurableCount: updatedStorage.durableMetadataCount)
        } catch {
            cacheClearState = .failed(error.localizedDescription)
            actionErrorMessage = error.localizedDescription
        }
    }
}
