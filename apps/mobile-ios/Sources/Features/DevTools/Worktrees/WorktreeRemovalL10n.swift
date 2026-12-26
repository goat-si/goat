import Foundation

/// EN/KO copy for removing a worktree, matching the web's settings.storage strings. The text says what the host
/// really does: a worktree without a thread cannot be restored from one, and a missing folder has nothing to save
/// (WEB/WorktreeTableSection.tsx removalDescription).
public extension WorktreeInventoryL10n {
    private static func localized(_ en: GoatL10nSourceText, ko: String, _ locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    static func openRow(locale: Locale = GoatL10n.activeLocale) -> String {
        localized("Worktrees on this machine", ko: "이 기기의 워크트리", locale)
    }

    static func openRowDescription(locale: Locale = GoatL10n.activeLocale) -> String {
        localized("See, restore and remove worktrees", ko: "워크트리를 확인하고 복구하거나 제거해요", locale)
    }

    static func remove(locale: Locale = GoatL10n.activeLocale) -> String {
        localized("Remove", ko: "제거", locale)
    }

    static func removeNamed(_ name: String, locale: Locale = GoatL10n.activeLocale) -> String {
        localized("Remove worktree \(name)", ko: "\(name) 워크트리 제거", locale)
    }

    static func removeThreadWorktree(locale: Locale = GoatL10n.activeLocale) -> String {
        localized("Remove worktree", ko: "워크트리 제거", locale)
    }

    static func cancel(locale: Locale = GoatL10n.activeLocale) -> String {
        localized("Cancel", ko: "취소", locale)
    }

    static func busyBadge(locale: Locale = GoatL10n.activeLocale) -> String {
        localized("Busy", ko: "사용 중", locale)
    }

    static func confirmTitle(force: Bool, locale: Locale = GoatL10n.activeLocale) -> String {
        force
            ? localized("Remove anyway?", ko: "그래도 제거할까요?", locale)
            : localized("Remove worktree?", ko: "워크트리를 제거할까요?", locale)
    }

    static func confirmAction(force: Bool, locale: Locale = GoatL10n.activeLocale) -> String {
        force ? localized("Remove anyway", ko: "그래도 제거", locale) : remove(locale: locale)
    }

    static func removalUnavailable(locale: Locale = GoatL10n.activeLocale) -> String {
        localized("Removing worktrees is not available on this host yet.", ko: "이 호스트에서는 아직 워크트리를 제거할 수 없어요.", locale)
    }

    static func relayedNotice(machine: String, locale: Locale = GoatL10n.activeLocale) -> String {
        localized(
            "This phone reaches \(machine) through another machine, so only this thread's worktree is shown.",
            ko: "이 휴대폰은 다른 기기를 거쳐 \(machine)에 연결돼 있어서 이 스레드의 워크트리만 표시해요.",
            locale
        )
    }

    static func relayedPathRefused(locale: Locale = GoatL10n.activeLocale) -> String {
        localized(
            "Worktrees on a machine reached through another machine can only be removed from their thread.",
            ko: "다른 기기를 거쳐 연결된 기기의 워크트리는 해당 스레드에서만 제거할 수 있어요.",
            locale
        )
    }

    /// The person's words for a host refusal. Nil means the host's own message says more.
    static func refusal(_ reason: WorktreeRemovalRefusal.Reason, locale: Locale = GoatL10n.activeLocale) -> String? {
        switch reason {
        case .busy: localized("A thread is using this worktree.", ko: "스레드가 이 워크트리를 사용하고 있어요.", locale)
        case .mainCheckout: localized("The main checkout cannot be removed.", ko: "메인 체크아웃은 제거할 수 없어요.", locale)
        case .projectFolder: localized("The project folder cannot be removed.", ko: "프로젝트 폴더는 제거할 수 없어요.", locale)
        case .unsavedWork: localized("This worktree has unsaved work.", ko: "이 워크트리에 저장하지 않은 작업이 있어요.", locale)
        case .inUse: localized("This worktree is in use.", ko: "이 워크트리는 사용 중이에요.", locale)
        case .notAWorktree: localized("This folder is no longer a worktree.", ko: "이 폴더는 더 이상 워크트리가 아니에요.", locale)
        case .defaultBranch: localized("The default branch cannot be deleted.", ko: "기본 브랜치는 삭제할 수 없어요.", locale)
        case .unavailable, .other: nil
        }
    }

    static func displayedRemovalError(_ message: String, locale: Locale) -> String {
        for supported in GoatSupportedLocale.allCases {
            let originalLocale = Locale(identifier: supported.rawValue)
            if relayedPathRefused(locale: originalLocale) == message {
                return relayedPathRefused(locale: locale)
            }
            for reason in WorktreeRemovalRefusal.Reason.allCases {
                if refusal(reason, locale: originalLocale) == message {
                    return refusal(reason, locale: locale) ?? message
                }
            }
        }
        return message
    }

    static func confirmMessage(_ removal: WorktreePendingRemoval, locale: Locale = GoatL10n.activeLocale) -> String {
        let path = removal.path
        let linked = removal.item.map { !$0.threads.isEmpty } ?? true
        if removal.item?.isMissing == true {
            return removal.force
                ? localized(
                    "The folder \(path) is already gone, and some of its commits may be on no remote and in no branch. Removing it cleans up Git's records of missing worktrees in this repository and does not save those commits.",
                    ko: "\(path) 폴더는 이미 없고, 일부 커밋이 어느 원격이나 브랜치에도 없을 수 있어요. 제거하면 이 저장소에서 없어진 워크트리의 Git 기록을 정리하고, 그 커밋은 저장하지 않아요.",
                    locale
                )
                : localized(
                    "The folder \(path) is already gone, so nothing is moved or saved: Git's records of missing worktrees in this repository are cleaned up. Branches and thread history are kept.",
                    ko: "\(path) 폴더는 이미 없어서 옮기거나 저장할 것이 없어요. 이 저장소에서 없어진 워크트리의 Git 기록을 정리해요. 브랜치와 스레드 기록은 그대로 남아요.",
                    locale
                )
        }
        guard removal.force else {
            return linked
                ? localized(
                    "The folder \(path) moves to GOAT's trash folder. A snapshot of any uncommitted changes is saved first, and you can restore a worktree from its thread. Branches and thread history are kept.",
                    ko: "\(path) 폴더는 GOAT 휴지통 폴더로 옮겨져요. 커밋하지 않은 변경 사항은 먼저 스냅샷으로 저장하니 나중에 스레드에서 워크트리를 복원할 수 있어요. 브랜치와 스레드 기록은 그대로 남아요.",
                    locale
                )
                : localized(
                    "The folder \(path) moves to GOAT's trash folder. No thread uses this worktree, so it cannot be restored from one: any uncommitted changes, except files Git ignores, are saved first as a snapshot under refs/goat/snapshots/ in its repository. Branches are kept.",
                    ko: "\(path) 폴더는 GOAT 휴지통 폴더로 옮겨져요. 이 워크트리를 쓰는 스레드가 없어서 스레드에서 복원할 수는 없어요. 커밋하지 않은 변경 사항은(Git이 무시하는 파일 제외) 먼저 저장소의 refs/goat/snapshots/ 아래에 스냅샷으로 저장돼요. 브랜치는 그대로 남아요.",
                    locale
                )
        }
        return forcedMessage(dirtyCount: removal.item?.dirtyCount, linked: linked, locale: locale)
    }

    private static func forcedMessage(dirtyCount: UInt64?, linked: Bool, locale: Locale) -> String {
        guard let dirtyCount else {
            // The host said unsaved_work without a count, which covers changes and unheld commits alike.
            return linked
                ? localized(
                    "This worktree has uncommitted changes, or commits on no remote and in no branch. A snapshot of them is saved first, and you can restore the worktree from its thread.",
                    ko: "이 워크트리에 커밋하지 않은 변경 사항이 있거나, 어느 원격이나 브랜치에도 없는 커밋이 있어요. 먼저 스냅샷으로 저장하니 나중에 스레드에서 워크트리를 복원할 수 있어요.",
                    locale
                )
                : localized(
                    "This worktree has uncommitted changes, or commits on no remote and in no branch, and no linked thread. A snapshot is saved first under refs/goat/snapshots/ in its repository (files Git ignores are left out), but the worktree cannot be restored from a thread.",
                    ko: "이 워크트리에 커밋하지 않은 변경 사항이 있거나, 어느 원격이나 브랜치에도 없는 커밋이 있고, 연결된 스레드는 없어요. 먼저 저장소의 refs/goat/snapshots/ 아래에 스냅샷을 저장하지만(Git이 무시하는 파일 제외), 스레드에서 워크트리를 복원할 수는 없어요.",
                    locale
                )
        }
        if dirtyCount == 0 {
            return linked
                ? localized(
                    "Some of this worktree's commits may be on no remote and in no branch. A snapshot that keeps them is saved first, and you can restore the worktree from its thread.",
                    ko: "이 워크트리의 일부 커밋이 어느 원격이나 브랜치에도 없을 수 있어요. 먼저 그 커밋을 담은 스냅샷을 저장하니 나중에 스레드에서 워크트리를 복원할 수 있어요.",
                    locale
                )
                : localized(
                    "Some of this worktree's commits may be on no remote and in no branch, and no thread is linked to it. A snapshot that keeps them is saved first under refs/goat/snapshots/ in its repository, but the worktree cannot be restored from a thread.",
                    ko: "이 워크트리의 일부 커밋이 어느 원격이나 브랜치에도 없을 수 있고, 연결된 스레드도 없어요. 먼저 그 커밋을 담은 스냅샷을 저장소의 refs/goat/snapshots/ 아래에 저장하지만, 스레드에서 워크트리를 복원할 수는 없어요.",
                    locale
                )
        }
        let changes = dirtyCount == 1
            ? localized("1 uncommitted change", ko: "커밋하지 않은 변경 사항이 1개", locale)
            : localized("\(dirtyCount) uncommitted changes", ko: "커밋하지 않은 변경 사항이 \(dirtyCount)개", locale)
        return linked
            ? localized(
                "This worktree has \(changes). A snapshot is saved first, and you can restore the worktree from its thread.",
                ko: "이 워크트리에 커밋하지 않은 변경 사항이 \(dirtyCount)개 있어요. 먼저 스냅샷으로 저장하니 나중에 스레드에서 워크트리를 복원할 수 있어요.",
                locale
            )
            : localized(
                "This worktree has \(changes) and no linked thread. A snapshot is saved first under refs/goat/snapshots/ in its repository (files Git ignores are left out), but the worktree cannot be restored from a thread.",
                ko: "이 워크트리에 커밋하지 않은 변경 사항이 \(dirtyCount)개 있고 연결된 스레드는 없어요. 변경 사항은 먼저 저장소의 refs/goat/snapshots/ 아래에 스냅샷으로 저장되지만(Git이 무시하는 파일 제외), 스레드에서 워크트리를 복원할 수는 없어요.",
                locale
            )
    }
}
