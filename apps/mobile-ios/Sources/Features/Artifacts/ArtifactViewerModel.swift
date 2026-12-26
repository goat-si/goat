import Foundation
import Observation

/// What a Library row or turn chip asks the viewer to open (RN `ArtifactViewer` route params, `Stack.tsx:667-673`).
public struct ArtifactViewerRoute: Identifiable, Hashable, Sendable {
    public var id: String { machineID + "/" + artifactID + (showActions ? "#actions" : "") }
    public let machineID: String
    public let machineLabel: String
    public let artifactID: String
    /// The list record when the opener has one (RN finds it in the list cache, `ArtifactViewerScreen.tsx:83-85`).
    public let record: ArtifactRecord?
    public let version: Int?
    /// Opens the More sheet at once (the row's "More options", `LibraryTabScreen.tsx:526-531`).
    public let showActions: Bool

    public init(
        machineID: String,
        machineLabel: String,
        artifactID: String,
        record: ArtifactRecord? = nil,
        version: Int? = nil,
        showActions: Bool = false
    ) {
        self.machineID = machineID
        self.machineLabel = machineLabel
        self.artifactID = artifactID
        self.record = record
        self.version = version
        self.showActions = showActions
    }
}

/// The pushed Artifact screen: the route gate of RN `ArtifactViewerScreen.tsx:62-146` and the viewer half of
/// `ArtifactsBrowser.tsx` (`openArtifact`, `showVersion`, pin, rename, star, delete, restore).
@Observable
@MainActor
public final class ArtifactViewerModel {
    public enum GateStatus: Sendable, Equatable { case loading, waiting, failed }
    public enum TextState: Sendable, Equatable {
        case loading
        case ready(text: String, source: ArtifactSource)
        case unavailable(message: String?)
    }
    public enum Sheet: String, Identifiable, Sendable { case more, versions, share, edit; public var id: String { rawValue } }

    public let route: ArtifactViewerRoute
    public private(set) var gateStatus: GateStatus = .loading
    public private(set) var artifact: ArtifactRecord?
    public private(set) var detail: ArtifactDetail?
    public private(set) var detailSource: ArtifactSource = .unavailable
    public private(set) var version: Int?
    public private(set) var text: TextState = .loading
    public private(set) var pinMessage: String?
    public private(set) var pinBusy = false
    /// The viewer closed after a denial or a missing artifact; the screen shows the list error card.
    public private(set) var closedMessage: String?
    public var sheet: Sheet?
    public var showSource = false
    public var renameOpen = false
    public var renameValue = ""
    public private(set) var renameError = false
    public var confirmDelete = false
    public private(set) var actionBusy = false
    /// The text being edited (ArtifactViewerModel+Editing.swift).
    public internal(set) var draft: ArtifactDraft?
    public var actionError: String?
    public private(set) var connected = false
    public private(set) var connecting = false
    public private(set) var cacheEpoch: UInt64 = 0

    let client: any GoatArtifactsClientProtocol
    private var openGeneration: UInt64 = 0
    private var readGeneration: UInt64 = 0
    private var startGeneration: UInt64 = 0
    private var selectedVersion: Int?
    private var lastSelfWrittenVersion: Int?
    private var isWritingVersion = false

    public init(route: ArtifactViewerRoute, client: any GoatArtifactsClientProtocol) {
        self.route = route
        self.client = client
        self.sheet = route.showActions ? .more : nil
        self.selectedVersion = route.version
    }

    public var title: String { artifact?.title ?? GoatL10n.sourceText("Artifact") }
    public var versions: [ArtifactVersionRecord] { detail?.versions ?? [] }
    public var currentVersion: ArtifactVersionRecord? {
        guard let version else { return nil }
        return versions.first(where: { $0.version == version })
    }
    public var writable: Bool { connected && detailSource == .live }

    /// RN offers Retry on a connected machine (`ArtifactViewerScreen.tsx:117`, `ArtifactsBrowser.tsx:862-871`), where
    /// loading again can work. A core client without artifact calls can never load, so no Retry is offered.
    public func offersRetry(connected: Bool) -> Bool {
        connected && !(client is UnattachedArtifactsClient)
    }
    public var mode: ArtifactViewerMode { ArtifactsModel.viewerMode(for: artifact?.kind ?? "") }

    public var currentPinToggle: ArtifactPinToggle? {
        guard let current = currentVersion else { return nil }
        return ArtifactsModel.pinToggle(versions, version: current.version, connected: writable)
    }

