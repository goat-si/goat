import Observation
import SwiftUI

/// The RN `ArtifactViewer` route (`Stack.tsx:667-673`) on the native navigator. Params use RN's keys:
/// `environmentId`, `machineLabel`, `artifactId`, `version`, `showActions` (`ArtifactViewerScreen.tsx:24-31`).
public enum ArtifactViewerDestination {
    public static func route(for viewer: ArtifactViewerRoute) -> GoatRoute {
        var values = [
            "environmentId": viewer.machineID,
            "machineLabel": viewer.machineLabel,
            "artifactId": viewer.artifactID,
        ]
        if let version = viewer.version { values["version"] = String(version) }
        if viewer.showActions { values["showActions"] = "true" }
        return .artifactViewer(GoatRouteParams(values))
    }

    public static func viewerRoute(from params: GoatRouteParams) -> ArtifactViewerRoute? {
        guard let machineID = params["environmentId"], !machineID.isEmpty,
              let artifactID = params["artifactId"], !artifactID.isEmpty else { return nil }
        return ArtifactViewerRoute(
            machineID: machineID,
            machineLabel: params["machineLabel"] ?? "",
            artifactID: artifactID,
            version: params["version"].flatMap(Int.init),
            showActions: params["showActions"] == "true"
        )
    }

    /// The registered screen for a navigator route (one line in `GoatAppDestinations`), or nil when the params
    /// name no artifact, so the navigator never pushes an empty screen.
    @MainActor
    public static func view(for route: GoatRoute, workspace: WorkspaceViewModel) -> AnyView? {
        guard case .artifactViewer(let params) = route, var viewer = viewerRoute(from: params) else { return nil }
        if viewer.record == nil, let record = ArtifactRecordCache.shared.record(machineID: viewer.machineID, artifactID: viewer.artifactID) {
            viewer = ArtifactViewerRoute(
                machineID: viewer.machineID, machineLabel: viewer.machineLabel, artifactID: viewer.artifactID,
                record: record, version: viewer.version, showActions: viewer.showActions
            )
        }
        return AnyView(ArtifactViewerScreen(route: viewer, workspace: workspace))
    }
}

/// Records the phone has listed, so the Artifact screen opens at once from a list row, as RN reads them from its
/// list cache (`ArtifactViewerScreen.tsx:82-85`). Backed by `GoatArtifactRustStore` (`CacheShellHandle` KV in
/// `shell-store.sqlite`) so offline records survive cold restarts.
@MainActor
public final class ArtifactRecordCache {
    public static let shared = ArtifactRecordCache()
    private var records: [String: ArtifactRecord] = [:]
    private let store: GoatArtifactRustStore

    public init(store: GoatArtifactRustStore = .shared) {
        self.store = store
    }

    public func remember(_ record: ArtifactRecord, machineID: String) {
        records[machineID + "/" + record.artifactId] = record
        store.upsertCachedRecord(
            environmentID: machineID,
            record: record,
            nowMs: Int64(Date().timeIntervalSince1970 * 1000)
        )
    }

    public func record(machineID: String, artifactID: String) -> ArtifactRecord? {
        let key = machineID + "/" + artifactID
        if let inMemory = records[key] { return inMemory }
        if let persisted = store.cachedRecord(
            environmentID: machineID,
            artifactID: artifactID,
            nowMs: Int64(Date().timeIntervalSince1970 * 1000)
        ) {
            records[key] = persisted
            return persisted
        }
        return nil
    }
}

/// RN `artifactNoticeStore` (`artifactNoticeStore.ts`): one app-wide line such as "Artifact deleted", shown as a
/// toast and cleared after 4 s (`ArtifactNotice.tsx:8-14`).
@Observable
@MainActor
public final class ArtifactNoticeCenter {
    public static let shared = ArtifactNoticeCenter()
    public var message: String?

    public init() {}
}

/// The pushed Artifact screen: one viewer model per route, following that machine's connection.
struct ArtifactViewerScreen: View {
    @State private var model: ArtifactViewerModel
    @Bindable var workspace: WorkspaceViewModel

    init(route: ArtifactViewerRoute, workspace: WorkspaceViewModel) {
        _model = State(initialValue: ArtifactViewerModel(route: route, client: GoatLibraryClientResolver.resolveArtifacts(workspace.client)))
        self.workspace = workspace
    }

    var body: some View {
        let machine = workspace.snapshot?.machines.first(where: { $0.id == model.route.machineID })
        ArtifactViewerView(
            model: model,
            connected: machine.map(LibraryTabModel.isConnected) ?? false,
            connecting: machine.map(LibraryTabModel.isConnecting) ?? false,
            onDeleted: {
                ArtifactNoticeCenter.shared.message = "Artifact deleted"
                workspace.navigator.goBack()
            }
        )
    }
}
