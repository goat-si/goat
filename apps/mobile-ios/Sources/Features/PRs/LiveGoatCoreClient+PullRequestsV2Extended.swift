import Foundation

/// Live RPC wiring & JSON decoders for phone-allowed PR candidate pickers
/// (`pull_request_assignee_candidates`, `pull_request_set_assignees`, `pull_request_base_candidates`,
/// `pull_request_milestone_candidates`, `pull_request_set_milestone`), workflow runs
/// (`pull_request_workflow_runs`), deployments (`pull_request_deployments`), and related PR actions
/// (`U-P0-4`, `U-P1-2`).
extension LiveGoatCoreClient: PullRequestExtendedOperationsProviding {
    // MARK: - Pure Decoders

    static func parsePullRequestAssigneeCandidates(
        _ root: [String: Any]
    ) -> PullRequestAssigneeCandidatesResult {
        let container = (root["pullRequestAssigneeCandidates"] as? [String: Any]) ?? root
        let arr = (container["candidates"] as? [[String: Any]]) ?? []
        let items: [PullRequestAssigneeCandidateItem] = arr.compactMap { row in
            guard let id = row["id"] as? String, !id.isEmpty,
                  let login = row["login"] as? String, !login.isEmpty else { return nil }
            return PullRequestAssigneeCandidateItem(
                id: id,
                login: login,
                name: (row["name"] as? String).flatMap { $0.isEmpty ? nil : $0 },
                avatarUrl: (row["avatarUrl"] as? String).flatMap { $0.isEmpty ? nil : $0 },
                isAssigned: (row["isAssigned"] as? Bool) ?? false
            )
        }
        return PullRequestAssigneeCandidatesResult(
            candidates: items,
            truncated: (container["truncated"] as? Bool) ?? false
        )
    }

    static func parsePullRequestBaseCandidates(
        _ root: [String: Any]
    ) -> PullRequestBaseCandidatesResult {
        if let arr = root["pullRequestBaseCandidates"] as? [String] {
            let clean = arr.filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
            return PullRequestBaseCandidatesResult(branches: clean.uniqued(by: { $0.utf8.elementsEqual($1.utf8) }), truncated: clean.count >= 100)
        }
        let container = (root["pullRequestBaseCandidates"] as? [String: Any]) ?? root
        let arr = (container["candidates"] as? [String]) ?? (container["branches"] as? [String]) ?? []
        let clean = arr.filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        let truncated = (container["truncated"] as? Bool) ?? (clean.count >= 100)
        return PullRequestBaseCandidatesResult(branches: clean.uniqued(by: { $0.utf8.elementsEqual($1.utf8) }), truncated: truncated)
    }

    static func parsePullRequestMilestoneCandidates(
        _ root: [String: Any]
    ) -> PullRequestMilestoneCandidatesResult {
        let container = (root["pullRequestMilestoneCandidates"] as? [String: Any]) ?? root
        let arr = (container["candidates"] as? [[String: Any]]) ?? []
        let items: [PullRequestMilestoneCandidateItem] = arr.compactMap { row in
            let number = (row["number"] as? Int)
                ?? Int(LiveGoatCoreClientProjections.uint64Value(row["number"]) ?? 0)
            guard number > 0,
                  let title = row["title"] as? String, !title.isEmpty else { return nil }
            return PullRequestMilestoneCandidateItem(
                number: number,
                title: title,
                description: (row["description"] as? String).flatMap { $0.isEmpty ? nil : $0 },
                dueOn: (row["dueOn"] as? String).flatMap { $0.isEmpty ? nil : $0 },
                isCurrent: (row["isCurrent"] as? Bool) ?? false
            )
        }
        return PullRequestMilestoneCandidatesResult(
            candidates: items,
            truncated: (container["truncated"] as? Bool) ?? false
        )
    }

