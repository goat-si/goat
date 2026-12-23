import SwiftUI

/// Creates a branch in a project's checkout (git_create_branch).
protocol NewTaskBranchCreatingClient: Sendable {
    /// Returns the name Git gave the branch, which is checked out then.
    func createNewTaskBranch(environmentID: String, cwd: String, name: String) async throws -> String
}

extension LiveGoatCoreClient: NewTaskBranchCreatingClient {
    /// A checkout of a large repository takes longer than an ordinary call. Other slow Git calls wait as long.
    static let newTaskCheckoutTimeoutMs: UInt64 = 120_000

    func createNewTaskBranch(environmentID: String, cwd: String, name: String) async throws -> String {
        let envID = try requireExplicitEnvironmentID(environmentID)
        let raw = try await performCanonicalRPC(
            environmentID: envID, method: "git_create_branch",
            // The same intent Web sends for a draft, which has no thread yet (BranchToolbarBranchSelector.tsx:633-641).
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["cwd": cwd, "branch": name, "checkout": true, "cwdOnlyIntent": "local_draft"]),
            clientRequestID: UUID().uuidString, timeoutMs: Self.newTaskCheckoutTimeoutMs
        )
        let answer = LiveGoatCoreClientProjections.parseJSONObject(raw)
        return ((answer?["gitCreateBranch"] as? [String: Any])?["branch"] as? String) ?? name
    }
}

extension CutoverGatedGoatCoreClient: NewTaskBranchCreatingClient {
    func createNewTaskBranch(environmentID: String, cwd: String, name: String) async throws -> String {
        try await ensureCutoverAllowed(operation: "creating a branch")
        guard let creating = underlying as? any NewTaskBranchCreatingClient else { throw GoatCoreError.coreBindingNotAttached(operation: "createNewTaskBranch") }
        return try await creating.createNewTaskBranch(environmentID: environmentID, cwd: cwd, name: name)
    }
}

extension DeferredLiveGoatCoreClient: NewTaskBranchCreatingClient {
    func createNewTaskBranch(environmentID: String, cwd: String, name: String) async throws -> String {
        guard let creating = resolveForPenPairing() as? any NewTaskBranchCreatingClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "createNewTaskBranch")
        }
        return try await creating.createNewTaskBranch(environmentID: environmentID, cwd: cwd, name: name)
    }
}

extension NewTaskBranchListModel {
    /// The typed name, when no branch has it. Only for the project's own checkout: a new worktree starts from a branch that
    /// exists, and a machine behind another one stays on its branch.
    var creatableBranchName: String? {
        let name = sanitizedQuery
        guard !name.isEmpty, workspaceMode == .local, !isLoading, errorMessage == nil, let project, project.isGitRepository,
              flow.client is any NewTaskBranchCreatingClient, flow.canWriteSourceControl(project.environmentId), !flow.isRelayed(project.environmentId),
              !branches.contains(where: { $0.name == name }) else { return nil }
        return name
    }

    func createBranch() async -> Bool {
        guard let name = creatableBranchName, let draftId = resolvedDraftId else { return false }
        return await flow.createBranch(name, draftId: draftId)
    }
}

struct NewTaskCreateBranchRow: View {
    @Environment(\.goatPalette) private var palette
    let name: String
    let isBusy: Bool
    let onCreate: () -> Void

    var body: some View {
        Button(action: onCreate) {
            HStack(spacing: 12) {
                Image(systemName: "plus")
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: 24, height: 24)
                    .accessibilityHidden(true)
                Text(GoatL10n.sourceText("Create branch \(name)", ko: "\(name) 브랜치 만들기"))
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if isBusy { ProgressView().controlSize(.small) }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .frame(minHeight: 56)
            .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(isBusy)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .accessibilityIdentifier("new-task-create-branch")
    }
}
