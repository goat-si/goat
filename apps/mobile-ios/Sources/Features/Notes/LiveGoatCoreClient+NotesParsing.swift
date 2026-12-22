import Foundation

// MARK: - Notes Hub Capability Cache & Wire Parsers (`B18-ILP-03`)

/// Host-side standalone Notes RPC support (`notes.list` / `notes.read` / `notes.write`).
/// Deliberately decoupled from transient `phone_hello` arrival and connection scopes so a
/// delayed `phone_hello` never poisons the cache with `.connectionReadOnly` (C-Gate R1 P1 #1).
enum NotesHubHostRPCSupport: Sendable, Equatable {
    case supported
    case unsupported
}

enum NotesHubCapabilityRegistry {
    private final class EnvMapBox: NSObject {
        var supportByEnv: [String: NotesHubHostRPCSupport] = [:]
    }

    private final class Store: @unchecked Sendable {
        private let lock = NSLock()
        private let stateByClient = NSMapTable<LiveGoatCoreClient, EnvMapBox>.weakToStrongObjects()

        func setHostRPCSupport(_ support: NotesHubHostRPCSupport, client: LiveGoatCoreClient, environmentID: String) {
            lock.withLock {
                let box = stateByClient.object(forKey: client) ?? {
                    let created = EnvMapBox()
                    stateByClient.setObject(created, forKey: client)
                    return created
                }()
                box.supportByEnv[environmentID] = support
            }
        }

        func supportedEnvironmentIDs(client: LiveGoatCoreClient) -> [String] {
            lock.withLock {
                guard let map = stateByClient.object(forKey: client)?.supportByEnv else { return [] }
                return map.compactMap { $0.value == .supported ? $0.key : nil }
            }
        }

        func hostRPCSupport(client: LiveGoatCoreClient, environmentID: String) -> NotesHubHostRPCSupport? {
            lock.withLock {
                stateByClient.object(forKey: client)?.supportByEnv[environmentID]
            }
        }
    }

    private static let store = Store()

    static func setHostRPCSupport(_ support: NotesHubHostRPCSupport, client: LiveGoatCoreClient, environmentID: String) {
        store.setHostRPCSupport(support, client: client, environmentID: environmentID)
    }

    static func supportedEnvironmentIDs(client: LiveGoatCoreClient) -> [String] {
        store.supportedEnvironmentIDs(client: client)
    }

    static func hostRPCSupport(client: LiveGoatCoreClient, environmentID: String) -> NotesHubHostRPCSupport? {
        store.hostRPCSupport(client: client, environmentID: environmentID)
    }
}

extension LiveGoatCoreClient {
    static func parseNotesHubListResponse(
        rawJSON: String?,
        canOperate: Bool,
        accessState: NotesHubAccessState? = nil
    ) -> GoatNoteFeedSnapshot? {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return nil }
        let container = (root["result"] as? [String: Any])
            ?? (root["value"] as? [String: Any])
            ?? (root["notesList"] as? [String: Any])
            ?? root
        if parseNotesHubErrorMessage(container, defaultMessage: "") != nil {
            return nil
        }
        let rawNotes: [[String: Any]]
        if let notesArray = container["notes"] as? [[String: Any]] {
            rawNotes = notesArray
        } else if let itemsArray = container["items"] as? [[String: Any]] {
            rawNotes = itemsArray
        } else if container["truncated"] is Bool {
            // Host omitted an empty `notes` array (`skip_serializing_if`) on a valid `notes.list` reply.
            rawNotes = []
        } else {
            return nil
        }
        var rows: [NotesListRow] = []
        var seen = Set<String>()
        for entry in rawNotes {
            let rawPath = rawNoteEntryPath(entry)
            guard !rawPath.isEmpty else { continue }
            let folder = (entry["folder"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            if let row = makeNoteListRow(from: entry, rawPath: rawPath, folderPrefix: folder),
               seen.insert(row.path).inserted {
                rows.append(row)
            }
        }
        let truncated = (container["truncated"] as? Bool) ?? false
        let resolvedAccess: NotesHubAccessState = accessState ?? (canOperate ? .editable : .connectionReadOnly)
        return GoatNoteFeedSnapshot(
            notes: rows,
            truncated: truncated,
            canEdit: canOperate && resolvedAccess == .editable,
            canStartWork: canOperate,
            accessState: resolvedAccess
        )
    }

    static func parseNotesHubDocumentIfPresent(
        environmentID: String,
        fallbackPath: String,
        rawJSON: String?,
        fallbackBody: String? = nil,
        fallbackStatus: GoatNoteStatus? = nil
    ) -> GoatNoteDocument? {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return nil }
        let container = (root["result"] as? [String: Any])
            ?? (root["value"] as? [String: Any])
            ?? (root["note"] as? [String: Any])
            ?? root
        return parseNotesHubDocumentObject(
            environmentID: environmentID,
            fallbackPath: fallbackPath,
            obj: container,
            fallbackBody: fallbackBody,
            fallbackStatus: fallbackStatus
        )
    }