    static func parsePullRequestWorkflowRuns(
        _ root: [String: Any]
    ) -> PullRequestWorkflowRunsResult {
        let container = (root["pullRequestWorkflowRuns"] as? [String: Any]) ?? root
        let rawRuns = (container["runs"] as? [[String: Any]]) ?? []
        let runs: [PullRequestWorkflowRunItem] = rawRuns.compactMap { row in
            guard let id = LiveGoatCoreClientProjections.uint64Value(row["id"]), id > 0 else { return nil }
            let runNumber = (row["runNumber"] as? Int)
                ?? Int(LiveGoatCoreClientProjections.uint64Value(row["runNumber"]) ?? 0)
            let attempt = (row["attempt"] as? Int)
                ?? Int(LiveGoatCoreClientProjections.uint64Value(row["attempt"]) ?? 1)
            return PullRequestWorkflowRunItem(
                id: id,
                name: (row["name"] as? String) ?? GoatL10n.sourceText("Workflow #\(runNumber)"),
                runNumber: runNumber,
                attempt: max(1, attempt),
                status: (row["status"] as? String) ?? "unknown",
                conclusion: (row["conclusion"] as? String).flatMap { $0.isEmpty ? nil : $0 },
                event: (row["event"] as? String) ?? "pull_request",
                startedAt: (row["startedAt"] as? String).flatMap { $0.isEmpty ? nil : $0 },
                updatedAt: (row["updatedAt"] as? String).flatMap { $0.isEmpty ? nil : $0 },
                url: (row["url"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            )
        }

        let rawJobs = (container["jobs"] as? [[String: Any]]) ?? []
        let jobs: [PullRequestWorkflowJobItem] = rawJobs.compactMap { row in
            guard let id = LiveGoatCoreClientProjections.uint64Value(row["id"]), id > 0 else { return nil }
            return PullRequestWorkflowJobItem(
                id: id,
                name: (row["name"] as? String) ?? GoatL10n.sourceText("Job \(id)"),
                status: (row["status"] as? String) ?? "unknown",
                conclusion: (row["conclusion"] as? String).flatMap { $0.isEmpty ? nil : $0 },
                startedAt: (row["startedAt"] as? String).flatMap { $0.isEmpty ? nil : $0 },
                completedAt: (row["completedAt"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            )
        }

        let rawWorkflows = (container["workflows"] as? [[String: Any]]) ?? []
        let workflows: [PullRequestDispatchWorkflowItem] = rawWorkflows.compactMap { row in
            guard let id = LiveGoatCoreClientProjections.uint64Value(row["id"]), id > 0,
                  let name = row["name"] as? String, !name.isEmpty else { return nil }
            let rawInputs = (row["inputs"] as? [[String: Any]]) ?? []
            let inputs: [PullRequestDispatchWorkflowInputItem] = rawInputs.compactMap { inputRow in
                guard let inputName = inputRow["name"] as? String, !inputName.isEmpty else { return nil }
                return PullRequestDispatchWorkflowInputItem(
                    name: inputName,
                    description: (inputRow["description"] as? String) ?? "",
                    kind: (inputRow["type"] as? String) ?? "string",
                    required: (inputRow["required"] as? Bool) ?? false,
                    defaultValue: inputRow["defaultValue"] as? String,
                    options: inputRow["options"] as? [String]
                )
            }
            return PullRequestDispatchWorkflowItem(id: id, name: name, inputs: inputs)
        }

        return PullRequestWorkflowRunsResult(
            runs: runs,
            jobs: jobs,
            truncated: (container["truncated"] as? Bool) ?? false,
            workflows: workflows
        )
    }

    static func parsePullRequestDeployments(
        _ root: [String: Any]
    ) -> PullRequestDeploymentsResult {
        let container = (root["pullRequestDeployments"] as? [String: Any]) ?? root
        let headSha = (container["headSha"] as? String) ?? ""
        let rawDeployments = (container["deployments"] as? [[String: Any]]) ?? []
        let deployments: [PullRequestDeploymentItem] = rawDeployments.compactMap { row in
            guard let id = LiveGoatCoreClientProjections.uint64Value(row["id"]), id > 0,
                  let env = row["environment"] as? String, !env.isEmpty else { return nil }
            return PullRequestDeploymentItem(
                id: id,
                environment: env,
                state: (row["state"] as? String).flatMap { $0.isEmpty ? nil : $0 },
                environmentUrl: (row["environmentUrl"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            )
        }

        let rawReviews = (container["pendingReviews"] as? [[String: Any]]) ?? []
        let pendingReviews: [PullRequestPendingDeploymentReviewItem] = rawReviews.compactMap { row in
            guard let runId = LiveGoatCoreClientProjections.uint64Value(row["runId"]), runId > 0 else { return nil }
            let rawEnvs = (row["environments"] as? [[String: Any]]) ?? []
            let envs: [PullRequestDeploymentEnvironmentItem] = rawEnvs.compactMap { envRow in
                guard let envId = LiveGoatCoreClientProjections.uint64Value(envRow["id"]), envId > 0,
                      let name = envRow["name"] as? String, !name.isEmpty else { return nil }
                return PullRequestDeploymentEnvironmentItem(id: envId, name: name)
            }
            guard !envs.isEmpty else { return nil }
            return PullRequestPendingDeploymentReviewItem(
                runId: runId,
                environments: envs,
                canApprove: (row["canApprove"] as? Bool) ?? false
            )
        }

        return PullRequestDeploymentsResult(
            headSha: headSha,
            deployments: deployments,
            pendingReviews: pendingReviews,
            truncated: (container["truncated"] as? Bool) ?? false
        )
    }

    static func parsePullRequestExtendedCapabilities(
        capabilitiesRoot: [String: Any]?,
        detailRoot: [String: Any]?,
        scopeCanWrite: Bool
    ) -> PullRequestExtendedCapabilities {
        let container = (capabilitiesRoot?["pullRequestCapabilities"] as? [String: Any])
            ?? (capabilitiesRoot?["capabilities"] != nil ? capabilitiesRoot : nil)
        let capsObj = container?["capabilities"] as? [String: Any]
        let viewerObj = container?["viewerPermissions"] as? [String: Any]
        let hostActions = Set(((capsObj?["actions"] as? [String]) ?? []).map { $0.lowercased() })
        let viewerActions = (viewerObj?["actions"] as? [String]).map { Set($0.map { $0.lowercased() }) }
        let effectiveActions = viewerActions.map { hostActions.intersection($0) } ?? hostActions

        let canAssignees = scopeCanWrite
            && ((capsObj?["assignees"] as? Bool) ?? false)
            && ((viewerObj?["assignees"] as? Bool) ?? false)
        let canMilestone = scopeCanWrite
            && ((capsObj?["milestone"] as? Bool) ?? false)
            && ((viewerObj?["milestone"] as? Bool) ?? false)
        let editObj = capsObj?["edit"] as? [String: Any]
        let canEditBase = scopeCanWrite
            && ((editObj?["changeRequest"] as? Bool) ?? false)
            && ((viewerObj?["editChangeRequest"] as? Bool) ?? false)
            && effectiveActions.contains("approve-workflows")
        let supportsWorkflows = (capsObj?["workflowRuns"] as? Bool) ?? false

        let detailObj = (detailRoot?["pullRequestDetail"] as? [String: Any])
            ?? (detailRoot?["pullRequest"] as? [String: Any])
            ?? detailRoot
        let rawAssignees = (detailObj?["assignees"] as? [[String: Any]]) ?? []
        let currentAssignees: [PullRequestActor] = rawAssignees.compactMap { row in
            guard let login = row["login"] as? String, !login.isEmpty else { return nil }
            return PullRequestActor(
                login: login,
                name: (row["name"] as? String).flatMap { $0.isEmpty ? nil : $0 },
                avatarUrl: (row["avatarUrl"] as? String).flatMap { $0.isEmpty ? nil : $0 },
                isBot: (row["isBot"] as? Bool) ?? false
            )
        }
        let currentMilestone: PullRequestMilestoneCandidateItem? = {
            guard let msObj = detailObj?["milestone"] as? [String: Any] else { return nil }
            let inner = (msObj["current"] as? [String: Any]) ?? msObj
            let num = (inner["number"] as? Int)
                ?? Int(LiveGoatCoreClientProjections.uint64Value(inner["number"]) ?? 0)
            guard num > 0, let title = inner["title"] as? String, !title.isEmpty else { return nil }
            return PullRequestMilestoneCandidateItem(
                number: num,
                title: title,
                description: inner["description"] as? String,
                dueOn: inner["dueOn"] as? String,
                isCurrent: true
            )
        }()

        return PullRequestExtendedCapabilities(
            canEditAssignees: canAssignees,
            canEditMilestone: canMilestone,
            canEditBaseBranch: canEditBase,
            supportsWorkflowRuns: supportsWorkflows,
            canCancelWorkflowRun: scopeCanWrite && effectiveActions.contains("cancel-workflow-run"),
            canRerunFailedChecks: scopeCanWrite && effectiveActions.contains("rerun-failed-checks"),
            canApproveDeployment: scopeCanWrite && effectiveActions.contains("approve-deployment"),
            canRejectDeployment: scopeCanWrite && effectiveActions.contains("reject-deployment"),
            currentAssignees: currentAssignees,
            currentMilestone: currentMilestone
        )
    }

    // MARK: - Live RPCs

    private static let maxJSSafeUInt64: UInt64 = 9_007_199_254_740_991

    private static func clampUTF16(_ value: String, maxUnits: Int) -> String {
        guard value.utf16.count > maxUnits else { return value }
        var end = value.startIndex
        var count = 0
        for ch in value {
            let len = ch.utf16.count
            if count + len > maxUnits { break }
            count += len
            end = value.index(after: end)
        }
        return String(value[..<end])
    }

    private static func sanitizeCandidateQuery(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let withoutControl = String(raw.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) })
        let trimmed = withoutControl.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let clamped = clampUTF16(trimmed, maxUnits: 100).trimmingCharacters(in: .whitespacesAndNewlines)
        return clamped.isEmpty ? nil : clamped
    }

    private static func sanitizedExpectedAccountID(_ raw: String?) -> String? {
        guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines),
              !trimmed.isEmpty,
              trimmed.utf16.count <= 512,
              !trimmed.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }) else {
            return nil
        }
        return trimmed
    }

    private static func attachingExpectedAccountID(
        _ input: [String: Any],
        from target: GoatPullRequestTarget
    ) -> [String: Any] {
        guard let accountID = sanitizedExpectedAccountID(target.expectedAccountId) else { return input }
        var copy = input
        copy["expectedAccountId"] = accountID
        return copy
    }

    public func loadPullRequestAssigneeCandidates(
        target: GoatPullRequestTarget,
        query: String?
    ) async throws -> PullRequestAssigneeCandidatesResult {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        var input: [String: Any] = [:]
        if let sanitized = Self.sanitizeCandidateQuery(query) {
            input["query"] = sanitized
        }
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_assignee_candidates",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": Self.attachingExpectedAccountID(input, from: target),
            ],
            threadID: rawThreadID
        )
        return Self.parsePullRequestAssigneeCandidates(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:])
    }

    public func setPullRequestAssignees(
        target: GoatPullRequestTarget,
        assignees: [String],
        assigned: Bool
    ) async throws {
        let cleaned = assignees.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        guard !cleaned.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "At least one assignee is required.")
        }
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let input = Self.attachingExpectedAccountID(
            ["assignees": cleaned, "assigned": assigned],
            from: target
        )
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_set_assignees",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": input,
            ],
            threadID: rawThreadID
        )
    }

    public func loadPullRequestBaseCandidates(
        target: GoatPullRequestTarget
    ) async throws -> PullRequestBaseCandidatesResult {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_base_candidates",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": Self.attachingExpectedAccountID([:], from: target),
            ],
            threadID: rawThreadID
        )
        return Self.parsePullRequestBaseCandidates(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:])
    }

    public func updatePullRequestBaseBranch(
        target: GoatPullRequestTarget,
        baseRefName: String
    ) async throws -> PullRequestDetailRecord {
        let trimmed = baseRefName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Base branch name must not be empty.")
        }
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_update",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": Self.attachingExpectedAccountID(["baseRefName": trimmed], from: target),
            ],
            threadID: rawThreadID
        )
        return try await loadPullRequestDetailV2(target: target, refresh: true)
    }

    public func loadPullRequestMilestoneCandidates(
        target: GoatPullRequestTarget,
        query: String?
    ) async throws -> PullRequestMilestoneCandidatesResult {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        var input: [String: Any] = [:]
        if let sanitized = Self.sanitizeCandidateQuery(query) {
            input["query"] = sanitized
        }
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_milestone_candidates",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": Self.attachingExpectedAccountID(input, from: target),
            ],
            threadID: rawThreadID
        )
        return Self.parsePullRequestMilestoneCandidates(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:])
    }

    public func setPullRequestMilestone(
        target: GoatPullRequestTarget,
        milestoneNumber: Int?
    ) async throws {
        if let milestoneNumber, milestoneNumber <= 0 {
            throw GoatCoreError.rpcFailure(message: "Milestone number must be positive.")
        }
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let milestoneValue: Any = milestoneNumber.map { $0 as Any } ?? NSNull()
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_set_milestone",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": Self.attachingExpectedAccountID(["milestone": milestoneValue], from: target),
            ],
            threadID: rawThreadID
        )
    }

    public func loadPullRequestWorkflowRuns(
        target: GoatPullRequestTarget,
        runID: UInt64? = nil,
        includeWorkflows: Bool = false
    ) async throws -> PullRequestWorkflowRunsResult {
        if let runID, (runID == 0 || runID > Self.maxJSSafeUInt64) {
            throw GoatCoreError.rpcFailure(message: "Workflow run ID is out of valid range.")
        }
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        var payload: [String: Any] = [
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
        ]
        if let runID {
            payload["runId"] = runID
        } else if includeWorkflows {
            payload["includeWorkflows"] = true
        }
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_workflow_runs",
            payload: payload,
            threadID: rawThreadID
        )
        return Self.parsePullRequestWorkflowRuns(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:])
    }

    public func loadPullRequestDeployments(
        target: GoatPullRequestTarget
    ) async throws -> PullRequestDeploymentsResult {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_deployments",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target)],
            threadID: rawThreadID
        )
        return Self.parsePullRequestDeployments(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:])
    }

    public func cancelPullRequestWorkflowRun(
        target: GoatPullRequestTarget,
        headSha: String,
        runID: UInt64
    ) async throws {
        let trimmedSha = headSha.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedSha.isEmpty, runID > 0, runID <= Self.maxJSSafeUInt64 else {
            throw GoatCoreError.rpcFailure(message: "Valid headSha and runID are required to cancel a workflow run.")
        }
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let input = Self.attachingExpectedAccountID(
            [
                "action": "cancel-workflow-run",
                "headSha": trimmedSha,
                "runId": runID,
            ],
            from: target
        )
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_run_action",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": input,
            ],
            threadID: rawThreadID
        )
    }

    public func rerunFailedPullRequestChecks(
        target: GoatPullRequestTarget,
        headSha: String
    ) async throws {
        let trimmedSha = headSha.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedSha.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Valid headSha is required to re-run failed checks.")
        }
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let input = Self.attachingExpectedAccountID(
            [
                "action": "rerun-failed-checks",
                "headSha": trimmedSha,
            ],
            from: target
        )
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_run_action",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": input,
            ],
            threadID: rawThreadID
        )
    }

    public func runPullRequestForgeAction(target: GoatPullRequestTarget, action: PullRequestForgeAction) async throws {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_run_action",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": Self.attachingExpectedAccountID(action.wireInput, from: target),
            ],
            threadID: rawThreadID
        )
    }

    public func reviewPullRequestDeployment(
        target: GoatPullRequestTarget,
        headSha: String,
        runID: UInt64,
        environmentIDs: [UInt64],
        approve: Bool,
        message: String?
    ) async throws {
        let trimmedSha = headSha.trimmingCharacters(in: .whitespacesAndNewlines)
        let validEnvIDs = Array(environmentIDs.filter { $0 > 0 && $0 <= Self.maxJSSafeUInt64 }.prefix(30))
        guard !trimmedSha.isEmpty, runID > 0, runID <= Self.maxJSSafeUInt64, !validEnvIDs.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Valid headSha, runID, and environmentIDs are required to review a deployment.")
        }
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        var input: [String: Any] = [
            "action": approve ? "approve-deployment" : "reject-deployment",
            "headSha": trimmedSha,
            "runId": runID,
            "environmentIds": validEnvIDs,
        ]
        if let trimmed = message?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty {
            let clamped = Self.clampUTF16(trimmed, maxUnits: 1024).trimmingCharacters(in: .whitespacesAndNewlines)
            if !clamped.isEmpty { input["message"] = clamped }
        }
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_run_action",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": Self.attachingExpectedAccountID(input, from: target),
            ],
            threadID: rawThreadID
        )
    }

    public func loadPullRequestExtendedCapabilities(
        target: GoatPullRequestTarget
    ) async throws -> PullRequestExtendedCapabilities {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        var capsPayload: [String: Any] = ["cwd": cwd, "pullRequest": pullRequestWireTarget(target)]
        if let accountID = Self.sanitizedExpectedAccountID(target.expectedAccountId) {
            capsPayload["expectedAccountId"] = accountID
        }
        let capsPayloadSnapshot = capsPayload
        let detailPayload: [String: Any] = ["cwd": cwd, "pullRequest": pullRequestWireTarget(target), "includeDetail": true]
        async let capsRawTask: String? = try? await performPullRequestRPC(
            panel: panel,
            method: "pull_request_capabilities",
            payload: capsPayloadSnapshot,
            threadID: rawThreadID
        )
        async let detailRawTask: String? = try? await performPullRequestRPC(
            panel: panel,
            method: "pull_request_get",
            payload: detailPayload,
            threadID: rawThreadID
        )
        let capsRaw = await capsRawTask
        let detailRaw = await detailRawTask
        let scopeCanWrite = scopeCanWritePullRequests(transportEnvironmentID: panel.transportEnvironmentID)
        return Self.parsePullRequestExtendedCapabilities(
            capabilitiesRoot: capsRaw.flatMap { LiveGoatCoreClientProjections.parseJSONObject($0) },
            detailRoot: detailRaw.flatMap { LiveGoatCoreClientProjections.parseJSONObject($0) },
            scopeCanWrite: scopeCanWrite
        )
    }
}

