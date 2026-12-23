import Foundation
import Observation

/// The project records behind the edit controls, one per checkout, and the edits on them.
@Observable
@MainActor
public final class SettingsProjectEditingModel {
    public private(set) var records: [String: SettingsProjectRecord] = [:]
    public private(set) var errors: [String: String] = [:]
    public private(set) var saving: Set<String> = []
    public private(set) var models: [String: [ComposerModelOption]] = [:]
    /// Computers whose projects could not be read, with the reason.
    public private(set) var loadErrors: [String: String] = [:]
    @ObservationIgnored private let service: any SettingsProjectEditing
    @ObservationIgnored private let folders: (any ProjectFolderBrowsingClient)?
    @ObservationIgnored private var loadGeneration = 0
    /// Runs after a saved edit, so the page and every list reads the project again.
    @ObservationIgnored var onSaved: @MainActor () async -> Void = {}

    public init(service: any SettingsProjectEditing, folders: (any ProjectFolderBrowsingClient)? = nil) {
        self.service = service
        self.folders = folders
    }

    public func record(for member: SettingsProjectOverviewMember) -> SettingsProjectRecord? { records[member.id] }
    public func isSaving(_ member: SettingsProjectOverviewMember) -> Bool { saving.contains(member.id) }

    /// Models a new thread can start with on the member's computer.
    func selectableModels(for member: SettingsProjectOverviewMember) -> [ComposerModelOption] {
        (models[member.environmentID] ?? []).filter { !$0.isHidden && !$0.isUnavailable && $0.providerInstanceID?.isEmpty == false }
    }

    func modelName(for member: SettingsProjectOverviewMember) -> String {
        guard let selection = records[member.id]?.defaultModel else { return SettingsProjectEditL10n.automatic }
        return models[member.environmentID]?.first { $0.id == selection.model && $0.providerInstanceID == selection.instanceID }?.displayName
            ?? selection.model
    }

    /// Where the folder browser opens: beside the project's folder for another one, inside it to move the project.
    static func browseStart(_ root: String, parent: Bool) -> String {
        let separator: Character = root.contains("\\") ? "\\" : "/"
        guard let folder = folder(root) else { return "~/" }
        guard parent, let cut = folder.lastIndex(of: separator) else { return folder.last == separator ? folder : folder + String(separator) }
        return String(folder[...cut])
    }

    func folderBrowser(for member: SettingsProjectOverviewMember, environment: SettingsProjectOverviewEnvironment) -> ProjectFolderBrowserViewModel {
        ProjectFolderBrowserViewModel(
            client: folders, environmentID: member.environmentID, isWindows: member.workspaceRoot.contains("\\"),
            canReadFiles: environment.canReadFilesystem, canWriteFiles: environment.canOperate, isConnected: environment.isConnected,
            pinnedDirectoryName: "", cloning: false
        )
    }

    /// Reads the records of the shown checkouts. A record on screen stays until its new one arrives.
    public func load(_ members: [SettingsProjectOverviewMember]) async {
        loadGeneration += 1
        let generation = loadGeneration
        for (environmentID, group) in Dictionary(grouping: members, by: \.environmentID).sorted(by: { $0.key < $1.key }) {
            let choices = await service.models(environmentID: environmentID)
            guard generation == loadGeneration else { return }
            models[environmentID] = choices
            do {
                let loaded = try await service.loadRecords(environmentID: environmentID)
                guard generation == loadGeneration else { return }
                loadErrors[environmentID] = nil
                // An edit that is still saving brings its own newer record.
                for member in group where !saving.contains(member.id) {
                    records[member.id] = loaded.first { $0.projectID == member.projectID }
                }
            } catch is CancellationError {
                return
            } catch {
                guard generation == loadGeneration else { return }
                loadErrors[environmentID] = Self.text(error)
            }
        }
    }

    public func clearError(_ member: SettingsProjectOverviewMember) { errors[member.id] = nil }

    @discardableResult
    public func save(_ patch: SettingsProjectPatch, member: SettingsProjectOverviewMember) async -> Bool {
        await edit(member) { _, _ in patch }
    }

    /// The icon belongs to the project a person sees, so it goes to every shown checkout, as its name does.
    @discardableResult
    public func saveIcon(_ icon: SettingsProjectIcon?, members: [SettingsProjectOverviewMember]) async -> Bool {
        var saved = !members.isEmpty
        for member in members where await !edit(member, { _, _ in .icon(icon) }) { saved = false }
        return saved
    }

