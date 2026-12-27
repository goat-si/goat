import Foundation
import Observation
import SwiftUI

/// Port of apps/mobile/src/features/settings/MemorySharingSettings.tsx:1-700.
public struct SettingsMemorySharingEnvironment: Identifiable, Equatable, Sendable {
    public var id: String { environmentID }
    public let environmentID: String
    public let label: String
    public let isConnected: Bool
    public let supportsMemory: Bool
    public let canWriteHub: Bool

    public init(environmentID: String, label: String, isConnected: Bool, supportsMemory: Bool, canWriteHub: Bool) {
        self.environmentID = environmentID
        self.label = label
        self.isConnected = isConnected
        self.supportsMemory = supportsMemory
        self.canWriteHub = canWriteHub
    }
}

public struct SettingsMemoryOwnerPolicyPresentation: Equatable, Sendable {
    public let effectiveRequesterIDs: [String]
    public let desiredRequesterIDs: [String]
    public let pendingEnrollmentIDs: Set<String>
    public let pendingRemovalIDs: [String]

    /// packages/client-runtime/src/memoryPresentation.ts:211-231
    public static func present(_ view: GoatCoreLegacyMemoryOwnerPolicyView) -> Self {
        let pending = view.policy.enrollments.filter { $0.state == "pending" }.map(\.requesterEnvironmentId)
        var seen = Set<String>()
        let desired = (view.policy.allowedRequesterEnvironmentIds + pending).filter { seen.insert($0).inserted }
        let pendingRemovals = view.policy.removals
            .filter { $0.state == "pending" && !desired.contains($0.requesterEnvironmentId) }
            .map(\.requesterEnvironmentId)
        return Self(
            effectiveRequesterIDs: view.policy.allowedRequesterEnvironmentIds,
            desiredRequesterIDs: desired,
            pendingEnrollmentIDs: Set(pending),
            pendingRemovalIDs: pendingRemovals
        )
    }
}

@Observable @MainActor
public final class SettingsMemorySharingViewModel {
    public enum ConfirmAction: Equatable { case disable, add, rotate, removeMember(String) }
    public enum PendingKind: Equatable { case hub, device, owner }

    public let environmentID: String
    public var environments: [SettingsMemorySharingEnvironment]
    public var canHub: Bool
    public var canOwner: Bool
    public var syncStatus: GoatCoreLegacyMemorySyncStatus?
    public private(set) var hub: GoatCoreLegacyMemoryHubSettingsView?
    public private(set) var owner: GoatCoreLegacyMemoryOwnerPolicyView?
    public private(set) var busy: Bool = false
    public private(set) var pending: PendingKind?
    public private(set) var recovery: Bool = false
    public private(set) var error: String?
    public var confirm: ConfirmAction?
    public var selectedDeviceID: String?
    public var endpoint: String = ""

    private var pendingHubInput: GoatCoreLegacyMemoryHubUpdateInput?
    private var pendingOwnerInput: GoatCoreLegacyMemoryOwnerPolicyUpdateInput?
    private let client: any GoatCoreClientProtocol
    private let onSharingRefresh: () -> Void

    public init(
        environmentID: String,
        environments: [SettingsMemorySharingEnvironment],
        canHub: Bool,
        canOwner: Bool,
        syncStatus: GoatCoreLegacyMemorySyncStatus? = nil,
        client: any GoatCoreClientProtocol,
        onSharingRefresh: @escaping () -> Void = {}
    ) {
        self.environmentID = environmentID
        self.environments = environments
        self.canHub = canHub
        self.canOwner = canOwner
        self.syncStatus = syncStatus
        self.client = client
        self.onSharingRefresh = onSharingRefresh
    }

    public var isHubMode: Bool {
        if case .hub = hub?.settings { return true }
        return false
    }

    public var isDisabledMode: Bool {
        if case .disabled = hub?.settings { return true }
        return false
    }

    public var sharingStatusLabel: String {
        guard let hub else { return error != nil ? GoatL10n.sourceText("Sharing unavailable") : GoatL10n.sourceText("Loading sharing…") }
        switch hub.settings {
        case .hub: return GoatL10n.sourceText("This device is the hub")
        case .member(let hubEnvID, _, _, _): return GoatL10n.sourceText("Shares memory with \(name(for: hubEnvID))")
        case .disabled: return GoatL10n.sourceText("Memory off")
        }
    }