// MARK: - Routing & Forwarding Conformances

extension PullRequestRoutingClient: PullRequestExtendedOperationsProviding {
    private func extendedUnderlying(_ operation: String) throws -> any PullRequestExtendedOperationsProviding {
        guard let ext = underlying as? any PullRequestExtendedOperationsProviding else {
            throw GoatCoreError.coreBindingNotAttached(operation: operation)
        }
        return ext
    }

    public func loadPullRequestAssigneeCandidates(target: GoatPullRequestTarget, query: String?) async throws -> PullRequestAssigneeCandidatesResult {
        let ext = try extendedUnderlying("pullRequests.assigneeCandidates")
        return try await executeRoutedRead(target: target) { try await ext.loadPullRequestAssigneeCandidates(target: $0, query: query) }.result
    }

    public func setPullRequestAssignees(target: GoatPullRequestTarget, assignees: [String], assigned: Bool) async throws {
        let ext = try extendedUnderlying("pullRequests.setAssignees")
        _ = try await executeRoutedWrite(target: target) { try await ext.setPullRequestAssignees(target: $0, assignees: assignees, assigned: assigned) }
    }

    public func loadPullRequestBaseCandidates(target: GoatPullRequestTarget) async throws -> PullRequestBaseCandidatesResult {
        let ext = try extendedUnderlying("pullRequests.baseCandidates")
        return try await executeRoutedRead(target: target) { try await ext.loadPullRequestBaseCandidates(target: $0) }.result
    }