    /// The host replaces the whole list, so an edit starts from the list the computer has now.
    @discardableResult
    public func saveScript(
        _ draft: SettingsProjectScriptDraft, editingID: String?, original: SettingsProjectScriptDraft? = nil, member: SettingsProjectOverviewMember
    ) async -> Bool {
        guard draft.isComplete else { return false }
        return await edit(member, fresh: true) { record, all in
            // A keyboard shortcut names an action by its ID alone, so a new one is unique on the whole computer (web allScriptIds).
            let taken = Set(all.flatMap { $0.scripts.map(\.id) + $0.memberRoots.flatMap(\.ownScriptIDs) })
            guard let next = SettingsProjectScriptEdits.upsert(
                draft, editingID: editingID, original: original, into: record.scripts, takenIDs: taken
            ) else {
                throw GoatCoreError.rpcFailure(message: SettingsProjectEditL10n.actionGone)
            }
            return .scripts(next)
        }
    }

    @discardableResult
    public func deleteScript(id: String, member: SettingsProjectOverviewMember) async -> Bool {
        await edit(member, fresh: true) { record, _ in .scripts(record.scripts.filter { $0.id != id }) }
    }

    @discardableResult
    public func addFolder(_ path: String, member: SettingsProjectOverviewMember) async -> Bool {
        guard let path = Self.folder(path) else { return false }
        return await edit(member, fresh: true) { record, _ in
            var roots = record.memberRoots
            // A project with one folder lists none. Its own folder leads the list it gets now.
            if roots.isEmpty {
                roots = [SettingsProjectMemberRoot(id: "", path: record.workspaceRoot, label: "", isPrimary: true)]
            }
            guard !roots.contains(where: { Self.folder($0.path) == path }) else {
                throw GoatCoreError.rpcFailure(message: SettingsProjectEditL10n.folderListed)
            }
            return .memberRoots(roots + [SettingsProjectMemberRoot(id: "", path: path, label: "")])
        }
    }

    @discardableResult
    public func removeFolder(id: String, member: SettingsProjectOverviewMember) async -> Bool {
        guard let shown = records[member.id]?.memberRoots.first(where: { $0.id == id }), !shown.isPrimary else { return false }
        return await edit(member, fresh: true) { record, _ in .memberRoots(record.memberRoots.filter { $0.id != id || $0.isPrimary }) }
    }

    /// Points the project at another folder. A task folder's own folder is its first member, so both move together. A folder that
    /// already is a member takes that place, and the old one stays a member, so both keep their own actions and secrets.
    @discardableResult
    public func changeProjectFolder(_ path: String, member: SettingsProjectOverviewMember) async -> Bool {
        guard let path = Self.folder(path) else { return false }
        return await edit(member, fresh: true) { record, _ in
            if Self.folder(record.workspaceRoot) == path { return nil }
            var roots = record.memberRoots
            if let index = roots.firstIndex(where: { Self.folder($0.path) == path }) {
                roots.insert(roots.remove(at: index), at: 0)
            } else if let index = roots.firstIndex(where: \.isPrimary) {
                roots[index].path = path
                roots.insert(roots.remove(at: index), at: 0)
            }
            for index in roots.indices { roots[index].isPrimary = index == 0 }
            return .workspaceRoot(path, memberRoots: roots)
        }
    }

    /// Saves one edit. `patch` returns nil when the computer already has what the person asked for.
    private func edit(
        _ member: SettingsProjectOverviewMember, fresh: Bool = false,
        _ patch: (_ record: SettingsProjectRecord, _ all: [SettingsProjectRecord]) throws -> SettingsProjectPatch?
    ) async -> Bool {
        guard saving.insert(member.id).inserted else { return false }
        errors[member.id] = nil
        defer { saving.remove(member.id) }
        do {
            let base: SettingsProjectRecord
            var all: [SettingsProjectRecord] = []
            if !fresh, let shown = records[member.id] {
                base = shown
            } else {
                all = try await service.loadRecords(environmentID: member.environmentID)
                guard let current = all.first(where: { $0.projectID == member.projectID }) else {
                    throw GoatCoreError.rpcFailure(message: SettingsProjectEditL10n.projectGone)
                }
                base = current
                records[member.id] = current
            }
            guard let change = try patch(base, all) else { return true }
            records[member.id] = try await service.save(environmentID: member.environmentID, projectID: member.projectID, patch: change)
        } catch is CancellationError {
            return false
        } catch {
            errors[member.id] = Self.text(error)
            return false
        }
        await onSaved()
        return true
    }

    /// The path without the slash a picker leaves at its end.
    private static func folder(_ path: String) -> String? {
        guard var path = path.trimmedNonEmpty else { return nil }
        while path.count > 1, path.hasSuffix("/") || (path.hasSuffix("\\") && !path.hasSuffix(":\\")) { path.removeLast() }
        return path
    }

    private static func text(_ error: any Error) -> String { SettingsHostErrorText.message(error) }
}