    /// RN "v{version} of {count}" plus " · Latest" and the machine (`ArtifactsBrowser.tsx:608`). RN's JSX
    /// leaves a doubled space before the machine; the native line uses one.
    public var versionLine: String {
        guard let artifact else { return "" }
        let shown = version ?? artifact.latestVersion
        let count = artifact.versionCount ?? versions.count
        let position = version == artifact.latestVersion
            ? GoatL10n.sourceText("v\(shown) of \(count) · Latest") : GoatL10n.sourceText("v\(shown) of \(count)")
        let machine = route.machineLabel.trimmingCharacters(in: .whitespacesAndNewlines)
        return machine.isEmpty ? position : "\(position) · \(machine)"
    }

    // MARK: - Route gate

    /// RN `Viewer` effect (`ArtifactViewerScreen.tsx:79-97`), then `openArtifact`.
    public func start(connected: Bool, connecting: Bool) async {
        startGeneration &+= 1
        let generation = startGeneration
        self.connected = connected
        self.connecting = connecting
        closedMessage = nil
        if let record = route.record ?? artifact {
            artifact = record
            await open(record)
            return
        }
        if let cachedDetail = await client.cachedArtifactDetail(machineID: route.machineID, artifactID: route.artifactID) {
            guard generation == startGeneration else { return }
            artifact = cachedDetail.detail.artifact
            await open(cachedDetail.detail.artifact)
            return
        }
        if let cachedList = await client.cachedArtifactsList(machineID: route.machineID),
           let listed = cachedList.records.first(where: { $0.artifactId == route.artifactID }) {
            guard generation == startGeneration else { return }
            artifact = listed
            await open(listed)
            return
        }
        guard connected else {
            gateStatus = connecting ? .waiting : .failed
            return
        }
        gateStatus = .loading
        do {
            let detail = try await client.getArtifact(machineID: route.machineID, artifactID: route.artifactID)
            guard generation == startGeneration else { return }
            artifact = detail.artifact
            await open(detail.artifact)
        } catch is CancellationError {
            return
        } catch {
            guard generation == startGeneration else { return }
            let classified = ArtifactsClientError.classify(error)
            if case .denied = classified {
                ArtifactRecordCache.shared.clear(machineID: route.machineID)
                await client.clearCachedArtifacts(machineID: route.machineID)
            } else if case .notFound = classified {
                ArtifactRecordCache.shared.remove(machineID: route.machineID, artifactID: route.artifactID)
                await client.removeCachedArtifact(machineID: route.machineID, artifactID: route.artifactID)
            }
            guard generation == startGeneration else { return }
            gateStatus = .failed
        }
    }

    private func stop(after error: ArtifactsClientError) -> Bool {
        switch error {
        case .denied:
            openGeneration &+= 1
            readGeneration &+= 1
            draft = nil
            lastSelfWrittenVersion = nil
            sheet = nil
            artifact = nil
            detail = nil
            detailSource = .unavailable
            version = nil
            text = .unavailable(message: nil)
            closedMessage = ""
            let machineID = route.machineID
            let client = self.client
            ArtifactRecordCache.shared.clear(machineID: machineID)
            Task { await client.clearCachedArtifacts(machineID: machineID) }
            return true
        case .notFound:
            openGeneration &+= 1
            readGeneration &+= 1
            lastSelfWrittenVersion = nil
            sheet = nil
            artifact = nil
            detail = nil
            detailSource = .unavailable
            version = nil
            text = .unavailable(message: nil)
            closedMessage = ""
            let machineID = route.machineID
            let artifactID = route.artifactID
            let client = self.client
            ArtifactRecordCache.shared.remove(machineID: machineID, artifactID: artifactID)
            Task { await client.removeCachedArtifact(machineID: machineID, artifactID: artifactID) }
            return true
        default:
            return false
        }
    }