    public func updatePullRequestBaseBranch(target: GoatPullRequestTarget, baseRefName: String) async throws -> PullRequestDetailRecord {
        let ext = try extendedUnderlying("pullRequests.updateBaseBranch")
        let (detail, routedFrom) = try await executeRoutedWrite(target: target) { try await ext.updatePullRequestBaseBranch(target: $0, baseRefName: baseRefName) }
        return routedFrom.map { Self.normalizeDetail(detail, for: target, identity: $0.1) } ?? detail
    }

    public func loadPullRequestMilestoneCandidates(target: GoatPullRequestTarget, query: String?) async throws -> PullRequestMilestoneCandidatesResult {
        let ext = try extendedUnderlying("pullRequests.milestoneCandidates")
        return try await executeRoutedRead(target: target) { try await ext.loadPullRequestMilestoneCandidates(target: $0, query: query) }.result
    }

    public func setPullRequestMilestone(target: GoatPullRequestTarget, milestoneNumber: Int?) async throws {
        let ext = try extendedUnderlying("pullRequests.setMilestone")
        _ = try await executeRoutedWrite(target: target) { try await ext.setPullRequestMilestone(target: $0, milestoneNumber: milestoneNumber) }
    }

    public func loadPullRequestWorkflowRuns(target: GoatPullRequestTarget, runID: UInt64?, includeWorkflows: Bool) async throws -> PullRequestWorkflowRunsResult {
        let ext = try extendedUnderlying("pullRequests.workflowRuns")
        return try await executeRoutedRead(target: target) { try await ext.loadPullRequestWorkflowRuns(target: $0, runID: runID, includeWorkflows: includeWorkflows) }.result
    }

