import Foundation
import Observation
import SwiftUI

/// Presentation + ViewModel + View for apps/mobile/src/features/settings/MemorySyncDiagnostics.tsx:1-167
/// and packages/client-runtime/src/memoryPresentation.ts:275-320.
public struct SettingsMemorySyncPresentation: Equatable, Sendable {
    public let label: String
    public let publicationLabel: String?
    public let recoverableHolds: [String]
    public let permanentHolds: [String]
    public let canReconcileInSettings: Bool

    public static func present(
        status: GoatCoreLegacyMemorySyncStatus,
        hubDiagnosticsCapable: Bool,
        diagnostics: GoatCoreLegacyMemoryHubDiagnostics?
    ) -> Self {
        let activeDiagnostics = hubDiagnosticsCapable ? diagnostics : nil
        let statusLabels: [String: String] = [
            "disabled": "Memory sharing off",
            "bootstrapping": "Receiving initial memories",
            "online": "Hub connected",
            "offline": "Hub disconnected",
            "error": "Memory sync error",
        ]
        let label: String
        if let d = activeDiagnostics {
            switch d.readiness {
            case "disabled": label = statusLabels["disabled"]!
            case "unbound": label = "Connect a memory space"
            case "staging": label = statusLabels["bootstrapping"]!
            default:
                if d.connection == "connected" { label = statusLabels["online"]! }
                else if d.connection == "unreachable" { label = statusLabels["offline"]! }
                else { label = "Hub connection not confirmed" }
            }
        } else if status.state != "disabled" && status.memorySpaceId == nil {
            label = "Connect a memory space"
        } else {
            label = statusLabels[status.state] ?? "Memory sync error"
        }

        let publicationLabel: String?
        if let pub = activeDiagnostics?.publication {
            switch pub.state {
            case "unavailable": publicationLabel = "Sync diagnostics unavailable"
            case "last_valid": publicationLabel = "Showing last valid sync state"
            default: publicationLabel = nil
            }
        } else {
            publicationLabel = nil
        }

        return Self(
            label: label,
            publicationLabel: publicationLabel,
            recoverableHolds: activeDiagnostics?.recoverableHolds ?? [],
            permanentHolds: activeDiagnostics?.permanentHolds ?? [],
            canReconcileInSettings: activeDiagnostics?.reconcile == "available"
        )
    }
}

@Observable @MainActor
public final class SettingsMemorySyncDiagnosticsViewModel {
    public let environmentID: String
    public var status: GoatCoreLegacyMemorySyncStatus?
    public var capable: Bool
    public var allowed: Bool
    public var canWrite: Bool
    public private(set) var diagnostics: GoatCoreLegacyMemoryHubDiagnostics?
    public private(set) var notice: String?
    public var showDetails: Bool = false
    public private(set) var busy: Bool = false
    private var generation: Int = 0
    private let client: any GoatCoreClientProtocol
    private let onRefresh: () async -> Void

    public init(
        environmentID: String,
        status: GoatCoreLegacyMemorySyncStatus?,
        capable: Bool,
        allowed: Bool,
        canWrite: Bool,
        client: any GoatCoreClientProtocol,
        onRefresh: @escaping () async -> Void
    ) {
        self.environmentID = environmentID
        self.status = status
        self.capable = capable
        self.allowed = allowed
        self.canWrite = canWrite
        self.client = client
        self.onRefresh = onRefresh
    }

    public var presentation: SettingsMemorySyncPresentation? {
        guard let status else { return nil }
        return SettingsMemorySyncPresentation.present(
            status: status,
            hubDiagnosticsCapable: capable,
            diagnostics: allowed ? diagnostics : nil
        )
    }

    public var canReconcile: Bool {
        guard let presentation, let status else { return false }
        return presentation.canReconcileInSettings && canWrite && status.memorySpaceId != nil && diagnostics != nil
    }

    public func load() async {
        generation += 1
        let token = generation
        guard capable, allowed else {
            diagnostics = nil
            return
        }
        do {
            let loaded = try await client.loadLegacyMemoryHubDiagnostics(environmentID: environmentID)
            guard token == generation, allowed else { return }
            diagnostics = loaded
        } catch {
            guard token == generation, allowed else { return }
            diagnostics = nil
            notice = "Could not load sync diagnostics. Try again."
        }
    }

    public func reconcile() async {
        guard !busy, canWrite, let memorySpaceID = status?.memorySpaceId, let diagnostics else { return }
        busy = true
        let token = generation
        defer { busy = false }
        do {
            _ = try await client.reconcileLegacyMemoryHub(
                environmentID: environmentID,
                input: .init(memorySpaceId: memorySpaceID, environmentId: environmentID, expectedVersion: diagnostics.version)
            )
            guard token == generation else { return }
            notice = "Sync retry accepted. Synchronization may still be pending."
        } catch {
            guard token == generation else { return }
            notice = "Could not reconcile. Refresh diagnostics before trying again."
        }
        await onRefresh()
        await load()
    }
}

public struct SettingsMemorySyncDiagnosticsView: View {
    @Bindable var model: SettingsMemorySyncDiagnosticsViewModel

    public init(model: SettingsMemorySyncDiagnosticsViewModel) { self.model = model }

    public var body: some View {
        if let view = model.presentation {
            Section("Memory sync") {
                SettingsMemoryInlineCopy(view.label)
                if let pub = view.publicationLabel { SettingsMemoryInlineCopy(pub) }
                ForEach(view.recoverableHolds, id: \.self) { hold in
                    SettingsMemoryInlineCopy(hold == "protocol"
                        ? "Sync can resume after a protocol check."
                        : "Sync can resume when memories are available.")
                }
                ForEach(view.permanentHolds, id: \.self) { hold in
                    SettingsMemoryInlineCopy(hold == "identity"
                        ? "Reconnect the correct memory space to resolve the identity hold."
                        : "Restore authorization to resolve the access hold.")
                }
                if model.capable && model.allowed {
                    SettingsMemoryActionRow(label: "Refresh sync diagnostics", symbol: "arrow.clockwise") {
                        Task { await model.load() }
                    }
                }
                if let diagnostics = model.diagnostics, model.allowed {
                    SettingsMemoryActionRow(label: model.showDetails ? "Hide sync details" : "Show sync details", symbol: "info.circle") {
                        model.showDetails.toggle()
                    }
                    if model.showDetails {
                        SettingsMemoryInlineCopy("Settings version: \(diagnostics.version)")
                    }
                }
                if model.canReconcile {
                    SettingsMemoryActionRow(label: "Reconcile", symbol: "arrow.triangle.branch", disabled: model.busy) {
                        Task { await model.reconcile() }
                    }
                }
                if let notice = model.notice {
                    SettingsMemoryInlineCopy(notice)
                }
            }
        }
    }
}
