import Foundation

/// Text a person is editing, and the version it started from. The host takes it only while that version is still the latest.
public struct ArtifactDraft: Equatable, Sendable {
    public struct Latest: Equatable, Sendable {
        public let version: Int
        public let text: String
    }

    public var text: String {
        didSet { if text != oldValue { requestKey = nil } }
    }
    public internal(set) var base: Int
    let original: String
    /// Someone else saved first. Saving waits until the person has chosen what happens to their text.
    public internal(set) var hasConflict = false
    /// The version that got there first, once the person opened it beside their text.
    public internal(set) var latest: Latest?
    public internal(set) var errorMessage: String?
    /// Kept while the text stays the same, so sending it again after a lost answer never writes twice.
    var requestKey: String?

    init(text: String, base: Int) {
        self.text = text
        self.base = base
        original = text
    }

    public var isChanged: Bool { text != original }
    public var isTooLarge: Bool { text.utf8.count > ArtifactSaveContent.maxTextBytes }
}

/// Editing an artifact's text (apps/web/src/artifacts/ArtifactViewer.tsx saveDraft, openLatest, useLatest and keepDraft).
extension ArtifactViewerModel {
    public var canEditText: Bool {
        guard writable, !actionBusy, version != nil, case .ready = text else { return false }
        return true
    }

    public var canSaveDraft: Bool {
        guard let draft else { return false }
        return writable && !actionBusy && draft.isChanged && !draft.isTooLarge && !draft.hasConflict
    }

    /// A newer version than the one being edited is already known.
    public var newerVersionThanDraft: Int? {
        guard let draft, !draft.hasConflict, let latest = artifact?.latestVersion, latest > draft.base else { return nil }
        return latest
    }

    public func beginEditing() {
        guard canEditText, let version, case .ready(let current, _) = text else { return }
        actionError = nil
        draft = ArtifactDraft(text: current, base: version)
        sheet = .edit
    }

    public func endEditing() {
        draft = nil
        if sheet == .edit { sheet = nil }
    }

    /// Saves the draft as a new version. Any failure leaves the person's text in the editor, and so does typing that went on
    /// while the save ran: it continues on the version just written.
    @discardableResult
    public func saveDraft() async -> Bool {
        guard canSaveDraft, var sending = draft else { return false }
        let requestKey = sending.requestKey ?? "ios-edit-\(UUID().uuidString)"
        sending.requestKey = requestKey
        sending.errorMessage = nil
        draft = sending
        switch await writeText(sending.text, expectedVersion: sending.base, requestKey: requestKey) {
        case .success:
            if let newer = draft, newer.text != sending.text, let written = version {
                var next = ArtifactDraft(text: sending.text, base: written)
                next.text = newer.text
                draft = next
            } else {
                endEditing()
            }
            return true
        case .failure(.versionConflict):
            draft?.hasConflict = true
            draft?.latest = nil
            draft?.requestKey = nil
        case .failure(let error):
            draft?.errorMessage = error.hostMessage ?? ArtifactL10n.string(.updateFailed)
        }
        return false
    }

    /// Reads the version that got there first, to show beside the draft.
    public func openLatest() async {
        guard let artifact, draft != nil, !actionBusy else { return }
        draft?.errorMessage = nil
        do {
            let detail = try await client.getArtifact(machineID: route.machineID, artifactID: artifact.artifactId)
            let newest = detail.artifact.latestVersion
            let read = try await client.readArtifactText(machineID: route.machineID, artifactID: artifact.artifactId, version: newest)
            draft?.latest = ArtifactDraft.Latest(version: newest, text: read.text)
            draft?.hasConflict = true
        } catch {
            draft?.errorMessage = ArtifactsClientError.classify(error).hostMessage ?? ArtifactL10n.string(.updateFailed)
        }
    }

    /// Drops the person's text and goes on from the newest version.
    public func useLatest() {
        guard let latest = draft?.latest else { return }
        draft = ArtifactDraft(text: latest.text, base: latest.version)
    }

    /// Keeps the person's text and lets it replace the version they have just seen.
    public func keepDraft() {
        guard let latest = draft?.latest else { return }
        draft?.base = latest.version
        draft?.latest = nil
        draft?.hasConflict = false
        draft?.requestKey = nil
    }
}