    public func loadPullRequestDeployments(target: GoatPullRequestTarget) async throws -> PullRequestDeploymentsResult {
        let ext = try extendedUnderlying("pullRequests.deployments")
        return try await executeRoutedRead(target: target) { try await ext.loadPullRequestDeployments(target: $0) }.result
    }

    public func cancelPullRequestWorkflowRun(target: GoatPullRequestTarget, headSha: String, runID: UInt64) async throws {
        let ext = try extendedUnderlying("pullRequests.cancelWorkflowRun")
        _ = try await executeRoutedWrite(target: target) { try await ext.cancelPullRequestWorkflowRun(target: $0, headSha: headSha, runID: runID) }
    }

    public func rerunFailedPullRequestChecks(target: GoatPullRequestTarget, headSha: String) async throws {
        let ext = try extendedUnderlying("pullRequests.rerunFailedChecks")
        _ = try await executeRoutedWrite(target: target) { try await ext.rerunFailedPullRequestChecks(target: $0, headSha: headSha) }
    }

    public func reviewPullRequestDeployment(target: GoatPullRequestTarget, headSha: String, runID: UInt64, environmentIDs: [UInt64], approve: Bool, message: String?) async throws {
        let ext = try extendedUnderlying("pullRequests.reviewDeployment")
        _ = try await executeRoutedWrite(target: target) { try await ext.reviewPullRequestDeployment(target: $0, headSha: headSha, runID: runID, environmentIDs: environmentIDs, approve: approve, message: message) }
    }