    public var blocked: Bool { busy || !canHub || pending != nil || recovery }

    public var candidateDevices: [SettingsMemorySharingEnvironment] {
        environments.filter { $0.environmentID != environmentID && $0.isConnected && $0.supportsMemory }
    }

    public var ownerPolicyPresentation: SettingsMemoryOwnerPolicyPresentation? {
        owner.map(SettingsMemoryOwnerPolicyPresentation.present)
    }

    public func name(for id: String) -> String {
        environments.first(where: { $0.environmentID == id })?.label ?? id
    }

    public func isDeviceWritable(_ id: String) -> Bool {
        environments.first(where: { $0.environmentID == id })?.canWriteHub == true
    }

    public static func isLoopbackAddress(_ value: String) -> Bool {
        guard let host = URLComponents(string: value)?.host?.lowercased() else { return false }
        return host == "localhost" || host.hasSuffix(".localhost") || host == "localhost." || host.hasPrefix("127.") || host == "::1" || host == "[::1]"
    }

    public static func isValidHubEndpoint(_ value: String) -> Bool {
        guard let url = URLComponents(string: value), let scheme = url.scheme?.lowercased(), let host = url.host?.lowercased(),
              url.user == nil, url.password == nil, url.query == nil, url.fragment == nil,
              url.path.isEmpty || url.path == "/", url.port.map({ (0...65535).contains($0) }) ?? true else { return false }
        return scheme == "https" || (scheme == "http" && ["localhost", "127.0.0.1", "::1", "[::1]"].contains(host))
    }

    public func load() async {
        error = nil
        do {
            hub = try await client.loadLegacyMemoryHubSettings(environmentID: environmentID)
            if hub?.settings != .disabled {
                owner = try? await client.loadLegacyMemoryOwnerPolicy(environmentID: environmentID)
            } else {
                owner = nil
            }
        } catch {
            hub = nil
            self.error = GoatL10n.sourceText("Sharing unavailable")
        }
    }

    public func makeThisDeviceHub() async {
        guard let hub, !blocked else { return }
        await saveHub(GoatCoreLegacyMemoryHubUpdateInput(
            requestId: SettingsMemoryScreenParts.operationID(),
            expectedVersion: hub.version,
            action: .configure(.hub(memorySpaceId: nil))
        ))
    }

    public func confirmStopSharing() async {
        guard let hub, !blocked else { return }
        await saveHub(GoatCoreLegacyMemoryHubUpdateInput(
            requestId: SettingsMemoryScreenParts.operationID(),
            expectedVersion: hub.version,
            action: .configure(.disabled)
        ))
    }

    public func confirmRemoveMember(_ memberID: String) async {
        guard let hub, !blocked else { return }
        await saveHub(GoatCoreLegacyMemoryHubUpdateInput(
            requestId: SettingsMemoryScreenParts.operationID(),
            expectedVersion: hub.version,
            action: .revokeMember(environmentId: memberID)
        ))
    }

    public func toggleOwnerRequester(_ requesterID: String) async {
        guard let owner, !busy, canOwner, pending == nil, !recovery else { return }
        let desired = SettingsMemoryOwnerSelection.toggle(
            active: owner.policy.allowedRequesterEnvironmentIds,
            pending: owner.policy.enrollments.filter { $0.state == "pending" }.map(\.requesterEnvironmentId),
            id: requesterID
        )
        let input = pendingOwnerInput ?? GoatCoreLegacyMemoryOwnerPolicyUpdateInput(
            requestId: SettingsMemoryScreenParts.operationID(),
            expectedVersion: owner.version,
            allowedRequesterEnvironmentIds: desired
        )
        pendingOwnerInput = input
        pending = .owner
        busy = true
        error = nil
        defer { busy = false }
        do {
            self.owner = try await client.updateLegacyMemoryOwnerPolicy(environmentID: environmentID, input: input)
            pendingOwnerInput = nil
            pending = nil
        } catch let legacy as GoatCoreLegacyMemoryError where legacy.code == .revisionChanged {
            enterRecovery(GoatL10n.sourceText("Conversation access changed on another device. Review the latest settings before trying again."))
        } catch {
            self.error = GoatL10n.sourceText("Could not update access. Retry to continue the same request.")
        }
    }

