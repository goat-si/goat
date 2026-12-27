import Foundation
import Observation
import SwiftUI

// MARK: - Models (`git_init` & `git_apply_patch`, `U-P1-4`)

/// Explicit intent for Git writes not bound to a started thread (`crates/goat2-contracts/src/forge/git.rs:8-11`).
public enum GitCwdOnlyIntentKind: String, Sendable, Equatable, Hashable {
    case localDraft = "local_draft"
    case project = "project"
}

/// Result of `ClientFrame::GitInit` (`crates/goat2-contracts/src/forge/git.rs:436`).
public struct GitInitOutcome: Sendable, Equatable, Hashable {
    public let cwd: String

    public init(cwd: String) {
        self.cwd = cwd
    }
}

/// Patch operation mode for `ClientFrame::GitApplyPatch` (`crates/goat2-contracts/src/forge/git.rs:446`).
public enum GitPatchApplyAction: String, CaseIterable, Sendable, Equatable, Hashable, Identifiable {
    case stage
    case unstage
    case revert
    case reapply

    public var id: String { rawValue }
}

/// Result of `ClientFrame::GitApplyPatch` (`crates/goat2-contracts/src/forge/git.rs:460`).
public struct GitApplyPatchOutcome: Sendable, Equatable, Hashable {
    public let action: GitPatchApplyAction
    public let files: [String]

    public init(action: GitPatchApplyAction, files: [String]) {
        self.action = action
        self.files = files
    }
}

// MARK: - Protocol Seam

/// Phone-allowed `git_init` and `git_apply_patch` RPC seam (`phone_policy.rs:428-429`).
public protocol GoatGitInitPatchClientProtocol: Sendable {
    func gitInit(
        environmentID: String?,
        cwd: String,
        threadID: String?,
        cwdOnlyIntent: GitCwdOnlyIntentKind?
    ) async throws -> GitInitOutcome

    func gitApplyPatch(
        environmentID: String?,
        cwd: String,
        threadID: String?,
        cwdOnlyIntent: GitCwdOnlyIntentKind?,
        patch: String,
        action: GitPatchApplyAction
    ) async throws -> GitApplyPatchOutcome

    /// Initializes the thread's own folder on the thread's own machine.
    func gitInit(thread: GoatThreadRef) async throws -> GitInitOutcome

    /// Applies a patch in the thread's own folder on the thread's own machine.
    func gitApplyPatch(
        thread: GoatThreadRef,
        patch: String,
        action: GitPatchApplyAction
    ) async throws -> GitApplyPatchOutcome
}

/// The host checked the patch and it no longer fits the file (`patch_does_not_apply`). Nothing changed.
public struct GitPatchStaleError: Error, LocalizedError, Sendable, Equatable {
    public let hostMessage: String
    public var errorDescription: String? { GitInitPatchL10n.patchStale() }
}

public extension GoatGitInitPatchClientProtocol {
    func gitInit(
        environmentID: String? = nil,
        cwd: String,
        threadID: String? = nil,
        cwdOnlyIntent: GitCwdOnlyIntentKind? = nil
    ) async throws -> GitInitOutcome {
        try await gitInit(environmentID: environmentID, cwd: cwd, threadID: threadID, cwdOnlyIntent: cwdOnlyIntent)
    }

    func gitApplyPatch(
        environmentID: String? = nil,
        cwd: String,
        threadID: String? = nil,
        cwdOnlyIntent: GitCwdOnlyIntentKind? = nil,
        patch: String,
        action: GitPatchApplyAction
    ) async throws -> GitApplyPatchOutcome {
        try await gitApplyPatch(
            environmentID: environmentID,
            cwd: cwd,
            threadID: threadID,
            cwdOnlyIntent: cwdOnlyIntent,
            patch: patch,
            action: action
        )
    }
}

// MARK: - LiveGoatCoreClient Implementation

extension LiveGoatCoreClient: GoatGitInitPatchClientProtocol {
    /// Contract constant `GIT_APPLY_PATCH_MAX_BYTES = 1_048_576` (`crates/goat2-contracts/src/forge/git.rs:441`).
    public static let gitApplyPatchMaxBytes = 1_048_576

