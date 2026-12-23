import Foundation

/// The host calls behind editing a project (Settings > Project overview).
public protocol SettingsProjectEditing: Sendable {
    /// Every project of the computer, read now.
    func loadRecords(environmentID: String) async throws -> [SettingsProjectRecord]
    func save(environmentID: String, projectID: String, patch: SettingsProjectPatch) async throws -> SettingsProjectRecord
    func models(environmentID: String) async -> [ComposerModelOption]
}

struct LiveSettingsProjectEditing: SettingsProjectEditing {
    let client: any GoatCoreClientProtocol

    func loadRecords(environmentID: String) async throws -> [SettingsProjectRecord] {
        try await mobileLiveClient(client).readProjectRecords(environmentID: environmentID)
    }

    func save(environmentID: String, projectID: String, patch: SettingsProjectPatch) async throws -> SettingsProjectRecord {
        try await mobileLiveClient(client).saveProjectRecord(environmentID: environmentID, projectID: projectID, patch: patch)
    }

    func models(environmentID: String) async -> [ComposerModelOption] {
        guard let live = try? await mobileLiveClient(client) else { return [] }
        return live.frames.catalog.liveModelsByEnvironment()[environmentID]?.models ?? []
    }
}

/// One answer, delivered once, whichever of the frame, the timeout and a cancel comes first.
private final class ProjectReadAnswer: @unchecked Sendable {
    private let lock = NSLock()
    private var result: Result<[SettingsProjectRecord], any Error>?
    private var waiter: CheckedContinuation<[SettingsProjectRecord], any Error>?

    func finish(_ next: Result<[SettingsProjectRecord], any Error>) {
        let waiting: CheckedContinuation<[SettingsProjectRecord], any Error>? = lock.withLock {
            guard result == nil else { return nil }
            result = next
            defer { waiter = nil }
            return waiter
        }
        waiting?.resume(with: next)
    }

    func wait() async throws -> [SettingsProjectRecord] {
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                let ready: Result<[SettingsProjectRecord], any Error>? = lock.withLock {
                    if result == nil { waiter = continuation }
                    return result
                }
                if let ready { continuation.resume(with: ready) }
            }
        } onCancel: { finish(.failure(CancellationError())) }
    }
}

extension LiveGoatCoreClient {
    /// The projects with every field. The catalog keeps only what lists need, and the host has no read call for a project, so
    /// this subscribes, takes the first frame and unsubscribes.
    func readProjectRecords(environmentID: String, timeout: Duration = .seconds(15)) async throws -> [SettingsProjectRecord] {
        let envID = try requireExplicitEnvironmentID(environmentID)
        let socketID = try requireAttachedSocket(for: envID)
        let subID = "project-records-\(UUID().uuidString.lowercased())"
        let answer = ProjectReadAnswer()
        LiveSubscriptionHub.shared.register(
            client: self, environmentID: envID, subID: subID, acceptedFrameTypes: ["projects", "error"]
        ) { _, frameType, root, _ in
            // A frame without a subId goes to every listener.
            guard root["subId"] as? String == subID else { return }
            if frameType == "projects", let records = SettingsProjectRecord.list(from: root) {
                answer.finish(.success(records))
            } else {
                answer.finish(.failure(GoatCoreError.rpcFailure(message: root["message"] as? String ?? "The computer did not return its projects.")))
            }
        }
        defer {
            LiveSubscriptionHub.shared.unregister(subID: subID)
            if isCurrentSocket(environmentID: envID, socketID: socketID) {
                try? bridge.sendRawText(socketID: socketID, text: LiveGoatCoreClientProjections.encodeJSON(["type": "unsubscribe", "subId": subID]))
            }
        }
        try bridge.sendRawText(
            socketID: socketID, text: LiveGoatCoreClientProjections.encodeJSON(["type": "subscribe_projects", "subId": subID])
        )
        let expiry = Task {
            try await Task.sleep(for: timeout)
            answer.finish(.failure(GoatCoreError.rpcFailure(message: "The computer did not return its projects. Try again.")))
        }
        defer { expiry.cancel() }
        return try await answer.wait()
    }

    func saveProjectRecord(environmentID: String, projectID: String, patch: SettingsProjectPatch) async throws -> SettingsProjectRecord {
        let envID = try requireExplicitEnvironmentID(environmentID)
        var fields = patch.wireFields
        fields["projectId"] = projectID
        let raw = try await performCanonicalRPC(
            environmentID: envID, method: "update_project",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(fields), clientRequestID: UUID().uuidString
        )
        guard let object = LiveGoatCoreClientProjections.parseJSONObject(raw)?["project"] as? [String: Any],
              let record = SettingsProjectRecord.parse(object), record.projectID == projectID else {
            throw GoatCoreError.rpcFailure(message: "The computer did not confirm the project change.")
        }
        cacheProjectRecord(record, environmentID: envID)
        return record
    }

    /// Shows the saved values at once. The host's next projects frame carries the same ones.
    private func cacheProjectRecord(_ record: SettingsProjectRecord, environmentID: String) {
        frames.botSettings.runtimeStore.setProjectScripts(
            environmentID: environmentID, projectID: record.projectID,
            scripts: record.scripts.map { LiveProjectScriptRecord(id: $0.id, name: $0.name, command: $0.command) }
        )
        if let old = frames.catalog.liveProjects(environmentID: environmentID).first(where: { $0.id == record.projectID }) {
            frames.catalog.upsertProject(LiveProjectDetail(
                id: old.id, environmentID: old.environmentID, title: old.title, workspaceRoot: record.workspaceRoot,
                repositoryIdentity: old.repositoryIdentity, isPinned: old.isPinned, isArchived: old.isArchived,
                isScratch: old.isScratch, isGitRepository: old.isGitRepository, defaultModelID: record.defaultModel?.model,
                threadEnvMode: record.threadEnvMode, submoduleMode: old.submoduleMode, hasCustomTitle: old.hasCustomTitle,
                repositoryActionsEnabled: record.repositoryActionsEnabled
            ))
        }
        notifyWorkspaceChanged()
    }
}