    public func submitDeviceSetup(rotate: Bool) async {
        guard let hub, let deviceID = selectedDeviceID, !busy, !recovery, canHub, isDeviceWritable(deviceID) else { return }
        guard environments.contains(where: { $0.environmentID == deviceID && $0.isConnected }) else {
            error = GoatL10n.sourceText("Connect the device in Settings → Connections first.")
            return
        }
        guard Self.isValidHubEndpoint(endpoint) else {
            error = GoatL10n.sourceText("Enter a valid Hub address using HTTPS, or HTTP for localhost.")
            return
        }
        if Self.isLoopbackAddress(endpoint) {
            error = GoatL10n.sourceText("Localhost points to the device itself. Enter a hub address reachable from the other device.")
            return
        }
        busy = true
        pending = .device
        error = nil
        defer { busy = false }
        do {
            let target = try await client.loadLegacyMemoryHubSettings(environmentID: deviceID)
            let provAction: GoatCoreLegacyMemoryHubUpdateInput.Action = rotate
                ? .rotateMemberCredential(environmentId: deviceID)
                : .provisionMember(environmentId: deviceID)
            let provResult = try await client.updateLegacyMemoryHubSettings(
                environmentID: environmentID,
                input: .init(requestId: SettingsMemoryScreenParts.operationID(), expectedVersion: hub.version, action: provAction)
            )
            guard let cred = provResult.credential else {
                self.error = GoatL10n.sourceText("Device setup did not finish. Retry to continue. If you reload, use Replace key on the device row to recover, or Remove to clean up.")
                return
            }
            _ = try await client.updateLegacyMemoryHubSettings(
                environmentID: deviceID,
                input: .init(
                    requestId: SettingsMemoryScreenParts.operationID(),
                    expectedVersion: target.version,
                    action: .installCredential(hubEnvironmentId: environmentID, endpoint: endpoint, memorySpaceId: cred.memorySpaceId, credential: cred.credential)
                )
            )
            let acked = try await client.updateLegacyMemoryHubSettings(
                environmentID: environmentID,
                input: .init(
                    requestId: SettingsMemoryScreenParts.operationID(),
                    expectedVersion: provResult.view.version,
                    action: .acknowledgeCredential(credentialRequestId: cred.requestId)
                )
            )
            self.hub = acked.view
            pending = nil
            confirm = nil
            selectedDeviceID = nil
            onSharingRefresh()
        } catch let legacy as GoatCoreLegacyMemoryError where legacy.code == .capacityExceeded && legacy.capacity?.dimension == "members" {
            enterRecovery(GoatL10n.sourceText("Device limit reached. Remove a device to add another."))
        } catch let legacy as GoatCoreLegacyMemoryError where legacy.code == .revisionChanged {
            enterRecovery(GoatL10n.sourceText("Device settings changed during setup. Setup may be incomplete. Review the latest devices, then Replace key to recover or Remove to clean up."))
        } catch {
            self.error = GoatL10n.sourceText("Device setup did not finish. Retry to continue. If you reload, use Replace key on the device row to recover, or Remove to clean up.")
        }
    }

    public func retry() async {
        if recovery {
            recovery = false; hub = nil; owner = nil; error = nil
            await load()
            onSharingRefresh()
        } else if let input = pendingHubInput {
            await saveHub(input)
        } else if pendingOwnerInput != nil {
            await toggleOwnerRequester(environmentID)
        } else {
            await load()
        }
    }

    public func stopRetrying() {
        enterRecovery(GoatL10n.sourceText("Setup may be incomplete. Review the latest settings. Use Replace key to recover or Remove to clean up."))
    }

    private func enterRecovery(_ message: String) {
        pendingHubInput = nil
        pendingOwnerInput = nil
        pending = nil
        recovery = true
        error = message
    }

