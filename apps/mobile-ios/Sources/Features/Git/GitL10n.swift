import Foundation

/// Feature-local localization for `Features/Git/**`.
public enum GitL10n {
    private static func pick(_ en: GoatL10nSourceText, ko: String, locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    private static func pickFixedKorean(_ en: GoatL10nSourceText, ko: String, locale: Locale) -> String {
        if GoatL10n.isKoreanLocale(locale) { return ko }
        return GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    static func displayedMessage(_ message: String, locale: Locale) -> String {
        switch message {
        case "Enter a valid pull request URL or number.": return GoatL10n.sourceText("Enter a valid pull request URL or number.", locale: locale)
        case "Specify owner/repo#number or a full pull request URL.": return GoatL10n.sourceText("Specify owner/repo#number or a full pull request URL.", locale: locale)
        case "Select at least one file to stage.": return GoatL10n.sourceText("Select at least one file to stage.", locale: locale)
        case "Commit message cannot be empty.": return GoatL10n.sourceText("Commit message cannot be empty.", locale: locale)
        case "Commit message exceeds length limit.": return GoatL10n.sourceText("Commit message exceeds length limit.", locale: locale)
        case "No staged files to commit.": return GoatL10n.sourceText("No staged files to commit.", locale: locale)
        case "Invalid worktree path.": return GoatL10n.sourceText("Invalid worktree path.", locale: locale)
        case "No files selected to discard.": return GoatL10n.sourceText("No files selected to discard.", locale: locale)
        case "No paths selected to discard.": return GoatL10n.sourceText("No paths selected to discard.", locale: locale)
        case "Confirmation required.": return GoatL10n.sourceText("Confirmation required.", locale: locale)
        case "Invalid or expired confirmation token.": return GoatL10n.sourceText("Invalid or expired confirmation token.", locale: locale)
        case "Linking pull requests is only available from GOAT on desktop or web.": return GoatL10n.sourceText("Linking pull requests is only available from GOAT on desktop or web.", locale: locale)
        case "Unlinking pull requests is only available from GOAT on desktop or web.": return GoatL10n.sourceText("Unlinking pull requests is only available from GOAT on desktop or web.", locale: locale)
        default: return displayedRefusal(message, locale: locale) ?? message
        }
    }

    /// Refusals of the local Git checks that name a branch or path, and those of the Rust store, which arrive as
    /// "GoatClientCore.FfiParityStoreError.Conflict(reason: ...)". Nil in English and for any other text.
    private static func displayedRefusal(_ message: String, locale: Locale) -> String? {
        guard GoatSupportedLocale.resolve(from: locale) != .en else { return nil }
        let quoted = message.split(separator: "`", omittingEmptySubsequences: false).dropFirst().first.map(String.init)
        if let quoted {
            switch message {
            case "Branch `\(quoted)` already exists.": return GoatL10n.sourceText("Branch `\(quoted)` already exists.", locale: locale)
            case "Invalid git branch name `\(quoted)`.": return GoatL10n.sourceText("Invalid git branch name `\(quoted)`.", locale: locale)
            case "Invalid repository-relative path `\(quoted)`.": return GoatL10n.sourceText("Invalid repository-relative path `\(quoted)`.", locale: locale)
            case "Path `\(quoted)` is not in the working tree.": return GoatL10n.sourceText("Path `\(quoted)` is not in the working tree.", locale: locale)
            default: break
            }
        }
        guard message.contains("FfiParityStoreError."), let start = message.range(of: #"reason: ""#) else { return nil }
        let reason = message[start.upperBound...]
        if let quoted, reason.hasPrefix("branch `") { return GoatL10n.sourceText("Branch `\(quoted)` already exists.", locale: locale) }
        if let quoted, reason.hasPrefix("invalid repository path `") {
            return GoatL10n.sourceText("Invalid repository-relative path `\(quoted)`.", locale: locale)
        }
        if reason.hasPrefix("invalid git branch name") { return GoatL10n.sourceText("The branch name is not valid.", locale: locale) }
        if reason.hasPrefix("invalid worktree path") { return GoatL10n.sourceText("Invalid worktree path.", locale: locale) }
        if reason.hasPrefix("git commit message cannot be empty") { return GoatL10n.sourceText("Commit message cannot be empty.", locale: locale) }
        if reason.hasPrefix("git commit message exceeds limit") { return GoatL10n.sourceText("Commit message exceeds length limit.", locale: locale) }
        if reason.hasPrefix("git commit rejected: no staged files") { return GoatL10n.sourceText("No staged files to commit.", locale: locale) }
        if reason.hasPrefix("git write rejected: working tree has unresolved conflicts") {
            return GoatL10n.sourceText("The working tree has unresolved conflicts.", locale: locale)
        }
        return nil
    }

    /// The title of a running or finished Git action. This app's client and the computer (goat2-host-forge) make these in English.
    static func displayedNotice(_ title: String, locale: Locale) -> String {
        switch title {
        case "Committed changes": return GoatL10n.sourceText("Committed changes", locale: locale)
        case "Pushed branch": return GoatL10n.sourceText("Pushed branch", locale: locale)
        case "Created pull request": return GoatL10n.sourceText("Created pull request", locale: locale)
        case "Updated pull request": return GoatL10n.sourceText("Updated pull request", locale: locale)
        case "Committed and pushed": return GoatL10n.sourceText("Committed and pushed", locale: locale)
        case "Committed, pushed, and opened PR": return GoatL10n.sourceText("Committed, pushed, and opened PR", locale: locale)
        case "Committed, pushed, and updated PR": return GoatL10n.sourceText("Committed, pushed, and updated PR", locale: locale)
        case "Pulled latest changes": return GoatL10n.sourceText("Pulled latest changes", locale: locale)
        case "Preparing feature branch...": return GoatL10n.sourceText("Preparing feature branch...", locale: locale)
        case "Generating commit message...": return GoatL10n.sourceText("Generating commit message...", locale: locale)
        case "Committing...": return GoatL10n.sourceText("Committing...", locale: locale)
        case "Pushing...": return GoatL10n.sourceText("Pushing...", locale: locale)
        case "Preparing PR...": return GoatL10n.sourceText("Preparing PR...", locale: locale)
        case "Generating PR content...": return GoatL10n.sourceText("Generating PR content...", locale: locale)
        case "Creating pull request...": return GoatL10n.sourceText("Creating pull request...", locale: locale)
        case "Starting…": return GoatL10n.sourceText("Starting…", locale: locale)
        case "Working…": return GoatL10n.sourceText("Working…", locale: locale)
        // The computer names the first phase before the phase itself has a label.
        case "Branch": return GoatL10n.sourceText("Branch", locale: locale)
        case "Commit": return GoatL10n.sourceText("Commit", locale: locale)
        case "Push": return GoatL10n.sourceText("Push", locale: locale)
        case "Pr": return GoatL10n.sourceText("Pr", locale: locale)
        default: return title
        }
    }

    // MARK: - Common & Headers

    public static func close(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(.actionClose, locale: locale)
    }

    public static func cancel(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(.actionCancel, locale: locale)
    }

    public static func retry(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(.actionRetry, locale: locale)
    }

    public static func dismiss(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(.actionDismiss, locale: locale)
    }

    public static func ok(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("OK", ko: "확인", locale: locale)
    }

    public static func delete(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(.actionDelete, locale: locale)
    }

    public static func detachedHead(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Detached HEAD", locale: locale)
    }

    public static func detachedHeadParenthesized(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("(detached HEAD)", locale: locale)
    }

    // MARK: - Branches & Worktrees

    public static func branchesAndWorktrees(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Branches & worktrees", ko: GoatL10n.string(.gitwriteBranchesWorktrees, locale: locale), locale: locale)
    }

    public static func couldNotLoadBranches(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Could not load branches", ko: "브랜치를 불러올 수 없어요", locale: locale)
    }

    public static func newBranchEyebrow(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("NEW BRANCH", ko: "새 브랜치", locale: locale)
    }

    public static func newBranchNameLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("New branch name", ko: "새 브랜치 이름", locale: locale)
    }

    public static func createAndCheckout(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Create & checkout", ko: "만들고 전환", locale: locale)
    }

    public static func newWorktreeEyebrow(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("NEW WORKTREE", ko: "새 워크트리", locale: locale)
    }

    public static func worktreeBaseBranchLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Worktree base branch", ko: "워크트리 기준 브랜치", locale: locale)
    }

    public static func worktreeBranchNameLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Worktree branch name", ko: "워크트리 브랜치 이름", locale: locale)
    }

