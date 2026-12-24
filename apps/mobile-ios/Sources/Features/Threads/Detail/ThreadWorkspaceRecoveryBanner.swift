import Observation
import SwiftUI

/// Whether the thread's worktree is still there, and its restore.
@Observable
@MainActor
final class ThreadWorkspaceRecoveryState {
    var status: ThreadWorkspaceStatusSnapshot?
    var busyMode: ThreadWorkspaceRestoreMode?
    var error: String?
    /// What the restore did, and what it could not bring back.
    var outcome: (summary: String, lost: String?)?

    var needsRecovery: Bool { status?.state == .cleaned || status?.state == .missing }
    var needsSetup: Bool { status?.state == .present && status?.setupIncomplete == true }
}

@MainActor
extension ThreadDetailViewModel {
    private static let workspaceStates = ThreadDetailSideStates { ThreadWorkspaceRecoveryState() }

    var workspaceRecovery: ThreadWorkspaceRecoveryState { Self.workspaceStates.state(for: self) }

    func refreshWorkspaceRecovery() async {
        guard isDetailLoaded, !isMachineOffline, let inventory = client as? any GoatWorktreeInventoryClientProtocol else { return }
        do {
            workspaceRecovery.status = try await inventory.getThreadWorkspaceStatus(threadID: threadID)
        } catch {
            GoatCoreLog.info("Workspace state not read for \(threadID): \(error.localizedDescription)")
        }
    }

    func restoreWorkspace(_ mode: ThreadWorkspaceRestoreMode) async {
        let state = workspaceRecovery
        guard state.busyMode == nil, let ops = client as? any GoatThreadOpsControlClientProtocol else { return }
        state.busyMode = mode
        state.error = nil
        defer { state.busyMode = nil }
        do {
            let previous = state.status?.branch
            let result = try await ops.restoreThreadWorkspace(threadID: threadID, mode: mode)
            state.outcome = ThreadWorkspaceRecoveryWords.outcome(result, previousBranch: previous, isKorean: GoatL10n.isKoreanLocale(GoatL10n.activeLocale))
            await refreshWorkspaceRecovery()
            await refreshSilently(afterSave: false)
        } catch {
            if !Self.isCancellation(error) { state.error = error.localizedDescription }
        }
    }
}

/// The banner for a worktree that was cleaned up, is missing, or never finished its setup (RN ThreadWorkspaceBanner.tsx).
struct ThreadWorkspaceRecoveryBanner: View {
    @Bindable var viewModel: ThreadDetailViewModel
    @Environment(\.locale) private var locale

    private var refreshKey: String { "\(viewModel.loadTaskKey)|\(viewModel.isDetailLoaded)|\(viewModel.isMachineOffline)" }

    var body: some View {
        let state = viewModel.workspaceRecovery
        let isKorean = GoatL10n.isKoreanLocale(GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        Group {
            if let outcome = state.outcome {
                ThreadTurnNoticeCard(title: outcome.summary, detail: outcome.lost ?? "", actions: [
                    .init(title: isKorean ? "닫기" : "Dismiss") { state.outcome = nil },
                ])
            } else if let status = state.status, state.needsRecovery || state.needsSetup {
                let words = ThreadWorkspaceRecoveryWords(status, isKorean: isKorean)
                if let error = state.error {
                    ThreadTurnNoticeCard(
                        title: words.title,
                        detail: isKorean
                            ? "\(error) 새 워크트리에서 시작하면 계속할 수 있습니다. 브랜치와 스냅샷은 그대로 남습니다."
                            : "\(error) Start in a new worktree to keep working; the branch and any snapshot stay.",
                        isError: true, actions: actions(status, state: state, isKorean: isKorean)
                    )
                } else {
                    ThreadTurnNoticeCard(title: words.title, detail: words.body, actions: actions(status, state: state, isKorean: isKorean))
                }
            } else {
                // Keeps the task below running while there is nothing to show.
                Color.clear.frame(height: 0).accessibilityHidden(true)
            }
        }
        .task(id: refreshKey) { await viewModel.refreshWorkspaceRecovery() }
    }

    private func actions(
        _ status: ThreadWorkspaceStatusSnapshot, state: ThreadWorkspaceRecoveryState, isKorean: Bool
    ) -> [ThreadTurnNoticeCard.Action] {
        var actions: [ThreadTurnNoticeCard.Action] = []
        if state.needsSetup || status.recreatable {
            let title = state.needsSetup ? (isKorean ? "지금 설정 실행" : "Run setup now")
                : status.state == .cleaned ? (isKorean ? "복원" : "Restore") : (isKorean ? "다시 만들기" : "Recreate")
            actions.append(.init(title: title, isBusy: state.busyMode == .restore) { Task { await viewModel.restoreWorkspace(.restore) } })
        }
        if state.needsRecovery {
            actions.append(.init(title: isKorean ? "새 워크트리에서 시작" : "Start in a new worktree", isBusy: state.busyMode == .fresh) {
                Task { await viewModel.restoreWorkspace(.fresh) }
            })
        }
        return actions
    }
}

/// RN worktreeRetention.ts, describeThreadWorkspaceRecovery and describeThreadWorkspaceRestore.
struct ThreadWorkspaceRecoveryWords: Equatable {
    let title: String
    let body: String

