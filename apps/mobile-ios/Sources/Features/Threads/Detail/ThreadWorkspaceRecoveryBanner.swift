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
    var outcome: (result: ThreadWorkspaceRestoreResult, previousBranch: String?)?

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
            state.outcome = (result, previous)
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
        let wordsLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Group {
            if let result = state.outcome {
                let outcome = ThreadWorkspaceRecoveryWords.outcome(result.result, previousBranch: result.previousBranch, locale: wordsLocale)
                ThreadTurnNoticeCard(title: outcome.summary, detail: outcome.lost ?? "", actions: [
                    .init(title: GoatL10n.sourceText("Dismiss", locale: wordsLocale)) { state.outcome = nil },
                ])
            } else if let status = state.status, state.needsRecovery || state.needsSetup {
                let words = ThreadWorkspaceRecoveryWords(status, locale: wordsLocale)
                if let error = state.error {
                    ThreadTurnNoticeCard(
                        title: words.title,
                        detail: GoatL10n.sourceText("\(error) Start in a new worktree to keep working; the branch and any snapshot stay.", locale: wordsLocale),
                        isError: true, actions: actions(status, state: state, locale: wordsLocale)
                    )
                } else {
                    ThreadTurnNoticeCard(title: words.title, detail: words.body, actions: actions(status, state: state, locale: wordsLocale))
                }
            } else {
                // Keeps the task below running while there is nothing to show.
                Color.clear.frame(height: 0).accessibilityHidden(true)
            }
        }
        .task(id: refreshKey) { await viewModel.refreshWorkspaceRecovery() }
    }

    private func actions(
        _ status: ThreadWorkspaceStatusSnapshot, state: ThreadWorkspaceRecoveryState, locale: Locale
    ) -> [ThreadTurnNoticeCard.Action] {
        var actions: [ThreadTurnNoticeCard.Action] = []
        if state.needsSetup || status.recreatable {
            let title = state.needsSetup ? GoatL10n.sourceText("Run setup now", locale: locale)
                : status.state == .cleaned ? GoatL10n.sourceText("Restore", locale: locale) : GoatL10n.sourceText("Recreate", locale: locale)
            actions.append(.init(title: title, isBusy: state.busyMode == .restore) { Task { await viewModel.restoreWorkspace(.restore) } })
        }
        if state.needsRecovery {
            actions.append(.init(title: GoatL10n.sourceText("Start in a new worktree", locale: locale), isBusy: state.busyMode == .fresh) {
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
        self.init(status, locale: Locale(identifier: isKorean ? "ko" : "en"))
    }

    init(_ status: ThreadWorkspaceStatusSnapshot, locale: Locale) {
        let cleaned = status.state == .cleaned
        guard cleaned || status.state == .missing else {
            title = GoatL10n.sourceText("This worktree was recreated, but its setup did not finish.", locale: locale)
            body = GoatL10n.sourceText("GOAT runs setup again before the next turn. You can also run it now.", locale: locale)
            return
        }
        title = cleaned
            ? (GoatL10n.sourceText("This worktree was cleaned up to save space.", locale: locale))
            : (GoatL10n.sourceText("This worktree's folder is missing.", locale: locale))
        if !status.recreatable {
            body = GoatL10n.sourceText("Start in a new worktree to keep working.", locale: locale)
        } else if cleaned {
            body = GoatL10n.sourceText("Restore brings back its files from the snapshot taken before cleanup. Sending a message restores it too.", locale: locale)
        } else {
            let branch = status.branch ?? (GoatL10n.sourceText("its branch", locale: locale))
            body = GoatL10n.sourceText("Recreate rebuilds it from \(branch). Sending a message does the same.", locale: locale)
        }
    }

    static func outcome(_ result: ThreadWorkspaceRestoreResult, previousBranch: String?, isKorean: Bool) -> (summary: String, lost: String?) {
        outcome(result, previousBranch: previousBranch, locale: Locale(identifier: isKorean ? "ko" : "en"))
    }

    static func outcome(_ result: ThreadWorkspaceRestoreResult, previousBranch: String?, locale: Locale) -> (summary: String, lost: String?) {
        let branch = result.branch, previous = previousBranch ?? result.branch
        let uncommitted = GoatL10n.sourceText("Changes that were never committed are not in it.", locale: locale)
        let (summary, lost): (String, String?) = switch result.restoredFrom {
        case "present": (GoatL10n.sourceText("The worktree was already in place.", locale: locale), nil)
        case "snapshot": (
            GoatL10n.sourceText("Restored the worktree on \(branch) from the snapshot saved when it was cleaned up.", locale: locale),
            GoatL10n.sourceText("Ignored files such as .env and node_modules were not saved, so they are not back.", locale: locale)
        )
        case "branch": (GoatL10n.sourceText("Recreated the worktree from branch \(branch).", locale: locale), uncommitted)
        case "remote-branch": (
            GoatL10n.sourceText("Recreated the worktree from \(branch) as it was last pushed.", locale: locale),
            GoatL10n.sourceText("Commits that were never pushed and changes that were never committed are not in it.", locale: locale)
        )
        case "base": (
            GoatL10n.sourceText("Branch \(branch) no longer existed, so GOAT started it again from the project's base.", locale: locale),
            GoatL10n.sourceText("Its earlier commits and changes are not in this worktree.", locale: locale)
        )
        default:
            if result.startedFrom == "branch" || result.startedFrom == "remote-branch" {
                (GoatL10n.sourceText("Now working in a new worktree on \(branch), started from \(previous).", locale: locale), uncommitted)
            } else {
                (
                    GoatL10n.sourceText("Now working in a new worktree on \(branch), started from the project's base.", locale: locale),
                    GoatL10n.sourceText("Commits and changes on \(previous) are not in it.", locale: locale)
                )
            }
        }
        let setup = result.setupScript == "started" ? (GoatL10n.sourceText(" The setup script is running.", locale: locale)) : ""
        return (summary + setup, lost)
    }
}
