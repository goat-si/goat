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
                message: "Patch exceeds the \(Self.gitApplyPatchMaxBytes) byte limit for git_apply_patch."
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
        let raw = try await performCanonicalRPC(
            environmentID: resolved.transportEnvID,
            method: "git_apply_patch",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let resultObj = (root["gitApplyPatch"] as? [String: Any]) ?? root
        let resolvedAction = (resultObj["action"] as? String).flatMap(GitPatchApplyAction.init(rawValue:)) ?? action
        let files = (resultObj["files"] as? [String]) ?? []
        return GitApplyPatchOutcome(action: resolvedAction, files: files)
    }

    /// Thread-scoped convenience wrapper resolving `cwd` and remote `machine` from a `GoatThreadRef`.
    public func gitInit(thread: GoatThreadRef) async throws -> GitInitOutcome {
        let ctx = try resolveGitThreadContext(thread)
        return try await gitInit(environmentID: ctx.logicalEnvID, cwd: ctx.cwd, threadID: ctx.rawThreadID, cwdOnlyIntent: nil)
    }

    /// Thread-scoped convenience wrapper resolving `cwd` and remote `machine` from a `GoatThreadRef`.
    public func gitApplyPatch(
        thread: GoatThreadRef,
        patch: String,
        action: GitPatchApplyAction
    ) async throws -> GitApplyPatchOutcome {
        let ctx = try resolveGitThreadContext(thread)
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

// MARK: - EN/KO Localization, ViewModel & SwiftUI Sheets

public enum GitInitPatchL10n {
    private static func pick(_ en: String, ko: String, locale: Locale) -> String {
        GoatL10n.isKoreanLocale(locale) ? ko : en
    }

    public static func initTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Initialize Git repository", ko: "Git 저장소 초기화", locale: locale)
    }

    public static func initDescription(cwd: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "Create a new Git repository in \(cwd) so changes can be tracked and committed.",
            ko: "\(cwd) 폴더에 새 Git 저장소를 만들어 변경 사항을 추적하고 커밋할 수 있게 해요.",
            locale: locale
        )
    }

    public static func initButton(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Initialize repository", ko: "저장소 초기화", locale: locale)
    }

    public static func initSuccess(cwd: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Initialized Git repository in \(cwd).", ko: "\(cwd)에 Git 저장소를 초기화했어요.", locale: locale)
    }

    public static func patchTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Apply patch", ko: "패치 적용", locale: locale)
    }

    public static func actionLabel(_ action: GitPatchApplyAction, locale: Locale = GoatL10n.activeLocale) -> String {
        switch action {
        case .stage: return pick("Stage hunk", ko: "변경 스테이징", locale: locale)
        case .unstage: return pick("Unstage hunk", ko: "스테이징 해제", locale: locale)
        case .revert: return pick("Revert hunk", ko: "변경 되돌리기", locale: locale)
        case .reapply: return pick("Reapply hunk", ko: "변경 다시 적용", locale: locale)
        }
    }

    public static func patchSuccess(
        action: GitPatchApplyAction,
        fileCount: Int,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        pick(
            "\(actionLabel(action, locale: locale)) succeeded (\(fileCount) file\(fileCount == 1 ? "" : "s")).",
            ko: "\(actionLabel(action, locale: locale)) 완료(파일 \(fileCount)개).",
            locale: locale
        )
    }

    public static func close(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(.actionClose, locale: locale)
    }
}

@Observable
@MainActor
public final class GitInitPatchViewModel {
    public let environmentID: String?
    public let cwd: String
    public let threadID: String?
    public let cwdOnlyIntent: GitCwdOnlyIntentKind?
    public var patchDraft: String
    public var selectedAction: GitPatchApplyAction
    public private(set) var isRunning = false
    public private(set) var statusMessage: String?
    public private(set) var errorMessage: String?
    public private(set) var lastInitOutcome: GitInitOutcome?
    public private(set) var lastPatchOutcome: GitApplyPatchOutcome?

    @ObservationIgnored private let client: any GoatGitInitPatchClientProtocol