    /// RN `openArtifact` (`ArtifactsBrowser.tsx:400-439`) backed by persistent offline detail cache.
    /// When `preserveCurrent` is true (e.g. live change refresh), existing `detail`, `version`, and `.ready`
    /// text stay on screen instead of flashing `.loading` (`S1-P1-10`).
    func open(_ record: ArtifactRecord, preserveCurrent: Bool = false) async {
        openGeneration &+= 1
        let generation = openGeneration
        readGeneration &+= 1
        let reading = readGeneration
        let keepExisting = preserveCurrent && detail?.artifact.artifactId == record.artifactId
        if !keepExisting {
            lastSelfWrittenVersion = nil
            detail = nil
            detailSource = .unavailable
            version = nil
            text = .loading
            pinMessage = nil
            pinBusy = false
        }
        let cachedDetail = await client.cachedArtifactDetail(machineID: route.machineID, artifactID: record.artifactId)
        guard generation == openGeneration else { return }
        var loaded: ArtifactDetail? = keepExisting ? detail : nil
        // C-Gate R2 P2 #6: When refreshing in place (`keepExisting`), never downgrade a newer live detail
        // to an older cached snapshot while `getArtifact` is still in flight.
        if let cachedDetail,
           !keepExisting || cachedDetail.detail.artifact.latestVersion > (detail?.artifact.latestVersion ?? 0) {
            loaded = cachedDetail.detail
            detail = cachedDetail.detail
            detailSource = .cached(savedAt: cachedDetail.savedAt)
            artifact = cachedDetail.detail.artifact
        }
        if connected {
            do {
                let value = try await client.getArtifact(machineID: route.machineID, artifactID: record.artifactId)
                guard generation == openGeneration else { return }
                loaded = value
                detail = value
                detailSource = .live
                artifact = value.artifact
            } catch is CancellationError {
                return
            } catch {
                guard generation == openGeneration else { return }
                if stop(after: ArtifactsClientError.classify(error)) { return }
            }
        }
        if reading == readGeneration {
            await showVersion(loaded, wanted: selectedVersion, preserveCurrentText: keepExisting)
        }
    }

    /// RN `showVersion` (`ArtifactsBrowser.tsx:355-398`) backed by persistent offline text cache.
    public func showVersion(
        _ shownDetail: ArtifactDetail?,
        wanted: Int?,
        preserveCurrentText: Bool = false
    ) async {
        readGeneration &+= 1
        let generation = readGeneration
        if let wanted { selectedVersion = wanted }
        let picked = shownDetail.flatMap { ArtifactsModel.selectVersion($0.versions, wanted: wanted) }
        let hasReadyText: Bool = {
            if case .ready = text { return true }
            return false
        }()
        let sameReady = hasReadyText && version == picked?.version
        detail = shownDetail ?? detail
        version = picked?.version
        if !sameReady && !(preserveCurrentText && hasReadyText) {
            text = .loading
        }
        var cachedText: (text: String, savedAt: Date)?
        if let picked, let artifact {
            cachedText = await client.cachedArtifactText(
                machineID: route.machineID,
                artifactID: artifact.artifactId,
                versionID: picked.versionId,
                contentSha256: picked.contentSha256
            )
            guard generation == readGeneration else { return }
            if let cachedText {
                text = .ready(text: cachedText.text, source: .cached(savedAt: cachedText.savedAt))
            }
        }
        var next: TextState = cachedText.map { .ready(text: $0.text, source: .cached(savedAt: $0.savedAt)) }
            ?? .unavailable(message: nil)
        if connected, let picked, let artifact {
            do {
                let value = try await client.readArtifactText(
                    machineID: route.machineID, artifactID: artifact.artifactId, version: picked.version
                )
                guard generation == readGeneration else { return }
                next = .ready(text: value.text, source: .live)
            } catch is CancellationError {
                return
            } catch {
                guard generation == readGeneration else { return }
                let classified = ArtifactsClientError.classify(error)
                if stop(after: classified) { return }
                if cachedText == nil {
                    next = .unavailable(message: classified.hostMessage)
                }
            }
        }
        guard generation == readGeneration else { return }
        text = next
    }

    public func selectVersion(_ number: Int) async {
        await showVersion(detail, wanted: number)
    }

    /// Versions sheet "Refresh" after an error (`ArtifactsBrowser.tsx:807`).
    public func refreshAfterError() async {
        actionError = nil
        guard let artifact else { return }
        await open(artifact)
    }

    // MARK: - Mutations

    /// RN `togglePin` (`ArtifactsBrowser.tsx:441-481`).
    public func togglePin(version number: Int, pinned: Bool) async {
        guard let artifact, !pinBusy, !actionBusy else { return }
        pinBusy = true
        pinMessage = nil
        let generation = openGeneration
        // Unconditionally release `pinBusy` even if a concurrent live refresh increments `openGeneration`
        // (C-Gate R1 P1 #3).
        defer { pinBusy = false }
        do {
            let value = try await client.setArtifactPinned(
                machineID: route.machineID, artifactID: artifact.artifactId, version: number, pinned: pinned
            )
            guard generation == openGeneration else { return }
            detail = value
            detailSource = .live
        } catch {
            let classified = ArtifactsClientError.classify(error)
            if case .denied = classified { _ = stop(after: classified); return }
            guard generation == openGeneration else { return }
            if case .pinLimit = classified {
                pinMessage = GoatL10n.sourceText("This artifact already has \(ArtifactsModel.maxPinnedVersions) pinned versions. Unpin one first.")
            } else {
                pinMessage = classified.hostMessage ?? GoatL10n.sourceText("Could not change the pin.")
            }
        }
    }

