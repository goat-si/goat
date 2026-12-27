import Foundation
import Observation
import SwiftUI

/// Port of apps/mobile/src/features/settings/MemoryProjectSettings.tsx:1-192.
@Observable @MainActor
public final class SettingsMemoryProjectSettingsViewModel {
    public let environmentID: String
    public let memorySpaceID: String
    public let project: GoatCoreLegacyMemoryProjectRef
    public var allowed: Bool
    public private(set) var binding: GoatCoreLegacyMemoryProjectBinding?
    public private(set) var notice: String?
    public private(set) var busy: Bool = false
    private var generation: Int = 0
    private let client: any GoatCoreClientProtocol
    private let onBinding: (GoatCoreLegacyMemoryProjectBinding?) -> Void
    private let beforeChange: () async throws -> Void

    public init(
        environmentID: String,
        memorySpaceID: String,
        project: GoatCoreLegacyMemoryProjectRef,
        allowed: Bool,
        client: any GoatCoreClientProtocol,
        onBinding: @escaping (GoatCoreLegacyMemoryProjectBinding?) -> Void = { _ in },
        beforeChange: @escaping () async throws -> Void = {}
    ) {
        self.environmentID = environmentID
        self.memorySpaceID = memorySpaceID
        self.project = project
        self.allowed = allowed
        self.client = client
        self.onBinding = onBinding
        self.beforeChange = beforeChange
    }

    public var statusLabel: String {
        if case .explicit = binding?.projectKey {
            return GoatL10n.sourceText("Using a shared project binding")
        }
        if binding?.repositoryKey != nil {
            return GoatL10n.sourceText("Using the repository binding")
        }
        return GoatL10n.sourceText("No repository binding available")
    }

    public func load() async {
        generation += 1
        let token = generation
        do {
            let loaded = try await client.loadLegacyMemoryProjectBinding(
                environmentID: environmentID,
                input: .init(memorySpaceId: memorySpaceID, project: project)
            )
            guard token == generation else { return }
            binding = loaded
            onBinding(loaded)
        } catch {
            guard token == generation else { return }
            binding = nil
            onBinding(nil)
            notice = GoatL10n.sourceText("Project binding unavailable. Review the latest binding before changing it.")
        }
    }

    public func saveExplicit(sharedProjectID: String = UUID().uuidString.lowercased()) async {
        await save(action: .setExplicit(sharedProjectId: sharedProjectID))
    }

    public func saveUseRepository() async {
        await save(action: .useRepository)
    }

    public func adoptSharedBinding(fromProjectID: String) async {
        let token = generation
        do {
            let other = try await client.loadLegacyMemoryProjectBinding(
                environmentID: environmentID,
                input: .init(memorySpaceId: memorySpaceID, project: .init(environmentId: environmentID, projectId: fromProjectID))
            )
            guard token == generation else { return }
            if case .explicit(let sharedID) = other.projectKey {
                await save(action: .setExplicit(sharedProjectId: sharedID))
            } else {
                notice = GoatL10n.sourceText("That project has no shared binding. Create a shared binding there first, then select it here.")
            }
        } catch {
            guard token == generation else { return }
            notice = GoatL10n.sourceText("That project has no shared binding. Create a shared binding there first, then select it here.")
        }
    }

    private func save(action: GoatCoreLegacyMemoryProjectBindingUpdateInput.Action) async {
        guard let current = binding, !busy, allowed else { return }
        busy = true
        notice = nil
        generation += 1
        let token = generation
        defer { if token == generation { busy = false } }
        do {
            try await beforeChange()
        } catch {
            if token == generation {
                notice = GoatL10n.sourceText("Could not retire the previous import. Reopen Settings before changing the binding.")
            }
            return
        }
        guard token == generation else { return }
        do {
            let result = try await client.updateLegacyMemoryProjectBinding(
                environmentID: environmentID,
                input: .init(
                    memorySpaceId: memorySpaceID,
                    project: project,
                    requestId: SettingsMemoryScreenParts.operationID(),
                    expectedVersion: current.version,
                    action: action
                )
            )
            guard token == generation else { return }
            binding = result.binding
            onBinding(result.binding)
            notice = GoatL10n.sourceText("Project binding updated for future memories. Existing scopes stay unchanged.")
        } catch {
            guard token == generation else { return }
            binding = nil
            onBinding(nil)
            notice = GoatL10n.sourceText("Project binding changed or could not be saved. Review the latest binding before trying again.")
        }
    }
}

public struct SettingsMemoryProjectSettingsView: View {
    @Bindable var model: SettingsMemoryProjectSettingsViewModel
    let pickerModel: SettingsMemoryProjectPickerViewModel

    public init(model: SettingsMemoryProjectSettingsViewModel, pickerModel: SettingsMemoryProjectPickerViewModel) {
        self.model = model
        self.pickerModel = pickerModel
    }

    public var body: some View {
        Section(GoatL10n.sourceText("Project memory binding")) {
            SettingsMemoryInlineCopy(model.statusLabel)
            SettingsMemoryActionRow(label: GoatL10n.sourceText("Create shared project binding"), symbol: "link", disabled: !model.allowed || model.binding == nil || model.busy) {
                Task { await model.saveExplicit() }
            }
            SettingsMemoryProjectPickerView(
                model: pickerModel,
                label: GoatL10n.sourceText("Choose shared binding project…"),
                candidateLabel: { GoatL10n.sourceText("Use shared binding from \($0)") },
                disabled: !model.allowed || model.binding == nil || model.busy
            )
            SettingsMemoryActionRow(label: GoatL10n.sourceText("Use repository binding"), symbol: "folder", disabled: !model.allowed || model.binding == nil || model.busy) {
                Task { await model.saveUseRepository() }
            }
            SettingsMemoryActionRow(label: GoatL10n.sourceText("Review latest project binding"), symbol: "arrow.clockwise", disabled: model.busy) {
                Task { await model.load() }
            }
            if let notice = model.notice {
                SettingsMemoryInlineCopy(notice)
            }
        }
    }
}
