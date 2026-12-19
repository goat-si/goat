package si.goat.mobile.features.git

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.A8TestStringResolver
import si.goat.mobile.core.GitBranchPrInfo
import si.goat.mobile.core.GitBranchRef
import si.goat.mobile.core.GitChangedFile
import si.goat.mobile.core.GitSourceControlProviderKind
import si.goat.mobile.core.GitStackedAction
import si.goat.mobile.core.GitThreadStatusSnapshot

internal fun GitText.resolveEnglish(): String = when (this) {
    is GitText.Res -> {
        if (args.isEmpty()) {
            A8TestStringResolver.getString(id)
        } else {
            val resolvedArgs = Array<Any>(args.size) { i ->
                when (val arg = args[i]) {
                    is GitText -> arg.resolveEnglish()
                    else -> arg
                }
            }
            A8TestStringResolver.getString(id, *resolvedArgs)
        }
    }
    is GitText.Raw -> text
    is GitText.Joined -> parts.joinToString(separator) { it.resolveEnglish() }
}

class GitLogicTest {

    @Test
    fun statusSummaryMatchesRnVerbatim() {
        assertEquals("Loading branch status\u2026", gitStatusSummary(null).resolveEnglish())
        assertEquals(
            "Not a git repository",
            gitStatusSummary(GitThreadStatusSnapshot(isRepo = false)).resolveEnglish(),
        )
        assertEquals(
            "Clean",
            gitStatusSummary(GitThreadStatusSnapshot(isRepo = true, hasWorkingTreeChanges = false)).resolveEnglish(),
        )
        assertEquals(
            "1 file changed \u00b7 2 ahead \u00b7 1 behind \u00b7 PR #42 open",
            gitStatusSummary(
                GitThreadStatusSnapshot(
                    isRepo = true,
                    hasWorkingTreeChanges = true,
                    workingTreeFiles = listOf(GitChangedFile("a.kt", 10, 2)),
                    aheadCount = 2,
                    behindCount = 1,
                    pr = GitBranchPrInfo(number = 42, state = "open"),
                    sourceControlProviderKind = GitSourceControlProviderKind.GITHUB,
                ),
            ).resolveEnglish(),
        )
        assertEquals(
            "2 files changed \u00b7 MR #7 open",
            gitStatusSummary(
                GitThreadStatusSnapshot(
                    isRepo = true,
                    hasWorkingTreeChanges = true,
                    workingTreeFiles = listOf(
                        GitChangedFile("a.kt", 1, 0),
                        GitChangedFile("b.kt", 2, 1),
                    ),
                    pr = GitBranchPrInfo(number = 7, state = "open"),
                    sourceControlProviderKind = GitSourceControlProviderKind.GITLAB,
                ),
            ).resolveEnglish(),
        )
    }

    @Test
    fun pullLatestRowHonorsPermissionsCapabilityAndCount() {
        val noWrite = pullLatestRow(
            behindCount = 2,
            canWriteSourceControl = false,
            busy = false,
            isRepo = true,
            gitPullSupported = true,
        )
        assertTrue(noWrite.disabled)
        assertEquals("This connection cannot change source control.", noWrite.description.resolveEnglish())

        val unsupported = pullLatestRow(
            behindCount = 3,
            canWriteSourceControl = true,
            busy = false,
            isRepo = true,
            gitPullSupported = false,
        )
        assertTrue(unsupported.disabled)
        assertEquals(GIT_PULL_UNAVAILABLE_HINT, unsupported.description)
        assertEquals(
            "Branch is behind upstream. Pull or rebase in a terminal first.",
            unsupported.description.resolveEnglish(),
        )

        val singular = pullLatestRow(
            behindCount = 1,
            canWriteSourceControl = true,
            busy = false,
            isRepo = true,
            gitPullSupported = true,
        )
        assertFalse(singular.disabled)
        assertEquals("1 commit behind upstream", singular.description.resolveEnglish())

        val pluralBusy = pullLatestRow(
            behindCount = 4,
            canWriteSourceControl = true,
            busy = true,
            isRepo = true,
            gitPullSupported = true,
        )
        assertTrue(pluralBusy.disabled)
        assertEquals("4 commits behind upstream", pluralBusy.description.resolveEnglish())
    }