    public func loadPullRequestExtendedCapabilities(target: GoatPullRequestTarget) async throws -> PullRequestExtendedCapabilities {
        let ext = try extendedUnderlying("pullRequests.extendedCapabilities")
        return try await executeRoutedRead(target: target) { try await ext.loadPullRequestExtendedCapabilities(target: $0) }.result
    }
}

extension PullRequestRoutingClient {
    public func runPullRequestForgeAction(target: GoatPullRequestTarget, action: PullRequestForgeAction) async throws {
        guard let ext = underlying as? any PullRequestExtendedOperationsProviding else {
            throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.\(action.kind.rawValue)")
        }
        _ = try await executeRoutedWrite(target: target) { try await ext.runPullRequestForgeAction(target: $0, action: action) }
    }
}

extension GoatCoreClientForwarding {
    public func runPullRequestForgeAction(target: GoatPullRequestTarget, action: PullRequestForgeAction) async throws {
        try await forwardExtendedPR("changing the pull request", methodName: "runPullRequestForgeAction").runPullRequestForgeAction(target: target, action: action)
    }

    private func forwardExtendedPR(_ operation: String, methodName: String) async throws -> any PullRequestExtendedOperationsProviding {
        guard let ext = try await forwardingTarget(operation: operation) as? any PullRequestExtendedOperationsProviding else {
            throw GoatCoreError.coreBindingNotAttached(operation: methodName)
        }
        return ext
    }