    private func saveHub(_ input: GoatCoreLegacyMemoryHubUpdateInput) async {
        guard !busy, canHub else { return }
        pendingHubInput = input
        pending = .hub
        busy = true
        error = nil
        defer { busy = false }
        do {
            let result = try await client.updateLegacyMemoryHubSettings(environmentID: environmentID, input: input)
            pendingHubInput = nil
            pending = nil
            hub = result.view
            confirm = nil
            onSharingRefresh()
        } catch let legacy as GoatCoreLegacyMemoryError where legacy.code == .revisionChanged {
            enterRecovery(GoatL10n.sourceText("Sharing changed on another device. Review the latest settings before trying again."))
        } catch {
            self.error = GoatL10n.sourceText("Sharing update failed. Retry to continue the same request.")
        }
    }
}

public struct SettingsMemorySharingSectionView: View {
    @Bindable var model: SettingsMemorySharingViewModel

    public init(model: SettingsMemorySharingViewModel) { self.model = model }

    public var body: some View {
        Section(GoatL10n.sourceText("Sharing")) {
            SettingsMemoryInlineCopy(model.sharingStatusLabel)
            if model.isHubMode { SettingsMemoryInlineCopy(GoatL10n.sourceText("Memory is on.")) }
            if let sync = model.syncStatus, let hub = model.hub, hub.settings != .disabled {
                SettingsMemoryInlineCopy(SettingsMemorySyncPresentation.present(status: sync, hubDiagnosticsCapable: false, diagnostics: nil).label)
            }
            if model.hub != nil {
                if model.isDisabledMode {
                    SettingsMemoryActionRow(label: GoatL10n.sourceText("Make this device the hub"), disabled: model.blocked) {
                        Task { await model.makeThisDeviceHub() }
                    }
                } else {
                    SettingsMemoryActionRow(label: GoatL10n.sourceText("Turn sharing off"), disabled: model.blocked) {
                        model.confirm = .disable
                    }
                }
            }
            if model.confirm == .disable {
                SettingsMemoryInlineCopy(GoatL10n.sourceText("Stop sharing on this device?"))
                SettingsMemoryInlineCopy(GoatL10n.sourceText("Saved memories stay."))
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Stop sharing"), disabled: model.blocked) {
                    Task { await model.confirmStopSharing() }
                }
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Cancel"), disabled: model.busy || model.pending != nil) {
                    model.confirm = nil
                }
            }
            if let error = model.error {
                SettingsMemoryInlineCopy(error)
                SettingsMemoryActionRow(label: model.recovery ? GoatL10n.sourceText("Review latest settings") : GoatL10n.sourceText("Retry"), disabled: model.busy) {
                    Task { await model.retry() }
                }
                if model.pending != nil {
                    SettingsMemoryActionRow(label: GoatL10n.sourceText("Stop retrying"), disabled: model.busy) {
                        model.stopRetrying()
                    }
                }
            }
        }
        if model.isHubMode, let hub = model.hub {
            devicesSection(hub: hub)
        }
        if let hub = model.hub, hub.settings != .disabled {
            originalConversationsSection
        }
    }

    private func devicesSection(hub: GoatCoreLegacyMemoryHubSettingsView) -> some View {
        let knownMembers = Set(hub.members.map(\.environmentId))
        return Section(GoatL10n.sourceText("Devices")) {
            ForEach(hub.members.filter { $0.environmentId != model.environmentID }, id: \.environmentId) { member in
                let id = member.environmentId
                let connected = model.candidateDevices.contains { $0.environmentID == id }
                let reason: String? = !connected
                    ? GoatL10n.sourceText("Connect this device in Settings → Connections to replace its key.")
                    : (!model.isDeviceWritable(id) ? GoatL10n.sourceText("Settings write permission is required to replace this key.") : nil)
                SettingsMemoryInlineCopy(model.name(for: id))
                if member.status == .pendingAck { SettingsMemoryInlineCopy(GoatL10n.sourceText("Waiting for the device to confirm")) }
                if let reason { SettingsMemoryInlineCopy(reason) }
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Replace key for \(model.name(for: id))"), disabled: model.blocked || reason != nil) {
                    model.selectedDeviceID = id; model.confirm = .rotate
                }
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Remove \(model.name(for: id))"), disabled: model.blocked) {
                    model.confirm = .removeMember(id)
                }
            }
            SettingsMemoryInlineCopy(GoatL10n.sourceText("Add device"))
            SettingsMemoryInlineCopy(GoatL10n.sourceText("Choose a connected device that supports memory."))
            let addable = model.candidateDevices.filter { !knownMembers.contains($0.environmentID) }
            ForEach(addable) { device in
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Add \(device.label)"), disabled: model.blocked) {
                    model.selectedDeviceID = device.environmentID; model.confirm = .add
                }
            }
            if addable.isEmpty {
                SettingsMemoryInlineCopy(GoatL10n.sourceText("Connect another device in Settings → Connections first."))
            }
            if (model.confirm == .add || model.confirm == .rotate), let deviceID = model.selectedDeviceID {
                SettingsMemoryInlineCopy(model.confirm == .add ? GoatL10n.sourceText("Add \(model.name(for: deviceID))?") : GoatL10n.sourceText("Replace key for \(model.name(for: deviceID))?"))
                SettingsMemoryField(label: GoatL10n.sourceText("Hub address"), text: $model.endpoint, disabled: model.blocked)
                SettingsMemoryInlineCopy(SettingsMemorySharingViewModel.isLoopbackAddress(model.endpoint)
                    ? GoatL10n.sourceText("Localhost points to the device itself. Enter a hub address reachable from the other device.")
                    : GoatL10n.sourceText("Address the device uses to reach this hub. Check that the device can reach it; saving an address does not verify connectivity."))
                if !model.isDeviceWritable(deviceID) {
                    SettingsMemoryInlineCopy(GoatL10n.sourceText("Settings write permission is required on this device."))
                }
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Confirm"), disabled: model.blocked || !model.isDeviceWritable(deviceID) || SettingsMemorySharingViewModel.isLoopbackAddress(model.endpoint)) {
                    Task { await model.submitDeviceSetup(rotate: model.confirm == .rotate) }
                }
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Cancel"), disabled: model.busy || model.pending != nil) { model.confirm = nil }
            }
            if case .removeMember(let memberID) = model.confirm {
                SettingsMemoryInlineCopy(GoatL10n.sourceText("Remove \(model.name(for: memberID))?"))
                SettingsMemoryInlineCopy(GoatL10n.sourceText("This device will lose access to shared memory."))
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Remove device"), disabled: model.blocked, destructive: true) {
                    Task { await model.confirmRemoveMember(memberID) }
                }
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Cancel"), disabled: model.busy || model.pending != nil) { model.confirm = nil }
            }
        }
    }

    private var originalConversationsSection: some View {
        let policy = model.ownerPolicyPresentation
        return Section(GoatL10n.sourceText("Original conversations")) {
            SettingsMemoryInlineCopy(GoatL10n.sourceText("When a memory points to a conversation on this device, these devices can open the original. Removing a device applies to later requests and to results still on the hub."))
            ForEach(policy?.desiredRequesterIDs ?? [], id: \.self) { id in
                SettingsMemoryInlineCopy(model.name(for: id))
                if policy?.pendingEnrollmentIDs.contains(id) == true {
                    SettingsMemoryInlineCopy(GoatL10n.sourceText("Waiting for the device to confirm"))
                }
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Remove conversation access for \(model.name(for: id))"), disabled: model.busy || model.recovery || !model.canOwner || model.pending != nil) {
                    Task { await model.toggleOwnerRequester(id) }
                }
            }
            ForEach(policy?.pendingRemovalIDs ?? [], id: \.self) { id in
                SettingsMemoryInlineCopy(GoatL10n.sourceText("\(model.name(for: id)) · Removal pending"))
            }
            ForEach(model.candidateDevices.filter { !(policy?.desiredRequesterIDs.contains($0.environmentID) ?? false) }) { device in
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Allow \(device.label)"), disabled: model.busy || model.recovery || !model.canOwner || model.owner == nil || model.pending != nil) {
                    Task { await model.toggleOwnerRequester(device.environmentID) }
                }
            }
            if !model.canOwner {
                SettingsMemoryInlineCopy(GoatL10n.sourceText("Settings write permission is required."))
            }
        }
    }
}