    public init(
        client: any GoatGitInitPatchClientProtocol,
        environmentID: String? = nil,
        cwd: String,
        threadID: String? = nil,
        cwdOnlyIntent: GitCwdOnlyIntentKind? = nil,
        patchDraft: String = "",
        selectedAction: GitPatchApplyAction = .stage
    ) {
        self.client = client
        self.environmentID = environmentID
        self.cwd = cwd
        self.threadID = threadID
        self.cwdOnlyIntent = cwdOnlyIntent
        self.patchDraft = patchDraft
        self.selectedAction = selectedAction
    }

    @discardableResult
    public func runGitInit() async -> Bool {
        guard !isRunning else { return false }
        isRunning = true
        errorMessage = nil
        statusMessage = nil
        defer { isRunning = false }
        do {
            let outcome = try await client.gitInit(
                environmentID: environmentID,
                cwd: cwd,
                threadID: threadID,
                cwdOnlyIntent: cwdOnlyIntent
            )
            lastInitOutcome = outcome
            statusMessage = GitInitPatchL10n.initSuccess(cwd: outcome.cwd)
            return true
        } catch {
            errorMessage = error.localizedDescription
            return false
        }
    }

    @discardableResult
    public func runApplyPatch() async -> Bool {
        guard !isRunning else { return false }
        isRunning = true
        errorMessage = nil
        statusMessage = nil
        defer { isRunning = false }
        do {
            let outcome = try await client.gitApplyPatch(
                environmentID: environmentID,
                cwd: cwd,
                threadID: threadID,
                cwdOnlyIntent: cwdOnlyIntent,
                patch: patchDraft,
                action: selectedAction
            )
            lastPatchOutcome = outcome
            statusMessage = GitInitPatchL10n.patchSuccess(action: outcome.action, fileCount: outcome.files.count)
            return true
        } catch {
            errorMessage = error.localizedDescription
            return false
        }
    }
}

public struct GitInitSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable private var viewModel: GitInitPatchViewModel

    public init(viewModel: GitInitPatchViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 14) {
                Text(GitInitPatchL10n.initDescription(cwd: viewModel.cwd))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                if let error = viewModel.errorMessage {
                    Text(error)
                        .font(.footnote)
                        .foregroundStyle(palette.danger.color)
                }
                if let status = viewModel.statusMessage {
                    Text(status)
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                }
                GoatPrimaryButton(GitInitPatchL10n.initButton(), isDisabled: viewModel.isRunning) {
                    Task { _ = await viewModel.runGitInit() }
                }
                Spacer(minLength: 0)
            }
            .padding(16)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(GitInitPatchL10n.initTitle())
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GitInitPatchL10n.close()) { dismiss() }
                }
            }
        }
    }
}

public struct GitApplyPatchSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable private var viewModel: GitInitPatchViewModel

    public init(viewModel: GitInitPatchViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 12) {
                Picker(GitInitPatchL10n.patchTitle(), selection: $viewModel.selectedAction) {
                    ForEach(GitPatchApplyAction.allCases) { action in
                        Text(GitInitPatchL10n.actionLabel(action)).tag(action)
                    }
                }
                .pickerStyle(.segmented)
                TextEditor(text: $viewModel.patchDraft)
                    .font(.system(.caption, design: .monospaced))
                    .frame(minHeight: 160)
                    .padding(8)
                    .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                if let error = viewModel.errorMessage {
                    Text(error)
                        .font(.footnote)
                        .foregroundStyle(palette.danger.color)
                }
                if let status = viewModel.statusMessage {
                    Text(status)
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                }
                GoatPrimaryButton(
                    GitInitPatchL10n.actionLabel(viewModel.selectedAction),
                    isDisabled: viewModel.isRunning || viewModel.patchDraft.isEmpty
                ) {
                    Task { _ = await viewModel.runApplyPatch() }
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(GitInitPatchL10n.patchTitle())
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GitInitPatchL10n.close()) { dismiss() }
                }
            }
        }
    }
}