    private func resolveGitInitPatchTarget(
        environmentID: String?,
        threadID: String?,
        cwdOnlyIntent: GitCwdOnlyIntentKind?
    ) throws -> (transportEnvID: String, wireThreadID: String?, cwdOnlyIntent: GitCwdOnlyIntentKind?, remoteMachineWire: [String: Any]?) {
        let trimmedEnv = environmentID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let explicitEnv = (trimmedEnv?.isEmpty == false) ? trimmedEnv : nil
        if let rawTid = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !rawTid.isEmpty {
            let target = try resolveReadPageTarget(threadID: rawTid, machineID: explicitEnv)
            return (target.transportEnvironmentID, target.wireThreadID, cwdOnlyIntent, target.remoteMachineWire)
        }
        let panel = try resolvePanelTransport(for: explicitEnv)
        // Host rejects threadless Git writes without explicit `cwdOnlyIntent` (`execute_10_16.rs`, `apply_patch.rs`).
        return (panel.transportEnvironmentID, nil, cwdOnlyIntent ?? .project, panel.remoteMachine?.wireObject)
    }

    public func gitInit(
        environmentID: String? = nil,
        cwd: String,
        threadID: String? = nil,
        cwdOnlyIntent: GitCwdOnlyIntentKind? = nil
    ) async throws -> GitInitOutcome {
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCwd.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "git_init requires a non-empty cwd.")
        }
        let resolved = try resolveGitInitPatchTarget(
            environmentID: environmentID,
            threadID: threadID,
            cwdOnlyIntent: cwdOnlyIntent
        )
        var payload: [String: Any] = ["cwd": trimmedCwd]
        if let wireThreadID = resolved.wireThreadID, !wireThreadID.isEmpty {
            payload["threadId"] = wireThreadID
        }
        if let intent = resolved.cwdOnlyIntent {
            payload["cwdOnlyIntent"] = intent.rawValue
        }
        if let machine = resolved.remoteMachineWire {
            payload["machine"] = machine
        }
        let raw = try await performCanonicalRPC(
            environmentID: resolved.transportEnvID,
            method: "git_init",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let resultObj = (root["gitInit"] as? [String: Any]) ?? root
        return GitInitOutcome(cwd: (resultObj["cwd"] as? String) ?? trimmedCwd)
    }

    public func gitApplyPatch(
        environmentID: String? = nil,
        cwd: String,
        threadID: String? = nil,
        cwdOnlyIntent: GitCwdOnlyIntentKind? = nil,
        patch: String,
        action: GitPatchApplyAction
    ) async throws -> GitApplyPatchOutcome {
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCwd.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "git_apply_patch requires a non-empty cwd.")
        }
        guard !patch.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "git_apply_patch requires a non-empty patch.")
        }
        guard patch.utf8.count <= Self.gitApplyPatchMaxBytes else {
            throw GoatCoreError.rpcFailure(
                message: GoatL10n.sourceText("Patch exceeds the \(Self.gitApplyPatchMaxBytes) byte limit for git_apply_patch.")
            )
        }
        let resolved = try resolveGitInitPatchTarget(
            environmentID: environmentID,
            threadID: threadID,
            cwdOnlyIntent: cwdOnlyIntent
        )
        var payload: [String: Any] = [
            "cwd": trimmedCwd,
            "patch": patch,
            "action": action.rawValue,
        ]
        if let wireThreadID = resolved.wireThreadID, !wireThreadID.isEmpty {
            payload["threadId"] = wireThreadID
        }
        if let intent = resolved.cwdOnlyIntent {
            payload["cwdOnlyIntent"] = intent.rawValue
        }
        if let machine = resolved.remoteMachineWire {
            payload["machine"] = machine
        }
        let raw: String?
        do {
            raw = try await performCanonicalRPCWithStructuredError(
                environmentID: resolved.transportEnvID,
                method: "git_apply_patch",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString
            )
        } catch let error as LiveStructuredRPCError {
            if error.reason == "patch_does_not_apply" { throw GitPatchStaleError(hostMessage: error.message) }
            throw GoatCoreError.rpcFailure(message: error.message)
        }
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let resultObj = (root["gitApplyPatch"] as? [String: Any]) ?? root
        let resolvedAction = (resultObj["action"] as? String).flatMap(GitPatchApplyAction.init(rawValue:)) ?? action
        let files = (resultObj["files"] as? [String]) ?? []
        return GitApplyPatchOutcome(action: resolvedAction, files: files)
    }

    /// Thread-scoped convenience wrapper resolving `cwd` and remote `machine` from a `GoatThreadRef`.
    public func gitInit(thread: GoatThreadRef) async throws -> GitInitOutcome {
        let ctx = try resolveGitThreadContext(thread)
        // The context answers "." when the thread's folder is unknown, which names no folder on the host.
        guard ctx.cwd != "." else { throw GoatCoreError.rpcFailure(message: GitInitPatchL10n.workspaceUnavailable()) }
        return try await gitInit(environmentID: ctx.logicalEnvID, cwd: ctx.cwd, threadID: ctx.rawThreadID, cwdOnlyIntent: nil)
    }

    /// Thread-scoped convenience wrapper resolving `cwd` and remote `machine` from a `GoatThreadRef`.
    public func gitApplyPatch(
        thread: GoatThreadRef,
        patch: String,
        action: GitPatchApplyAction
    ) async throws -> GitApplyPatchOutcome {
        let ctx = try resolveGitThreadContext(thread)
        guard ctx.cwd != "." else { throw GoatCoreError.rpcFailure(message: GitInitPatchL10n.workspaceUnavailable()) }
        return try await gitApplyPatch(
            environmentID: ctx.logicalEnvID,
            cwd: ctx.cwd,
            threadID: ctx.rawThreadID,
            cwdOnlyIntent: nil,
            patch: patch,
            action: action
        )
    }
}

