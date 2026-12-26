import Foundation

/// The messages that wait for a worktree, in the order they would run.
struct WaitingMessages: Equatable, Sendable {
    var inputIDs: [String]
    var text: String
    var attachments: [ThreadMessageAttachment]
    var title: String
    var projectID: String
    var projectRoot: String?
}

/// A `start_thread` command, ready to be sent, and sent again unchanged.
struct LocalThreadStart: Codable, Equatable, Sendable {
    let commandID: String
    let paramsJSON: String
    let transportEnvironmentID: String
    let ownerEnvironmentID: String

    init(commandID: String = UUID().uuidString, paramsJSON: String, transportEnvironmentID: String, ownerEnvironmentID: String) {
        self.commandID = commandID
        self.paramsJSON = paramsJSON
        self.transportEnvironmentID = transportEnvironmentID
        self.ownerEnvironmentID = ownerEnvironmentID
    }
}

/// The machine answered and started nothing.
struct LocalThreadRefusal: Error {
    let message: String
    /// The thread's own machine was not reached this time, which says nothing about an earlier try.
    var isUnreachable = false
}

extension LiveGoatCoreClient {
    /// Builds the command from what the machine holds of the messages: their context records, and the account and model of
    /// their thread.
    func prepareLocalThread(
        _ waiting: WaitingMessages, from threadID: String, machineID: String?, owner: GoatThreadRef, configuration: ComposerConfiguration
    ) async throws -> LocalThreadStart {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        let ownerID = target.remoteMachineNodeID ?? target.logicalEnvironmentID
        guard !configuration.modelID.isEmpty, configuration.modelID != "default",
              let instance = configuration.providerInstanceID?.feedTrimmedNonEmpty
                ?? frames.catalog.providerInstanceID(forModelID: configuration.modelID, environmentID: ownerID) else {
            throw GoatCoreError.rpcFailure(message: ThreadConversationL10n.localThreadNotStarted)
        }
        var selection: [String: Any] = ["instanceId": instance, "model": configuration.modelID]
        if !configuration.optionSelections.isEmpty {
            selection["options"] = configuration.optionSelections.map { option -> [String: Any] in
                switch option.value {
                case .string(let value): ["id": option.id, "value": value]
                case .bool(let value): ["id": option.id, "value": value]
                }
            }
        }
        var params: [String: Any] = [
            "kind": "user", "runtimeMode": configuration.runtimeMode.rawValue, "interactionMode": configuration.interactionMode.rawValue,
            "modelSelection": selection, "workspaceStrategy": ["type": "root"],
        ]
        if !waiting.text.isEmpty { params["text"] = waiting.text }
        if !waiting.title.isEmpty { params["title"] = waiting.title }
        // The machine knows the folder of its project.
        StartThreadPlace(projectID: waiting.projectID, cwd: waiting.projectID.isEmpty ? waiting.projectRoot : nil).apply(to: &params)
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        params = try await placedStart(params, transportEnvironmentID: target.transportEnvironmentID) ?? params
        let records = contextRecords(of: waiting.inputIDs, scopedThreadID: target.cacheScopedID)
        if !records.isEmpty { params["contextRecords"] = records }
        let files = try await sendAgain(waiting.attachments, of: owner, to: target.transportEnvironmentID)
        if !files.isEmpty { params["attachments"] = files }
        return LocalThreadStart(
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params), transportEnvironmentID: target.transportEnvironmentID,
            ownerEnvironmentID: ownerID
        )
    }

    func startLocalThread(_ start: LocalThreadStart) async throws -> GoatThreadRef {
        let raw: String?
        do {
            raw = try await performCanonicalRPCWithStructuredError(
                environmentID: start.transportEnvironmentID, method: "start_thread", paramsJSON: start.paramsJSON, clientRequestID: start.commandID
            )
        } catch let error as LiveStructuredRPCError {
            let text = "\(error.reason) \(error.message)".lowercased()
            let mayHaveStarted = ["unknown_outcome", "no_answer", "timeout", "timed out", "already used"].contains { text.contains($0) }
            if mayHaveStarted { throw GoatCoreError.rpcFailure(message: error.message) }
            let isUnreachable = ["not_available", "remote_unreachable", "peer_unreachable"].contains { text.contains($0) }
            throw LocalThreadRefusal(message: error.message, isUnreachable: isUnreachable)
        }
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let value = (root["value"] as? [String: Any]) ?? root
        guard let id = ((value["threadId"] as? String) ?? ((value["thread"] as? [String: Any])?["id"] as? String))?.feedTrimmedNonEmpty else {
            throw GoatCoreError.rpcFailure(message: ThreadConversationL10n.localThreadNotStarted)
        }
        notifyWorkspaceChanged()
        return GoatThreadRef(environmentId: start.ownerEnvironmentID, threadId: id)
    }

    /// Apps, tabs and threads the messages mention. Their text holds only a reference to them.
    private func contextRecords(of inputIDs: [String], scopedThreadID: String) -> [[String: Any]] {
        let lines = historyPages.cachedParsedPage(scopedThreadID: scopedThreadID)?.lines ?? []
        let byInput = LiveGoatCoreClientProjections.collectContextRecordsByInputID(from: lines)
        var seen: Set<String> = []
        return inputIDs.flatMap { byInput[$0] ?? [] }.filter { record in
            (record["mentionId"] as? String).map { seen.insert($0).inserted } ?? true
        }
    }

    /// A file of a sent message belongs to its thread on the machine, so the new thread needs its own copy.
    private func sendAgain(
        _ attachments: [ThreadMessageAttachment], of thread: GoatThreadRef, to environmentID: String
    ) async throws -> [[String: Any]] {
        guard !attachments.isEmpty else { return [] }
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("goat-work-locally-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        var sent: [[String: Any]] = []
        for (index, attachment) in attachments.enumerated() {
            let data = try await loadSentAttachment(thread: thread, attachment: attachment)
            let place = folder.appendingPathComponent("\(index)", isDirectory: true)
            try FileManager.default.createDirectory(at: place, withIntermediateDirectories: true)
            let name = (attachment.name as NSString).lastPathComponent
            let file = place.appendingPathComponent(["", "/", ".", ".."].contains(name) ? "file" : name)
            try data.write(to: file)
            let item = ComposerAttachmentItem(
                id: UUID().uuidString, fileName: attachment.name, mimeType: attachment.mimeType,
                sizeLabel: ByteCountFormatter.string(fromByteCount: Int64(data.count), countStyle: .file), localURI: file.absoluteString
            )
            let uploaded = try await uploadComposerAttachment(transportEnvironmentID: environmentID, threadID: nil, attachment: item, progress: { _ in })
            sent.append(uploaded.metadata.wireDictionary())
        }
        return sent
    }
}