    @Test
    fun buildMenuItemsAndDisabledReasonsMatchRn() {
        val clean = GitThreadStatusSnapshot(
            isRepo = true,
            refName = "main",
            hasWorkingTreeChanges = false,
            aheadCount = 0,
            behindCount = 0,
            hasUpstream = true,
            hasPrimaryRemote = true,
        )
        val cleanItems = buildGitMenuItems(clean, isBusy = false, hasOriginRemote = true)
        assertEquals(listOf("Commit", "Push", "Create PR"), cleanItems.map { it.label.resolveEnglish() })
        assertTrue(cleanItems.all { it.disabled })
        assertEquals(
            "Worktree is clean. Make changes before committing.",
            getGitActionDisabledReason(cleanItems[0], clean, isBusy = false, hasOriginRemote = true)?.resolveEnglish(),
        )
        assertEquals(
            "No local commits to push.",
            getGitActionDisabledReason(cleanItems[1], clean, isBusy = false, hasOriginRemote = true)?.resolveEnglish(),
        )
        assertEquals(
            "No local commits to include in a PR.",
            getGitActionDisabledReason(cleanItems[2], clean, isBusy = false, hasOriginRemote = true)?.resolveEnglish(),
        )

        val aheadWithOpenMr = GitThreadStatusSnapshot(
            isRepo = true,
            refName = "feat/mr",
            hasWorkingTreeChanges = false,
            aheadCount = 2,
            behindCount = 0,
            hasUpstream = true,
            hasPrimaryRemote = true,
            pr = GitBranchPrInfo(number = 12, state = "open"),
            sourceControlProviderKind = GitSourceControlProviderKind.GITLAB,
        )
        val mrItems = buildGitMenuItems(aheadWithOpenMr, isBusy = false, hasOriginRemote = true)
        assertEquals(listOf("Commit", "Push", "View MR"), mrItems.map { it.label.resolveEnglish() })
        assertTrue(mrItems[0].disabled)
        assertFalse(mrItems[1].disabled)
        assertFalse(mrItems[2].disabled)
        assertEquals(GitMenuItemKind.OPEN_PR, mrItems[2].kind)
    }

    @Test
    fun defaultBranchConfirmationAndCopyCoverAllFourActions() {
        assertFalse(requiresDefaultBranchConfirmation(GitStackedAction.COMMIT, isDefaultBranch = true))
        assertFalse(requiresDefaultBranchConfirmation(GitStackedAction.PUSH, isDefaultBranch = false))
        assertTrue(requiresDefaultBranchConfirmation(GitStackedAction.PUSH, isDefaultBranch = true))
        assertTrue(requiresDefaultBranchConfirmation(GitStackedAction.CREATE_PR, isDefaultBranch = true))
        assertTrue(requiresDefaultBranchConfirmation(GitStackedAction.COMMIT_PUSH, isDefaultBranch = true))
        assertTrue(requiresDefaultBranchConfirmation(GitStackedAction.COMMIT_PUSH_PR, isDefaultBranch = true))

        assertNull(parseConfirmableAction("commit"))
        assertNull(parseConfirmableAction(null))
        assertEquals(GitStackedAction.COMMIT_PUSH, parseConfirmableAction("commit_push"))

        val prTerm = changeRequestTerminologyFor(GitSourceControlProviderKind.GITHUB)
        val pushCopy = resolveDefaultBranchActionDialogCopy(GitStackedAction.PUSH, "main", false, prTerm)
        assertEquals("Push to default branch?", pushCopy.title.resolveEnglish())
        assertEquals("Push to main", pushCopy.continueLabel.resolveEnglish())
        assertTrue(pushCopy.description.resolveEnglish().contains("push local commits on \"main\""))

        val commitPushCopy = resolveDefaultBranchActionDialogCopy(GitStackedAction.COMMIT_PUSH, "main", true, prTerm)
        assertEquals("Commit & push to default branch?", commitPushCopy.title.resolveEnglish())
        assertEquals("Commit & push to main", commitPushCopy.continueLabel.resolveEnglish())
        assertTrue(commitPushCopy.description.resolveEnglish().contains("commit and push changes on \"main\""))

        val createPrCopy = resolveDefaultBranchActionDialogCopy(GitStackedAction.CREATE_PR, "main", false, prTerm)
        assertEquals("Push & create PR from default branch?", createPrCopy.title.resolveEnglish())
        assertEquals("Push & create PR", createPrCopy.continueLabel.resolveEnglish())

        val commitPushPrCopy = resolveDefaultBranchActionDialogCopy(GitStackedAction.COMMIT_PUSH_PR, "main", true, prTerm)
        assertEquals("Commit, push & create PR from default branch?", commitPushPrCopy.title.resolveEnglish())
        assertEquals("Commit, push & create PR", commitPushPrCopy.continueLabel.resolveEnglish())
    }