    public static func createWorktree(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(.gitwriteCreateWorktree, locale: locale)
    }

    public static func existingBranchesEyebrow(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("EXISTING BRANCHES", ko: "기존 브랜치", locale: locale)
    }

    public static func loadingBranches(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Loading branches...", ko: "브랜치 불러오는 중…", locale: locale)
    }

    public static func noLocalBranches(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("No local branches found.", ko: "로컬 브랜치가 없어요.", locale: locale)
    }

    public static func loadMore(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(.threadsLoadMore, locale: locale)
    }

    public static func checkedOutHere(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Checked out in this thread", ko: "이 스레드에서 사용 중", locale: locale)
    }

    public static func checkedOutElsewhere(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Checked out in another worktree", ko: "다른 워크트리에서 사용 중", locale: locale)
    }

    public static func defaultBranch(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Default branch", ko: "기본 브랜치", locale: locale)
    }

    public static func localBranch(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Local branch", ko: "로컬 브랜치", locale: locale)
    }

    public static func deleteBranch(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Delete branch", ko: "브랜치 삭제", locale: locale)
    }

    public static func deleteBranchNamed(_ branch: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Delete branch \(branch)", ko: "\(branch) 브랜치 삭제", locale: locale)
    }

    public static func deleteBranchConfirmTitle(branch: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Delete \(branch)?", ko: "\(branch) 브랜치를 삭제할까요?", locale: locale)
    }