    public func beginRename() {
        renameValue = artifact?.title ?? ""
        renameError = false
        renameOpen = true
    }

    public func editRename(_ value: String) {
        renameValue = value
        renameError = false
    }

    /// RN `performRename` (`ArtifactsBrowser.tsx:495-507`).
    public func performRename() async {
        guard let artifact, !actionBusy, !pinBusy else { return }
        guard ArtifactsModel.isValidTitle(renameValue) else {
            renameError = true
            return
        }
        let title = renameValue.trimmingCharacters(in: .whitespacesAndNewlines)
        await mutate(fallback: GoatL10n.sourceText("Could not rename artifact.")) {
            try await self.client.renameArtifact(machineID: self.route.machineID, artifactID: artifact.artifactId, title: title)
        } onSuccess: { value in
            self.renameOpen = false
            self.detail = value
        }
    }

    /// RN `performStar` (`ArtifactsBrowser.tsx:509-516`).
    public func performStar() async {
        guard let artifact, !actionBusy, !pinBusy else { return }
        await mutate(fallback: GoatL10n.sourceText("Could not change the star.")) {
            try await self.client.setArtifactStarred(
                machineID: self.route.machineID, artifactID: artifact.artifactId, starred: !artifact.starred
            )
        } onSuccess: { _ in }
    }

    private func mutate(
        fallback: String,
        call: () async throws -> ArtifactDetail,
        onSuccess: (ArtifactDetail) -> Void
    ) async {
        guard !actionBusy, !pinBusy else { return }
        actionBusy = true
        actionError = nil
        defer { actionBusy = false }
        do {
            let value = try await call()
            artifact = value.artifact
            onSuccess(value)
        } catch {
            let classified = ArtifactsClientError.classify(error)
            if case .denied = classified { _ = stop(after: classified); return }
            actionError = classified.hostMessage ?? fallback
        }
    }

    /// RN `performDelete` (`ArtifactsBrowser.tsx:518-534`). Returns true when the artifact is gone and the
    /// screen should pop with the "Artifact deleted" notice.
    public func performDelete() async -> Bool {
        guard let artifact, !actionBusy, !pinBusy else { return false }
        actionBusy = true
        actionError = nil
        let generation = openGeneration
        defer { actionBusy = false }
        do {
            try await client.deleteArtifact(
                machineID: route.machineID, artifactID: artifact.artifactId, expectedVersion: artifact.latestVersion
            )
            ArtifactRecordCache.shared.remove(machineID: route.machineID, artifactID: artifact.artifactId)
            readGeneration &+= 1
            sheet = nil
            confirmDelete = false
            return true
        } catch {
            let classified = ArtifactsClientError.classify(error)
            if case .denied = classified { _ = stop(after: classified); return false }
            if generation == openGeneration {
                actionError = classified.hostMessage ?? GoatL10n.sourceText("Could not delete artifact.")
            }
            return false
        }
    }

    /// RN `performRestore` (`ArtifactsBrowser.tsx:536-552`).
    public func performRestore(version number: Int) async {
        guard let artifact, !actionBusy, !pinBusy else { return }
        actionBusy = true
        isWritingVersion = true
        actionError = nil
        defer {
            isWritingVersion = false
            actionBusy = false
        }
        do {
            let write = try await client.restoreArtifact(
                machineID: route.machineID, artifactID: artifact.artifactId,
                version: number, expectedVersion: artifact.latestVersion
            )
            lastSelfWrittenVersion = write.version.version
            self.artifact = write.artifact
            do {
                let fresh = try await client.getArtifact(machineID: route.machineID, artifactID: artifact.artifactId)
                await showVersion(fresh, wanted: write.version.version, preserveCurrentText: true)
            } catch {
                let classified = ArtifactsClientError.classify(error)
                if case .denied = classified { _ = stop(after: classified); return }
                actionError = classified.hostMessage ?? GoatL10n.sourceText("Could not load versions.")
            }
        } catch {
            let classified = ArtifactsClientError.classify(error)
            if case .denied = classified { _ = stop(after: classified); return }
            if case .versionConflict = classified {
                actionError = GoatL10n.sourceText("This artifact changed. Refresh and try again.")
            } else {
                actionError = classified.hostMessage ?? GoatL10n.sourceText("Could not restore this version.")
            }
        }
    }