    init(_ status: ThreadWorkspaceStatusSnapshot, isKorean: Bool) {
        let cleaned = status.state == .cleaned
        guard cleaned || status.state == .missing else {
            title = isKorean ? "이 워크트리를 다시 만들었지만 설정이 끝나지 않았습니다." : "This worktree was recreated, but its setup did not finish."
            body = isKorean
                ? "다음 작업 전에 GOAT가 설정을 다시 실행합니다. 지금 실행할 수도 있습니다."
                : "GOAT runs setup again before the next turn. You can also run it now."
            return
        }
        title = cleaned
            ? (isKorean ? "공간을 확보하려고 이 워크트리를 정리했습니다." : "This worktree was cleaned up to save space.")
            : (isKorean ? "이 워크트리의 폴더가 없습니다." : "This worktree's folder is missing.")
        if !status.recreatable {
            body = isKorean ? "새 워크트리에서 시작하면 계속할 수 있습니다." : "Start in a new worktree to keep working."
        } else if cleaned {
            body = isKorean
                ? "복원하면 정리 전에 저장한 스냅샷의 파일이 돌아옵니다. 메시지를 보내도 복원됩니다."
                : "Restore brings back its files from the snapshot taken before cleanup. Sending a message restores it too."
        } else {
            let branch = status.branch ?? (isKorean ? "브랜치" : "its branch")
            body = isKorean ? "\(branch)에서 다시 만듭니다. 메시지를 보내도 다시 만들어집니다." : "Recreate rebuilds it from \(branch). Sending a message does the same."
        }
    }

    static func outcome(_ result: ThreadWorkspaceRestoreResult, previousBranch: String?, isKorean: Bool) -> (summary: String, lost: String?) {
        let branch = result.branch, previous = previousBranch ?? result.branch
        let uncommitted = isKorean ? "커밋하지 않은 변경 사항은 없습니다." : "Changes that were never committed are not in it."
        let (summary, lost): (String, String?) = switch result.restoredFrom {
        case "present": (isKorean ? "워크트리가 이미 있습니다." : "The worktree was already in place.", nil)
        case "snapshot": (
            isKorean ? "정리할 때 저장한 스냅샷으로 \(branch) 워크트리를 복원했습니다." : "Restored the worktree on \(branch) from the snapshot saved when it was cleaned up.",
            isKorean ? ".env, node_modules 같은 무시된 파일은 저장되지 않아 돌아오지 않았습니다." : "Ignored files such as .env and node_modules were not saved, so they are not back."
        )
        case "branch": (isKorean ? "\(branch) 브랜치에서 워크트리를 다시 만들었습니다." : "Recreated the worktree from branch \(branch).", uncommitted)
        case "remote-branch": (
            isKorean ? "마지막으로 푸시한 \(branch)에서 워크트리를 다시 만들었습니다." : "Recreated the worktree from \(branch) as it was last pushed.",
            isKorean ? "푸시하지 않은 커밋과 커밋하지 않은 변경 사항은 없습니다." : "Commits that were never pushed and changes that were never committed are not in it."
        )
        case "base": (
            isKorean ? "\(branch) 브랜치가 없어 프로젝트 기준 브랜치에서 다시 시작했습니다." : "Branch \(branch) no longer existed, so GOAT started it again from the project's base.",
            isKorean ? "이전 커밋과 변경 사항은 이 워크트리에 없습니다." : "Its earlier commits and changes are not in this worktree."
        )
        default:
            if result.startedFrom == "branch" || result.startedFrom == "remote-branch" {
                (isKorean ? "\(previous)에서 시작한 새 워크트리(\(branch))에서 작업합니다." : "Now working in a new worktree on \(branch), started from \(previous).", uncommitted)
            } else {
                (
                    isKorean ? "프로젝트 기준 브랜치에서 시작한 새 워크트리(\(branch))에서 작업합니다." : "Now working in a new worktree on \(branch), started from the project's base.",
                    isKorean ? "\(previous)의 커밋과 변경 사항은 없습니다." : "Commits and changes on \(previous) are not in it."
                )
            }
        }
        let setup = result.setupScript == "started" ? (isKorean ? " 설정 스크립트를 실행하고 있습니다." : " The setup script is running.") : ""
        return (summary + setup, lost)
    }
}