    /// Extracts a structured error message from a JSON `NoteError` or `NoteConflictError` payload,
    /// returning `nil` for non-error responses (`packages/contracts/src/notes.ts:280-296`).
    static func parseNotesHubErrorMessage(
        _ obj: [String: Any],
        defaultMessage: String
    ) -> String? {
        let isNoteError = (obj["_tag"] as? String) == "NoteError"
            || (obj["error"] as? String) == "NoteError"
        let isConflict = isNoteConflictPayload(obj)
        guard isNoteError || isConflict else { return nil }
        let msg = (obj["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        if let msg, !msg.isEmpty { return msg }
        let reason = (obj["reason"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !reason.isEmpty {
            return "\(defaultMessage) (\(reason))."
        }
        return defaultMessage
    }

    static func parseNotesHubDocumentObject(
        environmentID: String,
        fallbackPath: String,
        obj: [String: Any],
        fallbackBody: String? = nil,
        fallbackStatus: GoatNoteStatus? = nil
    ) -> GoatNoteDocument? {
        // Never misparse a structured `NoteError` / `NoteConflictError` envelope (which carries `path`)
        // as a valid empty note document (`packages/contracts/src/notes.ts:280-296`).
        if parseNotesHubErrorMessage(obj, defaultMessage: "") != nil {
            return nil
        }
        let hasSignal = obj["body"] != nil
            || obj["contents"] != nil
            || obj["content"] != nil
            || obj["revision"] != nil
            || obj["path"] != nil
        guard hasSignal else { return nil }
        let resolvedPath = (obj["path"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let path = (resolvedPath?.isEmpty == false ? resolvedPath! : fallbackPath)
        let body = (obj["body"] as? String)
            ?? (obj["contents"] as? String)
            ?? (obj["content"] as? String)
            ?? fallbackBody
            ?? ""
        let title = (obj["title"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            ?? GoatNoteDocument.defaultTitle(forPath: path)
        let status = (obj["status"] as? String).map(GoatNoteStatus.init(wire:))
            ?? fallbackStatus
            ?? .idea
        let pinned = (obj["pinned"] as? Bool) ?? false
        let revision = (obj["revision"] as? String) ?? (obj["version"] as? String)
        let updatedAt = obj["updatedAt"] as? String
        return GoatNoteDocument(
            environmentID: environmentID,
            path: path,
            title: title,
            body: body,
            status: status,
            pinned: pinned,
            revision: revision,
            updatedAt: updatedAt,
            threads: GoatNoteThreadLink.parseList(obj["threads"])
        )
    }

    static func parseNotesWorkTargets(
        rawJSON: String?,
        hubEnvID: String,
        hubLabel: String,
        allModels: [String: NewTaskEnvironmentModels]
    ) -> GoatNoteWorkTargetsSnapshot? {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return nil }
        let container = (root["result"] as? [String: Any])
            ?? (root["value"] as? [String: Any])
            ?? root
        guard let hubObj = container["hub"] as? [String: Any],
              let rawHubProjects = hubObj["projects"] as? [[String: Any]] else {
            return nil
        }
        var hosts: [GoatNoteWorkHost] = [
            GoatNoteWorkHost(id: hubEnvID, label: NotesL10n.thisHubLabel(hubLabel), isHub: true),
        ]
        var projectsByHost: [String: [GoatNoteWorkProject]] = [:]
        projectsByHost[hubEnvID] = rawHubProjects.compactMap { entry in
            guard let id = (entry["projectId"] as? String) ?? (entry["id"] as? String), !id.isEmpty else { return nil }
            let rootPath = (entry["workspaceRoot"] as? String) ?? (entry["path"] as? String) ?? ""
            let title = (entry["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? id
            return GoatNoteWorkProject(id: id, environmentID: hubEnvID, title: title, workspaceRoot: rootPath)
        }
        for hostEntry in (container["hosts"] as? [[String: Any]]) ?? [] {
            guard let hostID = (hostEntry["host"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !hostID.isEmpty, hostID != hubEnvID else { continue }
            let label = (hostEntry["label"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? hostID
            hosts.append(GoatNoteWorkHost(id: hostID, label: label, isHub: false))
            projectsByHost[hostID] = []
        }
        var modelsByHost: [String: [GoatNoteWorkModelOption]] = [:]
        for host in hosts {
            let catalog = allModels[host.id]
            modelsByHost[host.id] = (catalog?.models ?? []).map {
                GoatNoteWorkModelOption(id: $0.id, label: $0.displayName, providerLabel: $0.providerLabel)
            }
        }
        return GoatNoteWorkTargetsSnapshot(hosts: hosts, projectsByHost: projectsByHost, modelsByHost: modelsByHost)
    }

    static func parseNotesWorkTargetProjects(
        rawJSON: String?,
        hostID: String
    ) -> [GoatNoteWorkProject]? {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return nil }
        let container = (root["result"] as? [String: Any])
            ?? (root["value"] as? [String: Any])
            ?? root
        guard let rawProjects = container["projects"] as? [[String: Any]] else { return nil }
        return rawProjects.compactMap { entry in
            let path = (entry["path"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                ?? (entry["workspaceRoot"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                ?? ""
            guard !path.isEmpty else { return nil }
            let id = (entry["projectId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                ?? (entry["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                ?? path
            let title = (entry["title"] as? String).flatMap { $0.isEmpty ? nil : $0 }
                ?? path.split(separator: "/").last.map(String.init)
                ?? path
            return GoatNoteWorkProject(id: id, environmentID: hostID, title: title, workspaceRoot: path)
        }
    }

    static func isNoteConflictPayload(_ obj: [String: Any]) -> Bool {
        if (obj["_tag"] as? String) == "NoteConflictError" { return true }
        if (obj["error"] as? String) == "NoteConflictError" { return true }
        if (obj["conflict"] as? Bool) == true { return true }
        return false
    }

    static func isNoteConflictError(_ error: any Error) -> Bool {
        if let structured = error as? LiveStructuredRPCError {
            let reason = structured.reason.lowercased()
            if reason == "conflict" || reason == "note_conflict" || reason == "changed_on_disk" || reason == "exists" {
                return true
            }
        }
        let lower = error.localizedDescription.lowercased()
        return lower.contains("noteconflicterror") || lower.contains("changed on the hub") || lower.contains("changed_on_disk")
    }

    static func isUnsupportedNotesRPCError(_ error: any Error) -> Bool {
        if let structured = error as? LiveStructuredRPCError {
            let reason = structured.reason.lowercased()
            let msg = structured.message.lowercased()
            if reason == "bad_frame"
                || reason == "unsupported"
                || reason == "unknown_method"
                || reason == "method_not_found"
                || reason == "not_implemented"
                || reason == "wire_collision" {
                return true
            }
            if (reason == "invalid_request" || reason == "invalid_params")
                && (msg.contains("not a valid client frame")
                    || msg.contains("unknown variant")
                    || msg.contains("unknown method")
                    || msg.contains("method not found")
                    || msg.contains("not supported")
                    || msg.contains("missing field `botid`")) {
                return true
            }
            return msg.contains("not a valid client frame")
                || msg.contains("unknown variant")
                || msg.contains("unknown method")
                || msg.contains("method not found")
                || msg.contains("not supported")
        }
        let desc = error.localizedDescription.lowercased()
        return desc.contains("not a valid client frame")
            || desc.contains("unknown variant")
            || desc.contains("unknown method")
            || desc.contains("method not found")
    }

    static func unwrapNotesRPCError(_ error: any Error) -> any Error {
        if let structured = error as? LiveStructuredRPCError {
            return GoatCoreError.rpcFailure(message: structured.message)
        }
        return error
    }

    static func rawNoteEntryPath(_ item: [String: Any]) -> String {
        ((item["path"] as? String) ?? (item["relativePath"] as? String) ?? (item["name"] as? String) ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func makeNoteListRow(
        from item: [String: Any],
        rawPath: String,
        folderPrefix: String?
    ) -> NotesListRow? {
        let normalizedPath: String = {
            if let folderPrefix, !folderPrefix.isEmpty, !rawPath.contains("/") {
                return "\(folderPrefix)/\(rawPath)"
            }
            return rawPath
        }()
        guard normalizedPath.hasSuffix(".md") else { return nil }
        let parts = normalizedPath.split(separator: "/").map(String.init)
        guard parts.count == 1 || parts.count == 2 else { return nil }
        let fileName = parts.last ?? normalizedPath
        let stem = fileName.hasSuffix(".md") ? String(fileName.dropLast(3)) : fileName
        guard !stem.isEmpty, !fileName.hasPrefix(".") else { return nil }
        let title = (item["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? stem
        let folder = parts.count > 1 ? parts.dropLast().joined(separator: "/") : nil
        let status = GoatNoteStatus(wire: item["status"] as? String).label
        let preview = (item["preview"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        let pinned = (item["pinned"] as? Bool) ?? false
        return NotesListRow(
            path: normalizedPath,
            title: title,
            preview: preview,
            folder: folder,
            status: status,
            pinned: pinned,
            sync: .synced
        )
    }

    static func parseNoteDocument(
        environmentID: String,
        path: String,
        rawJSON: String?
    ) -> GoatNoteDocument {
        let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) ?? [:]
        let fileObj = (root["workspaceFile"] as? [String: Any])
            ?? (root["note"] as? [String: Any])
            ?? root
        let body = (fileObj["contents"] as? String)
            ?? (fileObj["content"] as? String)
            ?? (fileObj["body"] as? String)
            ?? ""
        let title = (fileObj["title"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            ?? GoatNoteDocument.defaultTitle(forPath: path)
        let status = GoatNoteStatus(wire: fileObj["status"] as? String)
        let pinned = (fileObj["pinned"] as? Bool) ?? false
        let revision = (fileObj["version"] as? String)
            ?? (fileObj["revision"] as? String)
        let updatedAt = fileObj["updatedAt"] as? String
        return GoatNoteDocument(
            environmentID: environmentID,
            path: path,
            title: title,
            body: body,
            status: status,
            pinned: pinned,
            revision: revision,
            updatedAt: updatedAt,
            threads: GoatNoteThreadLink.parseList(fileObj["threads"])
        )
    }
}