    /// Subscribes to live `artifact_updated` / `artifact_changed` frames for the viewed artifact;
    /// cancels cleanly and sends `unsubscribe` when `ArtifactViewerView` disappears.
    public func observeLiveChanges(connected: Bool) async {
        guard connected, !(client is UnattachedArtifactsClient) else { return }
        for await event in client.subscribeArtifactChanges(machineID: route.machineID) {
            if Task.isCancelled { break }
            cacheEpoch = max(cacheEpoch &+ 1, event.cacheEpoch)
            guard event.artifact.artifactId == route.artifactID else { continue }
            if event.deleted {
                openGeneration &+= 1
                readGeneration &+= 1
                // Unsaved text stays in the editor, so the person can still copy it.
                if draft == nil { sheet = nil }
                closedMessage = ""
                return
            }
            // S1-P1-10: Suppress self-echo while a local version write is active or for the exact version
            // we just wrote, without swallowing genuine remote version updates during rename/star/pin.
            if isWritingVersion {
                artifact = event.artifact
                continue
            }
            if let written = lastSelfWrittenVersion,
               event.artifact.latestVersion == written,
               version == written,
               case .ready = text {
                lastSelfWrittenVersion = nil
                artifact = event.artifact
                continue
            }
            if let written = lastSelfWrittenVersion, event.artifact.latestVersion != written {
                lastSelfWrittenVersion = nil
            }
            let prevLatest = artifact?.latestVersion
            let viewingLatest = (version == nil || version == prevLatest)
            artifact = event.artifact
            if viewingLatest, event.artifact.latestVersion != prevLatest {
                selectedVersion = event.artifact.latestVersion
                await open(event.artifact, preserveCurrent: true)
            }
        }
    }

    /// Updates the viewed artifact text with optimistic concurrency (`expectedVersion`).
    @discardableResult
    public func performUpdate(text newText: String) async -> Bool {
        guard let artifact else { return false }
        actionError = nil
        switch await writeText(newText, expectedVersion: artifact.latestVersion, requestKey: UUID().uuidString) {
        case .success:
            return true
        case .failure(.versionConflict):
            actionError = GoatL10n.sourceText("This artifact changed. Refresh and try again.")
        case .failure(let error):
            actionError = error.hostMessage ?? GoatL10n.sourceText("Could not update artifact.")
        }
        return false
    }

    /// Writes a new version over `expectedVersion` and shows it.
    func writeText(_ newText: String, expectedVersion: Int, requestKey: String) async -> Result<Void, ArtifactsClientError> {
        guard let artifact, !actionBusy, !pinBusy else { return .failure(.unavailable) }
        actionBusy = true
        isWritingVersion = true
        defer {
            isWritingVersion = false
            actionBusy = false
        }
        do {
            let write = try await client.updateArtifact(
                machineID: route.machineID,
                artifactID: artifact.artifactId,
                expectedVersion: expectedVersion,
                text: newText,
                requestKey: requestKey
            )
            lastSelfWrittenVersion = write.version.version
            cacheEpoch = max(cacheEpoch &+ 1, client.artifactCacheEpoch(machineID: route.machineID))
            self.artifact = write.artifact
            selectedVersion = write.version.version
            version = write.version.version
            self.text = .ready(text: newText, source: .live)
            if let fresh = try? await client.getArtifact(machineID: route.machineID, artifactID: artifact.artifactId) {
                detail = fresh
                detailSource = .live
                version = write.version.version
            }
            return .success(())
        } catch {
            let classified = ArtifactsClientError.classify(error)
            if case .denied = classified { _ = stop(after: classified) }
            return .failure(classified)
        }
    }

    /// Multi-format export descriptor for the currently loaded artifact text.
    public var exportDescriptor: ArtifactExportDescriptor? {
        guard case .ready(let content, _) = text else { return nil }
        return ArtifactsModel.exportDescriptor(
            title: artifact?.title ?? GoatL10n.sourceText("Artifact"),
            kind: artifact?.kind ?? "code",
            text: content
        )
    }
}