    public func loadPullRequestAssigneeCandidates(target: GoatPullRequestTarget, query: String?) async throws -> PullRequestAssigneeCandidatesResult {
        try await forwardExtendedPR("loading PR assignee candidates", methodName: "loadPullRequestAssigneeCandidates").loadPullRequestAssigneeCandidates(target: target, query: query)
    }

    public func setPullRequestAssignees(target: GoatPullRequestTarget, assignees: [String], assigned: Bool) async throws {
        try await forwardExtendedPR("updating PR assignees", methodName: "setPullRequestAssignees").setPullRequestAssignees(target: target, assignees: assignees, assigned: assigned)
    }

    public func loadPullRequestBaseCandidates(target: GoatPullRequestTarget) async throws -> PullRequestBaseCandidatesResult {
        try await forwardExtendedPR("loading PR base candidates", methodName: "loadPullRequestBaseCandidates").loadPullRequestBaseCandidates(target: target)
    }

    public func updatePullRequestBaseBranch(target: GoatPullRequestTarget, baseRefName: String) async throws -> PullRequestDetailRecord {
        try await forwardExtendedPR("updating PR base branch", methodName: "updatePullRequestBaseBranch").updatePullRequestBaseBranch(target: target, baseRefName: baseRefName)
    }

    public func loadPullRequestMilestoneCandidates(target: GoatPullRequestTarget, query: String?) async throws -> PullRequestMilestoneCandidatesResult {
        try await forwardExtendedPR("loading PR milestone candidates", methodName: "loadPullRequestMilestoneCandidates").loadPullRequestMilestoneCandidates(target: target, query: query)
    }