// MARK: - Cutover & Deferred Forwarding

extension CutoverGatedGoatCoreClient: GoatGitInitPatchClientProtocol {
    public func gitInit(thread: GoatThreadRef) async throws -> GitInitOutcome {
        try await gated("initializing git repository") { underlying in
            guard let gitClient = underlying as? any GoatGitInitPatchClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "gitInit")
            }
            return try await gitClient.gitInit(thread: thread)
        }
    }

    public func gitApplyPatch(
        thread: GoatThreadRef,
        patch: String,
        action: GitPatchApplyAction
    ) async throws -> GitApplyPatchOutcome {
        try await gated("applying git patch") { underlying in
            guard let gitClient = underlying as? any GoatGitInitPatchClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "gitApplyPatch")
            }
            return try await gitClient.gitApplyPatch(thread: thread, patch: patch, action: action)
        }
    }

    public func gitInit(
        environmentID: String?,
        cwd: String,
        threadID: String?,
        cwdOnlyIntent: GitCwdOnlyIntentKind?
    ) async throws -> GitInitOutcome {
        try await gated("initializing git repository") { underlying in
            guard let gitClient = underlying as? any GoatGitInitPatchClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "gitInit")
            }
            return try await gitClient.gitInit(
                environmentID: environmentID,
                cwd: cwd,
                threadID: threadID,
                cwdOnlyIntent: cwdOnlyIntent
            )
        }
    }

    public func gitApplyPatch(
        environmentID: String?,
        cwd: String,
        threadID: String?,
        cwdOnlyIntent: GitCwdOnlyIntentKind?,
        patch: String,
        action: GitPatchApplyAction
    ) async throws -> GitApplyPatchOutcome {
        try await gated("applying git patch") { underlying in
            guard let gitClient = underlying as? any GoatGitInitPatchClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "gitApplyPatch")
            }
            return try await gitClient.gitApplyPatch(
                environmentID: environmentID,
                cwd: cwd,
                threadID: threadID,
                cwdOnlyIntent: cwdOnlyIntent,
                patch: patch,
                action: action
            )
        }
    }
}

extension DeferredLiveGoatCoreClient: GoatGitInitPatchClientProtocol {
    public func gitInit(thread: GoatThreadRef) async throws -> GitInitOutcome {
        guard let gitClient = resolveForPenPairing() as? any GoatGitInitPatchClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "gitInit")
        }
        return try await gitClient.gitInit(thread: thread)
    }

    public func gitApplyPatch(
        thread: GoatThreadRef,
        patch: String,
        action: GitPatchApplyAction
    ) async throws -> GitApplyPatchOutcome {
        guard let gitClient = resolveForPenPairing() as? any GoatGitInitPatchClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "gitApplyPatch")
        }
        return try await gitClient.gitApplyPatch(thread: thread, patch: patch, action: action)
    }

    public func gitInit(
        environmentID: String?,
        cwd: String,
        threadID: String?,
        cwdOnlyIntent: GitCwdOnlyIntentKind?
    ) async throws -> GitInitOutcome {
        guard let gitClient = resolveForPenPairing() as? any GoatGitInitPatchClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "gitInit")
        }
        return try await gitClient.gitInit(
            environmentID: environmentID,
            cwd: cwd,
            threadID: threadID,
            cwdOnlyIntent: cwdOnlyIntent
        )
    }

    public func gitApplyPatch(
        environmentID: String?,
        cwd: String,
        threadID: String?,
        cwdOnlyIntent: GitCwdOnlyIntentKind?,
        patch: String,
        action: GitPatchApplyAction
    ) async throws -> GitApplyPatchOutcome {
        guard let gitClient = resolveForPenPairing() as? any GoatGitInitPatchClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "gitApplyPatch")
        }
        return try await gitClient.gitApplyPatch(
            environmentID: environmentID,
            cwd: cwd,
            threadID: threadID,
            cwdOnlyIntent: cwdOnlyIntent,
            patch: patch,
            action: action
        )
    }
}