    public static func deleteBranchConfirmMessage(branch: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "This deletes local branch \(branch). Unmerged commits may block deletion.",
            ko: "로컬 브랜치 \(branch)을(를) 삭제해요. 병합되지 않은 커밋이 있으면 삭제되지 않을 수 있어요.",
            locale: locale
        )
    }

    public static func creatingBranch(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Creating branch", ko: "브랜치 만드는 중", locale: locale)
    }

    public static func creatingWorktree(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Creating worktree", ko: "워크트리 만드는 중", locale: locale)
    }

    public static func switchingBranch(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Switching branch", ko: "브랜치 전환 중", locale: locale)
    }

    public static func deletingBranch(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Deleting branch", ko: "브랜치 삭제 중", locale: locale)
    }

    public static func preparingPRBranch(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Preparing pull request branch", ko: "PR 브랜치 준비 중", locale: locale)
    }

    // MARK: - Overview & Linked PRs

    public static func couldNotLoadGitStatus(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Could not load git status", ko: "Git 상태를 불러올 수 없어요", locale: locale)
    }

    public static func dismissConnectionError(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Dismiss connection error", ko: "연결 오류 닫기", locale: locale)
    }

    public static func pullLatest(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Pull latest", ko: "최신 변경 사항 가져오기", locale: locale)
    }

    public static func reviewChanges(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(.paletteReviewChanges, locale: locale)
    }

    public static func reviewChangesDescription(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "Inspect changes, uncommitted edits, and turn diffs",
            ko: "변경 사항, 커밋되지 않은 수정, 턴 diff를 확인해요",
            locale: locale
        )
    }

    public static func branchesManageDescription(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "Switch branch, create branch, or move to a worktree",
            ko: "브랜치 전환, 브랜치 생성 또는 워크트리로 이동해요",
            locale: locale
        )
    }

    public static func branchesViewDescription(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("View branches and worktrees", ko: "브랜치 및 워크트리 보기", locale: locale)
    }

    public static func worktree(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(.gitwriteWorktree, locale: locale)
    }

    public static func linkChangeRequest(singular: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pickFixedKorean("Link \(singular)", ko: "PR 연결", locale: locale)
    }

    public static func linkChangeRequestDescription(singular: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pickFixedKorean(
            "Attach a \(singular) by URL or number",
            ko: "URL 또는 번호로 PR을 연결해요",
            locale: locale
        )
    }

    public static func linkPromptMessage(singular: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pickFixedKorean(
            "Paste a \(singular) URL, or enter 123 / #123 for this thread's repository.",
            ko: "PR URL을 붙여넣거나 이 스레드 저장소의 번호(123 또는 #123)를 입력하세요.",
            locale: locale
        )
    }

    public static func linkAction(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Link", ko: "연결", locale: locale)
    }

    public static func linkedChangeRequests(plural: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pickFixedKorean("Linked \(plural)", ko: "연결된 PR", locale: locale)
    }

    public static func copyLink(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Copy link", ko: "링크 복사", locale: locale)
    }

    public static func stopWatching(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Stop watching", ko: "감시 중지", locale: locale)
    }

    public static func watchForChanges(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Watch for changes", ko: "변경 사항 감시", locale: locale)
    }

    public static func dismissFromThread(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Dismiss from thread", ko: "스레드에서 숨기기", locale: locale)
    }

    public static func unlinkFromThread(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Unlink from thread", ko: "스레드에서 연결 해제", locale: locale)
    }

    public static func waitingForHostState(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Waiting for host state", ko: "호스트 상태 대기 중", locale: locale)
    }

    // MARK: - Commit Sheet

    public static func commitChanges(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceTextInContext("git-action", "Commit changes", locale: locale)
    }

    public static func cancelCommit(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Cancel commit", ko: "커밋 취소", locale: locale)
    }

    public static func couldNotLoadChangedFiles(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Could not load changed files", ko: "변경된 파일을 불러올 수 없어요", locale: locale)
    }

    public static func defaultBranchCommitWarning(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "You’re on the default branch. You can create a new branch when committing.",
            ko: "현재 기본 브랜치에 있어요. 커밋할 때 새 브랜치를 만들 수 있어요.",
            locale: locale
        )
    }

    public static func commitMessage(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(.gitwriteCommitMessage, locale: locale)
    }

    public static func describeChangesPlaceholder(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Describe your changes…", ko: "변경 사항을 설명하세요…", locale: locale)
    }

    public static func autoGenerateMessageHint(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "Leave empty to generate a message automatically.",
            ko: "비워 두면 메시지를 자동으로 생성해요.",
            locale: locale
        )
    }

    public static func changedFiles(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Changed files", ko: "변경된 파일", locale: locale)
    }

    public static func selectAll(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Select all", ko: "모두 선택", locale: locale)
    }

    public static func deselectAll(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Deselect all", ko: "모두 해제", locale: locale)
    }

    public static func noChangedFiles(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("No changed files to commit.", ko: "커밋할 변경된 파일이 없어요.", locale: locale)
    }

    public static func selected(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Selected", ko: "선택됨", locale: locale)
    }

    public static func notSelected(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Not selected", ko: "선택되지 않음", locale: locale)
    }

    public static func commitOnNewBranch(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Commit on a new branch", ko: "새 브랜치에 커밋", locale: locale)
    }

    public static func selectionSummary(
        selectedCount: Int,
        totalCount: Int,
        insertions: String,
        deletions: String,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        pick(
            "\(selectedCount) of \(totalCount) selected · +\(insertions) −\(deletions)",
            ko: "\(totalCount)개 중 \(selectedCount)개 선택됨 · +\(insertions) −\(deletions)",
            locale: locale
        )
    }

    // MARK: - Confirm Sheet & Actions Logic

    public static func confirmAction(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Confirm action", ko: "작업 확인", locale: locale)
    }

    public static func closeConfirmation(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Close confirmation", ko: "확인 닫기", locale: locale)
    }

    public static func confirmEyebrow(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("CONFIRM", ko: "확인", locale: locale)
    }

    public static func runOnDefaultBranchFallbackTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Run action on default branch?", ko: "기본 브랜치에서 작업을 실행할까요?", locale: locale)
    }

    public static func chooseHowToContinue(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Choose how to continue.", ko: "계속할 방법을 선택하세요.", locale: locale)
    }

    public static func continueAction(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(.actionContinue, locale: locale)
    }

    public static func featureBranchAndContinue(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Feature branch & continue", ko: "새 기능 브랜치에서 계속", locale: locale)
    }

    public static func actionCommit(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Commit", ko: "커밋", locale: locale)
    }

    public static func actionPush(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Push", ko: "푸시", locale: locale)
    }

    public static func actionPull(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Pull", ko: "풀", locale: locale)
    }

    public static func viewShortLabel(_ shortLabel: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("View \(shortLabel)", ko: "\(shortLabel) 보기", locale: locale)
    }

    public static func createShortLabel(_ shortLabel: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Create \(shortLabel)", ko: "\(shortLabel) 만들기", locale: locale)
    }

    public static func readOnlySourceControlReason(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "This connection cannot change source control.",
            ko: "이 연결에서는 소스 제어를 변경할 수 없어요.",
            locale: locale
        )
    }

    public static func pullUnavailableHint(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "Branch is behind upstream. Pull or rebase in a terminal first.",
            ko: "브랜치가 업스트림보다 뒤처져 있어요. 먼저 터미널에서 pull 또는 rebase하세요.",
            locale: locale
        )
    }

    public static func loadingBranchStatus(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Loading branch status…", ko: "브랜치 상태 불러오는 중…", locale: locale)
    }

    public static func notAGitRepository(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Not a git repository", ko: "Git 저장소가 아니에요", locale: locale)
    }

    public static func cleanStatus(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceTextInContext("git-status", "Clean", locale: locale)
    }

    public static func filesChanged(_ count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        if count == 1 {
            return pick("\(count) file changed", ko: "파일 \(count)개 변경됨", locale: locale)
        }
        return GoatL10n.sourceTextInContext("git-status", "\(count) files changed", locale: locale)
    }

    public static func commitsAhead(_ count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        if count == 1 {
            return pick("\(count) commit ahead", ko: "커밋 \(count)개 앞섬", locale: locale)
        }
        return pick("\(count) commits ahead", ko: "커밋 \(count)개 앞섬", locale: locale)
    }

    public static func commitsBehindUpstream(_ count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        if count == 1 {
            return pick("\(count) commit behind upstream", ko: "업스트림보다 커밋 \(count)개 뒤처짐", locale: locale)
        }
        return pick("\(count) commits behind upstream", ko: "업스트림보다 커밋 \(count)개 뒤처짐", locale: locale)
    }

    public static func aheadCount(_ count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("\(count) ahead", ko: "\(count)개 앞섬", locale: locale)
    }

    public static func behindCount(_ count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("\(count) behind", ko: "\(count)개 뒤처짐", locale: locale)
    }

    public static func gitActionFailed(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Git action failed", ko: "Git 작업 실패", locale: locale)
    }

    public static func runningLabel(for action: ThreadGitStackedAction, locale: Locale = GoatL10n.activeLocale) -> String {
        switch action {
        case .commit: return pick("Committing changes", ko: "변경 사항 커밋 중", locale: locale)
        case .commitPush: return pick("Committing & pushing", ko: "커밋 및 푸시 중", locale: locale)
        case .commitPushPR: return pick("Committing, pushing & creating PR", ko: "커밋, 푸시 및 PR 생성 중", locale: locale)
        case .push: return pick("Pushing changes", ko: "변경 사항 푸시 중", locale: locale)
        case .createPR: return pick("Creating pull request", ko: "PR 만드는 중", locale: locale)
        }
    }

    public static func pullingLatestChanges(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Pulling latest changes", ko: "최신 변경 사항 가져오는 중", locale: locale)
    }

    public static func pulledLatest(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Pulled latest", ko: "최신 변경 사항 가져옴", locale: locale)
    }

    public static func sourceControlUpdated(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Source control updated", ko: "소스 제어가 업데이트되었어요", locale: locale)
    }

    public static func committedChanges(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Committed changes", ko: "변경 사항이 커밋되었어요", locale: locale)
    }

    public static func refreshingSourceControlStatus(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Refreshing source control status", ko: "소스 제어 상태 새로고침 중", locale: locale)
    }

    public static func statusOpen(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("open", ko: "열림", locale: locale)
    }

    public static func linkFieldPlaceholder(singular: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pickFixedKorean("\(singular.capitalized) URL or #42", ko: "PR URL 또는 #42", locale: locale)
    }

    public static func actionInProgress(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Git action in progress.", ko: "Git 작업이 진행 중이에요.", locale: locale)
    }

    public static func statusUnavailable(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Git status is unavailable.", ko: "Git 상태를 사용할 수 없어요.", locale: locale)
    }

    public static func worktreeCleanBeforeCommit(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Worktree is clean. Make changes before committing.", ko: "워크트리가 깨끗해요. 커밋하려면 먼저 변경 사항을 만드세요.", locale: locale)
    }

    public static func commitUnavailable(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Commit is currently unavailable.", ko: "현재 커밋할 수 없어요.", locale: locale)
    }

    public static func detachedHeadBeforePush(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Detached HEAD: checkout a branch before pushing.", locale: locale)
    }

    public static func commitOrStashBeforePush(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Commit or stash local changes before pushing.", ko: "푸시하려면 먼저 로컬 변경 사항을 커밋하거나 스태시하세요.", locale: locale)
    }

    public static func behindBeforePush(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Branch is behind upstream. Pull/rebase before pushing.", ko: "브랜치가 업스트림보다 뒤처져 있어요. 푸시 전에 pull/rebase하세요.", locale: locale)
    }

    public static func addOriginBeforePush(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(#"Add an "origin" remote before pushing."#, ko: #"푸시하려면 먼저 "origin" 원격 저장소를 추가하세요."#, locale: locale)
    }

    public static func noLocalCommitsToPush(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("No local commits to push.", ko: "푸시할 로컬 커밋이 없어요.", locale: locale)
    }

    public static func pushUnavailable(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Push is currently unavailable.", ko: "현재 푸시할 수 없어요.", locale: locale)
    }

    public static func viewPRUnavailable(_ shortLabel: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("View \(shortLabel) is currently unavailable.", ko: "현재 \(shortLabel)을(를) 열 수 없어요.", locale: locale)
    }

    public static func detachedHeadBeforePR(_ shortLabelWithArticle: String, locale: Locale = GoatL10n.activeLocale) -> String {
        switch shortLabelWithArticle {
        case "a PR": GoatL10n.sourceText("Detached HEAD: checkout a branch before creating a PR.", locale: locale)
        case "an MR": GoatL10n.sourceText("Detached HEAD: checkout a branch before creating an MR.", locale: locale)
        case "a change request":
            GoatL10n.sourceText("Detached HEAD: checkout a branch before creating a change request.", locale: locale)
        default: GoatL10n.sourceText("Detached HEAD: checkout a branch before creating \(shortLabelWithArticle).", locale: locale)
        }
    }

    public static func addOriginBeforePR(_ shortLabelWithArticle: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pickFixedKorean(#"Add an "origin" remote before creating \#(shortLabelWithArticle)."#, ko: #"PR을 만들려면 먼저 "origin" 원격 저장소를 추가하세요."#, locale: locale)
    }

    public static func noLocalCommitsForPR(_ shortLabelWithArticle: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pickFixedKorean("No local commits to include in \(shortLabelWithArticle).", ko: "PR에 포함할 로컬 커밋이 없어요.", locale: locale)
    }

    public static func behindBeforePR(_ shortLabelWithArticle: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pickFixedKorean("Branch is behind upstream. Pull/rebase before creating \(shortLabelWithArticle).", ko: "브랜치가 업스트림보다 뒤처져 있어요. PR 생성 전에 pull/rebase하세요.", locale: locale)
    }

    public static func createPRUnavailable(_ shortLabel: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Create \(shortLabel) is currently unavailable.", ko: "현재 \(shortLabel)을(를) 만들 수 없어요.", locale: locale)
    }

    public static func runningHook(_ hookName: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Running \(hookName)...", ko: "\(hookName) 실행 중…", locale: locale)
    }

    public static func runningForSeconds(_ elapsed: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Running for \(elapsed)s", ko: "\(elapsed)초 동안 실행 중", locale: locale)
    }

    // MARK: - Quick Actions, Alerts & Chrome Toasts

    public static func commitAndPush(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Commit & push", ko: "커밋 및 푸시", locale: locale)
    }

    public static func commitPushAndPR(_ shortLabel: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Commit, push & \(shortLabel)", ko: "커밋, 푸시 및 \(shortLabel)", locale: locale)
    }

    public static func pushAndCreatePR(_ shortLabel: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Push & create \(shortLabel)", ko: "푸시 및 \(shortLabel) 만들기", locale: locale)
    }

    public static func syncBranch(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Sync branch", ko: "브랜치 동기화", locale: locale)
    }

    public static func createAndCheckoutBeforePushOrPR(_ shortLabelWithArticle: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pickFixedKorean(
            "Create and checkout a branch before pushing or opening \(shortLabelWithArticle).",
            ko: "푸시하거나 PR을 열기 전에 브랜치를 만들고 체크아웃하세요.",
            locale: locale
        )
    }

    public static func addOriginBeforePushOrPR(_ shortLabelWithArticle: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pickFixedKorean(
            #"Add an "origin" remote before pushing or creating \#(shortLabelWithArticle)."#,
            ko: #"푸시하거나 PR을 만들기 전에 "origin" 원격 저장소를 추가하세요."#,
            locale: locale
        )
    }

    public static func divergedFromUpstream(locale: Locale = GoatL10n.activeLocale) -> String {
        pick(
            "Branch has diverged from upstream. Rebase/merge first.",
            ko: "브랜치가 업스트림과 분기되었어요. 먼저 rebase 또는 merge하세요.",
            locale: locale
        )
    }

    public static func branchUpToDate(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Branch is up to date. No action needed.", ko: "브랜치가 최신 상태예요. 필요한 작업이 없어요.", locale: locale)
    }

    public static func noOpenPRTitle(_ shortLabel: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("No open \(shortLabel)", ko: "열린 \(shortLabel) 없음", locale: locale)
    }

    public static func noOpenPRMessage(_ singular: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pickFixedKorean("This branch does not have an open \(singular).", ko: "이 브랜치에는 열린 PR이 없어요.", locale: locale)
    }

    public static func unableToOpenPRTitle(_ shortLabel: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Unable to open \(shortLabel)", ko: "\(shortLabel)을(를) 열 수 없어요", locale: locale)
    }

    public static func unableToOpenPRMessage(_ singular: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pickFixedKorean("The \(singular) could not be opened.", ko: "PR을 열 수 없었어요.", locale: locale)
    }

    public static func couldNotLinkPRTitle(_ singular: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pickFixedKorean("Couldn't link this \(singular)", ko: "PR을 연결할 수 없었어요", locale: locale)
    }

    public static func couldNotLinkPRHint(_ singular: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pickFixedKorean("Use a \(singular) URL, 123, or #123.", ko: "PR URL이나 123, #123 형식으로 입력하세요.", locale: locale)
    }

    public static func couldNotUnlinkPRTitle(_ singular: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pickFixedKorean("Couldn't unlink this \(singular)", ko: "PR 연결을 해제할 수 없었어요", locale: locale)
    }

    public static func couldNotUpdateWatchTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Couldn't update watch", ko: "감시 상태를 변경할 수 없었어요", locale: locale)
    }

    public static func couldNotRefreshUpstreamTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Could not refresh upstream", ko: "업스트림을 새로고침할 수 없어요", locale: locale)
    }

    public static func mergingBackChanges(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Merging back changes", ko: "변경 사항 병합 중", locale: locale)
    }

    public static func mergedBackToOriginThread(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Merged back to origin thread", ko: "원본 스레드로 병합되었어요", locale: locale)
    }

    public static func mergeBackQueued(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Merge back queued", ko: "병합이 대기열에 추가되었어요", locale: locale)
    }

    public static func defaultBranchConfirmCopy(
        action: GoatGitConfirmAction,
        branchName: String,
        terminology: ChangeRequestTerminology,
        locale: Locale = GoatL10n.activeLocale
    ) -> ThreadGitDefaultBranchConfirmCopy {
        let includesCommit = action == .commitPush || action == .commitPushPR
        let suffix = pick(
            #" on "\#(branchName)". You can continue on this branch or create a feature branch and run the same action there."#,
            ko: #" ("\#(branchName)" 브랜치). 이 브랜치에서 계속하거나 새 기능 브랜치를 만들어 같은 작업을 실행할 수 있어요."#,
            locale: locale
        )
        if action == .push || action == .commitPush {
            if includesCommit {
                return ThreadGitDefaultBranchConfirmCopy(
                    title: pick("Commit & push to default branch?", ko: "기본 브랜치에 커밋하고 푸시할까요?", locale: locale),
                    description: pick("This action will commit and push changes\(suffix)", ko: "변경 사항을 커밋하고 푸시해요\(suffix)", locale: locale),
                    continueLabel: pick("Commit & push to \(branchName)", ko: "\(branchName)에 커밋 및 푸시", locale: locale)
                )
            }
            return ThreadGitDefaultBranchConfirmCopy(
                title: pick("Push to default branch?", ko: "기본 브랜치에 푸시할까요?", locale: locale),
                description: pick("This action will push local commits\(suffix)", ko: "로컬 커밋을 푸시해요\(suffix)", locale: locale),
                continueLabel: pick("Push to \(branchName)", ko: "\(branchName)에 푸시", locale: locale)
            )
        }
        if includesCommit {
            return ThreadGitDefaultBranchConfirmCopy(
                title: pick("Commit, push & create \(terminology.shortLabel) from default branch?", ko: "기본 브랜치에서 커밋, 푸시 및 \(terminology.shortLabel)을(를) 만들까요?", locale: locale),
                description: pickFixedKorean("This action will commit, push, and create \(terminology.shortLabelWithArticle)\(suffix)", ko: "변경 사항을 커밋·푸시하고 \(terminology.shortLabel)을(를) 만들어요\(suffix)", locale: locale),
                continueLabel: pick("Commit, push & create \(terminology.shortLabel)", ko: "커밋, 푸시 및 \(terminology.shortLabel) 만들기", locale: locale)
            )
        }
        return ThreadGitDefaultBranchConfirmCopy(
            title: pick("Push & create \(terminology.shortLabel) from default branch?", ko: "기본 브랜치에서 푸시하고 \(terminology.shortLabel)을(를) 만들까요?", locale: locale),
            description: pickFixedKorean("This action will push local commits and create \(terminology.shortLabelWithArticle)\(suffix)", ko: "로컬 커밋을 푸시하고 \(terminology.shortLabel)을(를) 만들어요\(suffix)", locale: locale),
            continueLabel: pick("Push & create \(terminology.shortLabel)", ko: "푸시 및 \(terminology.shortLabel) 만들기", locale: locale)
        )
    }
}
