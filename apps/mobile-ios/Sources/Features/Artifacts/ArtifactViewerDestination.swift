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
        viewer = ArtifactViewerRoute(
            machineID: viewer.machineID, machineLabel: machineLabel(for: viewer, machines: workspace.snapshot?.machines ?? []),
            artifactID: viewer.artifactID,
            record: viewer.record ?? ArtifactRecordCache.shared.record(machineID: viewer.machineID, artifactID: viewer.artifactID),
            version: viewer.version, showActions: viewer.showActions
        )
        return AnyView(ArtifactViewerScreen(route: viewer, workspace: workspace))
    }

    /// The name of the computer that holds the artifact. Some openers know only its id, which says nothing to a person.
    static func machineLabel(for viewer: ArtifactViewerRoute, machines: [MachineSummary], locale: Locale = GoatL10n.activeLocale) -> String {
        [machines.first { $0.id == viewer.machineID }?.name, viewer.machineLabel]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first { !$0.isEmpty && $0 != viewer.machineID } ?? BotL10n.pairedMachine(locale)
    }
}

/// Fast `@MainActor` in-memory lookup for records the phone just listed so the Artifact screen opens
/// immediately from a list row (`ArtifactViewerScreen.tsx:82-85`). Disk persistence lives off-`@MainActor`
/// in `GoatArtifactRustStore` (`CacheShellHandle` KV in `shell-store.sqlite`) and is hydrated asynchronously
/// by `ArtifactViewerModel.start()` so `@MainActor` never blocks on SQLite I/O (`0xdead10cc`-safe).
@MainActor
public final class ArtifactRecordCache {
    public static let shared = ArtifactRecordCache()
    private var records: [String: ArtifactRecord] = [:]

    public init() {}

    public func remember(_ record: ArtifactRecord, machineID: String) {
        records[machineID + "/" + record.artifactId] = record
        KnownArtifacts.shared.remember([record])
    }

    public func record(machineID: String, artifactID: String) -> ArtifactRecord? {
        records[machineID + "/" + artifactID]
    }

    public func remove(machineID: String, artifactID: String) {
        records.removeValue(forKey: machineID + "/" + artifactID)
        KnownArtifacts.shared.forget(artifactID)
    }

    public func clear(machineID: String) {
        let prefix = machineID + "/"
        records = records.filter { !$0.key.hasPrefix(prefix) }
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
                ArtifactNoticeCenter.shared.message = GoatL10n.sourceText("Artifact deleted")
                workspace.navigator.goBack()
            }
        )
    }
}