// MARK: - EN/KO Localization, Git Init Model & Banner

public enum GitInitPatchL10n {
    private static func pick(_ en: GoatL10nSourceText, ko: String, locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    public static func initTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Initialize Git repository", ko: "Git 저장소 초기화", locale: locale)
    }

    public static func initDescription(cwd: String?, locale: Locale = GoatL10n.activeLocale) -> String {
        guard let cwd, !cwd.isEmpty else {
            return pick(
                "This folder is not a Git repository. Initialize Git to track and commit changes.",
                ko: "이 폴더는 Git 저장소가 아니에요. Git을 초기화하면 변경 사항을 추적하고 커밋할 수 있어요.",
                locale: locale
            )
        }
        return pick(
            "\(cwd) is not a Git repository. Initialize Git to track and commit changes.",
            ko: "\(cwd) 폴더는 Git 저장소가 아니에요. Git을 초기화하면 변경 사항을 추적하고 커밋할 수 있어요.",
            locale: locale
        )
    }

    public static func initButton(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Initialize Git", ko: "Git 초기화", locale: locale)
    }

    public static func initializing(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Initializing…", ko: "초기화하는 중…", locale: locale)
    }

    public static func readOnly(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "This phone can view Git on this machine but not change it.",
            ko: "이 휴대폰은 이 기기의 Git을 볼 수만 있고 변경할 수 없어요.",
            locale: locale
        )
    }

    public static func workspaceUnavailable(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceTextInContext("git-init", "Workspace folder is unavailable.", locale: locale)
    }

    public static func patchStale(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "This hunk changed since the diff was read. Refresh and try again.",
            ko: "diff를 읽은 뒤 이 헌크가 바뀌었어요. 새로 고친 뒤 다시 시도하세요.",
            locale: locale
        )
    }
}

/// Runs git_init for a thread's folder.
@Observable
@MainActor
public final class GitInitViewModel {
    public let thread: GoatThreadRef
    public private(set) var isRunning = false
    public private(set) var errorMessage: String?

    @ObservationIgnored private let client: any GoatGitInitPatchClientProtocol

    public init(thread: GoatThreadRef, client: any GoatGitInitPatchClientProtocol) {
        self.thread = thread
        self.client = client
    }

    @discardableResult
    public func run() async -> Bool {
        guard !isRunning else { return false }
        isRunning = true
        errorMessage = nil
        defer { isRunning = false }
        do {
            _ = try await client.gitInit(thread: thread)
            return true
        } catch {
            errorMessage = error.localizedDescription
            return false
        }
    }
}

/// Shown in the Git sheet when the thread's folder is not a repository yet (WEB/forge/V1GitActionsControl.tsx:389).
struct GitInitBanner: View {
    @Environment(\.goatPalette) private var palette
    @State private var viewModel: GitInitViewModel
    private let folder: String?
    private let canWrite: Bool
    private let locale: Locale
    private let onInitialized: () async -> Void

    init(
        thread: GoatThreadRef,
        client: any GoatGitInitPatchClientProtocol,
        folder: String?,
        canWrite: Bool,
        locale: Locale,
        onInitialized: @escaping () async -> Void
    ) {
        _viewModel = State(initialValue: GitInitViewModel(thread: thread, client: client))
        self.folder = folder
        self.canWrite = canWrite
        self.locale = locale
        self.onInitialized = onInitialized
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(GitInitPatchL10n.initTitle(locale: locale))
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
            Text(GitInitPatchL10n.initDescription(cwd: folder, locale: locale))
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
            if !canWrite {
                Text(GitInitPatchL10n.readOnly(locale: locale))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let error = viewModel.errorMessage {
                Text(error)
                    .font(.footnote)
                    .foregroundStyle(palette.danger.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            GitSheetActionButton(
                viewModel.isRunning
                    ? GitInitPatchL10n.initializing(locale: locale)
                    : GitInitPatchL10n.initButton(locale: locale),
                systemImage: "point.topleft.down.curvedto.point.bottomright.up",
                isDisabled: !canWrite || viewModel.isRunning
            ) {
                Task {
                    if await viewModel.run() { await onInitialized() }
                }
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
    }
}