    public func setPullRequestMilestone(target: GoatPullRequestTarget, milestoneNumber: Int?) async throws {
        try await forwardExtendedPR("updating PR milestone", methodName: "setPullRequestMilestone").setPullRequestMilestone(target: target, milestoneNumber: milestoneNumber)
    }

    public func loadPullRequestWorkflowRuns(target: GoatPullRequestTarget, runID: UInt64?, includeWorkflows: Bool) async throws -> PullRequestWorkflowRunsResult {
        try await forwardExtendedPR("loading PR workflow runs", methodName: "loadPullRequestWorkflowRuns").loadPullRequestWorkflowRuns(target: target, runID: runID, includeWorkflows: includeWorkflows)
    }

    public func loadPullRequestDeployments(target: GoatPullRequestTarget) async throws -> PullRequestDeploymentsResult {
        try await forwardExtendedPR("loading PR deployments", methodName: "loadPullRequestDeployments").loadPullRequestDeployments(target: target)
    }

    public func cancelPullRequestWorkflowRun(target: GoatPullRequestTarget, headSha: String, runID: UInt64) async throws {
        try await forwardExtendedPR("cancelling PR workflow run", methodName: "cancelPullRequestWorkflowRun").cancelPullRequestWorkflowRun(target: target, headSha: headSha, runID: runID)
    }

    public func rerunFailedPullRequestChecks(target: GoatPullRequestTarget, headSha: String) async throws {
        try await forwardExtendedPR("re-running failed PR checks", methodName: "rerunFailedPullRequestChecks").rerunFailedPullRequestChecks(target: target, headSha: headSha)
    }

    public func reviewPullRequestDeployment(target: GoatPullRequestTarget, headSha: String, runID: UInt64, environmentIDs: [UInt64], approve: Bool, message: String?) async throws {
        try await forwardExtendedPR("reviewing PR deployment", methodName: "reviewPullRequestDeployment").reviewPullRequestDeployment(target: target, headSha: headSha, runID: runID, environmentIDs: environmentIDs, approve: approve, message: message)
    }

    public func loadPullRequestExtendedCapabilities(target: GoatPullRequestTarget) async throws -> PullRequestExtendedCapabilities {
        try await forwardExtendedPR("loading PR extended capabilities", methodName: "loadPullRequestExtendedCapabilities").loadPullRequestExtendedCapabilities(target: target)
    }
}

extension CutoverGatedGoatCoreClient: PullRequestExtendedOperationsProviding {}
extension DeferredLiveGoatCoreClient: PullRequestExtendedOperationsProviding {}