    @Test
    fun reviewNavigationActionMatchesRnPresentationRule() {
        assertEquals(
            GitOverviewReviewNavigationAction.REPLACE,
            resolveGitOverviewReviewNavigationAction(GitOverviewPresentation.SHEET),
        )
        assertEquals(
            GitOverviewReviewNavigationAction.NAVIGATE,
            resolveGitOverviewReviewNavigationAction(GitOverviewPresentation.INSPECTOR),
        )
    }

    @Test
    fun branchSanitizationAutoNamingAndRemoteDedupeMatchSharedGit() {
        assertEquals("feature/mobile-polish", sanitizeFeatureBranchName("  Mobile Polish! "))
        assertEquals("fix/cafe-e", sanitizeFeatureBranchName("fix/café e"))
        assertEquals("feature/update", sanitizeFeatureBranchName("   "))

        assertEquals(
            "feature/update-3",
            resolveAutoFeatureBranchName(listOf("main", "feature/update", "feature/update-2")),
        )
        assertEquals(
            "feature-2/update",
            resolveAutoFeatureBranchName(listOf("feature")),
        )

        val refs = listOf(
            GitBranchRef(name = "main", isRemote = false),
            GitBranchRef(name = "origin/main", isRemote = true, remoteName = "origin"),
            GitBranchRef(name = "origin/other", isRemote = true, remoteName = "origin"),
        )
        assertEquals(
            listOf("main", "origin/other"),
            dedupeRemoteBranchesWithLocalMatches(refs).map { it.name },
        )
    }

    @Test
    fun worktreeCwdResolutionBlocksProjectRootFallbackForWorktreeMode() {
        assertNull(
            resolveSelectedThreadWorktreeCwd(
                isRemoteMachineThread = true,
                workspaceMode = "worktree",
                worktreePath = "/repo-wt",
                effectiveCwd = "/repo-wt",
                projectRoot = "/repo",
            ),
        )
        assertNull(
            resolveSelectedThreadWorktreeCwd(
                isRemoteMachineThread = false,
                workspaceMode = "worktree",
                worktreePath = "/repo",
                effectiveCwd = "/repo/",
                projectRoot = "/repo",
            ),
        )
        assertEquals(
            "/repo-wt",
            resolveSelectedThreadWorktreeCwd(
                isRemoteMachineThread = false,
                workspaceMode = "worktree",
                worktreePath = "/repo-wt",
                effectiveCwd = null,
                projectRoot = "/repo",
            ),
        )
        assertEquals(
            "/repo",
            resolveSelectedThreadWorktreeCwd(
                isRemoteMachineThread = false,
                workspaceMode = null,
                worktreePath = null,
                effectiveCwd = null,
                projectRoot = "/repo",
            ),
        )
    }

    @Test
    fun diffCountsUseGroupingSeparators() {
        assertEquals("1,234", formatDiffCount(1234))
    }
}
