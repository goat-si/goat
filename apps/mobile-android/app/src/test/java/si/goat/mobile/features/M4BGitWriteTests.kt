package si.goat.mobile.features

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import si.goat.mobile.features.gitwrite.CONFIRMATION_TTL_MS
import si.goat.mobile.features.gitwrite.GitCommitDraft
import si.goat.mobile.features.gitwrite.GitFileStatus
import si.goat.mobile.features.gitwrite.GitRepoSnapshot
import si.goat.mobile.features.gitwrite.GitWorkingFile
import si.goat.mobile.features.gitwrite.GitWorktreeSummary
import si.goat.mobile.features.gitwrite.GitWriteAction
import si.goat.mobile.features.gitwrite.GitWriteDomainError
import si.goat.mobile.features.gitwrite.GitWriteLoadState
import si.goat.mobile.features.gitwrite.GitWriteValidation
import si.goat.mobile.features.gitwrite.GitWriteViewModel
import si.goat.mobile.features.gitwrite.MAX_COMMIT_BODY_BYTES
import si.goat.mobile.features.gitwrite.MAX_COMMIT_SUBJECT_CHARS
import si.goat.mobile.features.gitwrite.PreviewGitWriteClient
import java.util.concurrent.atomic.AtomicLong

private class GitWriteTestClock(startMs: Long = 1_700_000_000_000L) {
    private val currentMs = AtomicLong(startMs)

    fun now(): Long = currentMs.get()

    fun advance(deltaMs: Long) {
        currentMs.addAndGet(deltaMs)
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class M4BGitWriteTests {

    private fun makeSnapshot(
        hasMergeConflicts: Boolean = false,
        files: List<GitWorkingFile>? = null,
    ): GitRepoSnapshot = GitRepoSnapshot(
        environmentId = "env-test",
        repoPath = "/repo/goat",
        currentBranch = "feat/git-write",
        hasMergeConflicts = hasMergeConflicts,
        files = files ?: listOf(
            GitWorkingFile(
                path = "src/staged.kt",
                status = GitFileStatus.MODIFIED,
                staged = true,
                unstaged = false,
                untracked = false,
                conflicted = false,
            ),
            GitWorkingFile(
                path = "src/unstaged.kt",
                status = GitFileStatus.MODIFIED,
                staged = false,
                unstaged = true,
                untracked = false,
                conflicted = false,
            ),
            GitWorkingFile(
                path = "src/new_file.kt",
                status = GitFileStatus.UNTRACKED,
                staged = false,
                unstaged = false,
                untracked = true,
                conflicted = false,
            ),
        ),
        branches = listOf("feat/git-write", "goat2", "main"),
        worktrees = listOf(
            GitWorktreeSummary(
                path = "/repo/goat",
                branch = "feat/git-write",
                headSha = "1111111",
                isCurrent = true,
            ),
            GitWorktreeSummary(
                path = "/repo/goat-wt2",
                branch = "goat2",
                headSha = "2222222",
                isCurrent = false,
            ),
        ),
    )

    @Test
    fun testStageAndUnstageFlowAndPathValidation() = runTest(UnconfinedTestDispatcher()) {
        val clock = GitWriteTestClock()
        val client = PreviewGitWriteClient(initialSnapshot = makeSnapshot())
        val vm = GitWriteViewModel(client = client, nowProvider = { clock.now() })

        vm.load()
        assertEquals(listOf("src/staged.kt"), vm.uiState.value.stagedFiles.map { it.path })
        assertEquals(listOf("src/new_file.kt", "src/unstaged.kt"), vm.uiState.value.unstagedFiles.map { it.path })

        // Toggle selection + stageSelected
        vm.toggleStageSelection("src/unstaged.kt")
        vm.toggleStageSelection("src/new_file.kt")
        assertEquals(setOf("src/unstaged.kt", "src/new_file.kt"), vm.uiState.value.selectedStagePaths)
        vm.stageSelected()
        assertTrue(vm.uiState.value.selectedStagePaths.isEmpty())
        assertEquals(3, vm.uiState.value.stagedFiles.size)
        assertTrue(vm.uiState.value.unstagedFiles.isEmpty())

        // Toggle unstage selection + unstageSelected
        vm.toggleUnstageSelection("src/new_file.kt")
        vm.unstageSelected()
        assertTrue(vm.uiState.value.selectedUnstagePaths.isEmpty())
        assertEquals(listOf("src/new_file.kt"), vm.uiState.value.unstagedFiles.map { it.path })
        assertEquals(GitFileStatus.UNTRACKED, vm.uiState.value.unstagedFiles.first().status)

        // Single-file stage and unstage
        vm.stageSingleFile("src/new_file.kt")
        assertEquals(3, vm.uiState.value.stagedFiles.size)
        vm.unstageSingleFile("src/staged.kt")
        assertEquals(listOf("src/staged.kt"), vm.uiState.value.unstagedFiles.map { it.path })

        // Invalid repo-relative paths rejected per Rust validation rules
        val invalidPaths = listOf(
            "",
            "/etc/passwd",
            "\\win\\path",
            "C:\\foo.txt",
            ":!foo",
            ".",
            "./a",
            "../escape",
            "src/*.kt",
            "a//b",
            "a/\u0000b",
        )
        for (bad in invalidPaths) {
            try {
                client.stage(listOf(bad))
                fail("Expected InvalidPath for '$bad'")
            } catch (error: GitWriteDomainError) {
                assertTrue("Expected InvalidPath for '$bad', got $error", error is GitWriteDomainError.InvalidPath)
            }
        }
    }

    @Test
    fun testCommitValidationMergeConflictGuardAndSuccessfulCommit() = runTest(UnconfinedTestDispatcher()) {
        val clock = GitWriteTestClock()
        val client = PreviewGitWriteClient(initialSnapshot = makeSnapshot())
        val vm = GitWriteViewModel(client = client, nowProvider = { clock.now() })
        vm.load()

        // 1. Empty subject rejected
        vm.updateCommitDraft(GitCommitDraft(subject = "   ", body = "", amend = false))
        assertEquals(GitWriteDomainError.EmptyCommitMessage, vm.uiState.value.commitValidationError)
        assertFalse(vm.uiState.value.canCommit)
        vm.commit()
        assertEquals(GitWriteDomainError.EmptyCommitMessage, vm.uiState.value.lastError)

        // 2. Subject > 500 chars rejected
        vm.updateCommitDraft(GitCommitDraft(subject = "a".repeat(MAX_COMMIT_SUBJECT_CHARS + 1)))
        assertEquals(
            GitWriteDomainError.CommitMessageTooLong(actual = 501, limit = 500),
            vm.uiState.value.commitValidationError,
        )
        vm.commit()
        assertEquals(
            GitWriteDomainError.CommitMessageTooLong(actual = 501, limit = 500),
            vm.uiState.value.lastError,
        )

        // 3. Body > 64 KiB rejected
        vm.updateCommitDraft(
            GitCommitDraft(
                subject = "Valid subject",
                body = "x".repeat(MAX_COMMIT_BODY_BYTES + 1),
            ),
        )
        assertEquals(
            GitWriteDomainError.CommitMessageTooLong(
                actual = MAX_COMMIT_BODY_BYTES + 1,
                limit = MAX_COMMIT_BODY_BYTES,
            ),
            vm.uiState.value.commitValidationError,
        )

        // 4. Successful commit clears staged files and resets draft
        vm.updateCommitDraft(
            GitCommitDraft(
                subject = "Add M4-B Git Write Android surface",
                body = "Verified parity.",
                amend = false,
            ),
        )
        assertNull(vm.uiState.value.commitValidationError)
        assertTrue(vm.uiState.value.canCommit)
        vm.commit()
        assertNull(vm.uiState.value.lastError)
        assertTrue(vm.uiState.value.stagedFiles.isEmpty())
        assertEquals(GitCommitDraft(), vm.uiState.value.commitDraft)

        // 5. No staged files rejected unless amend == true
        vm.updateCommitDraft(GitCommitDraft(subject = "Another commit", body = "", amend = false))
        assertEquals(GitWriteDomainError.NoStagedFiles, vm.uiState.value.commitValidationError)
        vm.commit()
        assertEquals(GitWriteDomainError.NoStagedFiles, vm.uiState.value.lastError)

        vm.updateCommitDraft(GitCommitDraft(subject = "Amend commit message", body = "", amend = true))
        assertNull(vm.uiState.value.commitValidationError)
        vm.commit()
        assertNull(vm.uiState.value.lastError)

        // 6. Merge conflict blocks commit
        val conflictClient = PreviewGitWriteClient(initialSnapshot = makeSnapshot(hasMergeConflicts = true))
        val conflictVm = GitWriteViewModel(client = conflictClient, nowProvider = { clock.now() })
        conflictVm.load()
        conflictVm.updateCommitDraft(GitCommitDraft(subject = "Should be blocked"))
        assertEquals(GitWriteDomainError.MergeConflict, conflictVm.uiState.value.commitValidationError)
        conflictVm.commit()
        assertEquals(GitWriteDomainError.MergeConflict, conflictVm.uiState.value.lastError)
    }

    @Test
    fun testBranchValidationCheckoutAndCreate() = runTest(UnconfinedTestDispatcher()) {
        val clock = GitWriteTestClock()
        val client = PreviewGitWriteClient(initialSnapshot = makeSnapshot())
        val vm = GitWriteViewModel(client = client, nowProvider = { clock.now() })
        vm.load()

        // Invalid git ref names rejected
        val invalidRefs = listOf(
            "",
            "-bad",
            "/lead",
            "trail/",
            "a..b",
            "a//b",
            "foo.lock",
            "@",
            "a@{1}",
            "has space",
            "a/.hidden",
            "bad~1",
        )
        for (bad in invalidRefs) {
            vm.createBranch(name = bad, checkout = true)
            assertTrue(
                "Expected InvalidBranchName for '$bad', got ${vm.uiState.value.lastError}",
                vm.uiState.value.lastError is GitWriteDomainError.InvalidBranchName,
            )
        }

        // Duplicate branch rejected
        vm.createBranch(name = "main", checkout = false)
        assertEquals(GitWriteDomainError.BranchAlreadyExists("main"), vm.uiState.value.lastError)

        // Valid create + checkout
        vm.createBranch(name = "feat/new-branch", checkout = true)
        assertNull(vm.uiState.value.lastError)
        assertEquals("feat/new-branch", vm.uiState.value.snapshot?.currentBranch)
        assertTrue(vm.uiState.value.snapshot?.branches?.contains("feat/new-branch") == true)

        // Checkout existing branch
        vm.checkoutBranch("goat2")
        assertNull(vm.uiState.value.lastError)
        assertEquals("goat2", vm.uiState.value.snapshot?.currentBranch)

        // Merge conflict blocks checkout and create+checkout, allows create without checkout
        val conflictClient = PreviewGitWriteClient(initialSnapshot = makeSnapshot(hasMergeConflicts = true))
        val conflictVm = GitWriteViewModel(client = conflictClient, nowProvider = { clock.now() })
        conflictVm.load()
        conflictVm.checkoutBranch("main")
        assertEquals(GitWriteDomainError.MergeConflict, conflictVm.uiState.value.lastError)
        conflictVm.createBranch(name = "feat/blocked", checkout = true)
        assertEquals(GitWriteDomainError.MergeConflict, conflictVm.uiState.value.lastError)
        conflictVm.createBranch(name = "feat/no-checkout", checkout = false)
        assertNull(conflictVm.uiState.value.lastError)
        assertTrue(conflictVm.uiState.value.snapshot?.branches?.contains("feat/no-checkout") == true)
    }

    @Test
    fun testWorktreeCreateSwitchAndConfirmationInvalidation() = runTest(UnconfinedTestDispatcher()) {
        val clock = GitWriteTestClock()
        val client = PreviewGitWriteClient(initialSnapshot = makeSnapshot())
        val vm = GitWriteViewModel(client = client, nowProvider = { clock.now() })
        vm.load()

        // Invalid worktree paths rejected
        for (badPath in listOf("", "   ", "/repo/../escape", "a/../b")) {
            vm.createWorktree(branch = "feat/wt", path = badPath)
            assertTrue(
                "Expected WorktreePathInvalid for '$badPath', got ${vm.uiState.value.lastError}",
                vm.uiState.value.lastError is GitWriteDomainError.WorktreePathInvalid,
            )
        }

        // Create worktree succeeds
        vm.createWorktree(branch = "feat/wt-new", path = "/repo/goat-wt-new")
        assertNull(vm.uiState.value.lastError)
        assertTrue(vm.uiState.value.snapshot?.worktrees?.any { it.path == "/repo/goat-wt-new" } == true)

        // Mint confirmation token before switching worktree
        val oldChallenge = client.requestConfirmation(
            action = GitWriteAction.DISCARD_CHANGES,
            targets = listOf("src/unstaged.kt"),
            nowMs = clock.now(),
        )

        // Switch worktree invalidates prior confirmation tokens and updates active worktree
        vm.switchWorktree(path = "/repo/goat-wt2")
        assertNull(vm.uiState.value.lastError)
        assertEquals("/repo/goat-wt2", vm.uiState.value.snapshot?.repoPath)
        assertEquals("goat2", vm.uiState.value.snapshot?.currentBranch)
        assertEquals("/repo/goat-wt2", vm.uiState.value.snapshot?.worktrees?.firstOrNull { it.isCurrent }?.path)

        try {
            client.discardChanges(
                paths = listOf("src/unstaged.kt"),
                confirmationToken = oldChallenge.token,
                nowMs = clock.now(),
            )
            fail("Expected old token to be invalidated after switching worktree")
        } catch (error: GitWriteDomainError) {
            assertEquals(GitWriteDomainError.InvalidConfirmationToken, error)
        }
    }

    @Test
    fun testSingleUseConfirmationChallengeDiscardAndStashSecurityFence() = runTest(UnconfinedTestDispatcher()) {
        val clock = GitWriteTestClock(startMs = 1_700_000_000_000L)
        val client = PreviewGitWriteClient(initialSnapshot = makeSnapshot())
        val vm = GitWriteViewModel(client = client, nowProvider = { clock.now() })
        vm.load()

        // 1. Missing token rejected fail-closed
        try {
            client.discardChanges(paths = listOf("src/unstaged.kt"), confirmationToken = null, nowMs = clock.now())
            fail("Expected ConfirmationRequired for null token")
        } catch (error: GitWriteDomainError) {
            assertEquals(
                GitWriteDomainError.ConfirmationRequired(
                    action = GitWriteAction.DISCARD_CHANGES,
                    target = "discard 1 file(s)",
                ),
                error,
            )
        }

        // 2. Request discard confirmation + verify TTL, deterministic FNV-1a, and token format
        assertEquals(0xcbf29ce484222325uL, GitWriteValidation.fnv1a64(""))
        assertEquals(0x85944171f73967e8uL, GitWriteValidation.fnv1a64("foobar"))
        vm.requestDiscardConfirmation(paths = listOf("src/unstaged.kt"))
        val issuedChallenge = vm.uiState.value.activeConfirmation?.challenge
        assertNotNull(issuedChallenge)
        issuedChallenge!!
        assertTrue(issuedChallenge.token.startsWith("gitc_"))
        assertEquals(issuedChallenge.issuedAtMs + CONFIRMATION_TTL_MS, issuedChallenge.expiresAtMs)
        clock.advance(15_000L)
        assertEquals(45, vm.remainingConfirmationSeconds())

        // 3. Mismatched targets rejected (token remains unconsumed for mismatched attempt)
        try {
            client.discardChanges(
                paths = listOf("src/new_file.kt"),
                confirmationToken = issuedChallenge.token,
                nowMs = clock.now(),
            )
            fail("Expected InvalidConfirmationToken for mismatched targets")
        } catch (error: GitWriteDomainError) {
            assertEquals(GitWriteDomainError.InvalidConfirmationToken, error)
        }

        // 4. Arm and consume valid token once via ViewModel
        vm.setConfirmationArmed(true)
        assertTrue(vm.uiState.value.isConfirmationArmed)
        vm.confirmPendingChallenge()
        assertNull(vm.uiState.value.lastError)
        assertNull(vm.uiState.value.activeConfirmation)
        assertFalse(vm.uiState.value.unstagedFiles.any { it.path == "src/unstaged.kt" })

        // 5. Replay of consumed token rejected with InvalidConfirmationToken
        try {
            client.discardChanges(
                paths = listOf("src/unstaged.kt"),
                confirmationToken = issuedChallenge.token,
                nowMs = clock.now(),
            )
            fail("Expected replay rejection")
        } catch (error: GitWriteDomainError) {
            assertEquals(GitWriteDomainError.InvalidConfirmationToken, error)
        }

        // 6. Expired token rejected with ConfirmationExpired
        vm.requestStashConfirmation(message = "wip", includeUntracked = false)
        val stashChallenge = vm.uiState.value.activeConfirmation?.challenge
        assertNotNull(stashChallenge)
        stashChallenge!!
        clock.advance(CONFIRMATION_TTL_MS + 1L)
        assertEquals(0, vm.remainingConfirmationSeconds())
        vm.confirmPendingChallenge()
        assertEquals(GitWriteDomainError.ConfirmationExpired, vm.uiState.value.lastError)
        assertNull(vm.uiState.value.activeConfirmation)
        // Verify expired token is also purged on direct retry
        try {
            client.stash(
                message = "wip",
                includeUntracked = false,
                confirmationToken = stashChallenge.token,
                nowMs = clock.now(),
            )
            fail("Expected expired token to be purged")
        } catch (error: GitWriteDomainError) {
            assertEquals(GitWriteDomainError.InvalidConfirmationToken, error)
        }

        // 7. Cancel pending challenge leaves working tree untouched, then fresh stash with includeUntracked succeeds
        vm.requestStashConfirmation(message = "save all", includeUntracked = true)
        val stashToken = vm.uiState.value.activeConfirmation?.challenge?.token
        assertNotNull(stashToken)
        // Mismatched includeUntracked rejected
        try {
            client.stash(
                message = "save all",
                includeUntracked = false,
                confirmationToken = stashToken,
                nowMs = clock.now(),
            )
            fail("Expected mismatch for includeUntracked")
        } catch (error: GitWriteDomainError) {
            assertEquals(GitWriteDomainError.InvalidConfirmationToken, error)
        }
        vm.cancelPendingChallenge()
        assertNull(vm.uiState.value.activeConfirmation)
        assertFalse(vm.uiState.value.snapshot?.files.isNullOrEmpty())

        vm.requestStashConfirmation(message = "save all", includeUntracked = true)
        vm.confirmPendingChallenge()
        assertNull(vm.uiState.value.lastError)
        assertTrue(vm.uiState.value.snapshot?.files?.isEmpty() == true)
    }

    @Test
    fun testOfflineInitialLoadAndMidSessionDisconnect() = runTest(UnconfinedTestDispatcher()) {
        val clock = GitWriteTestClock()
        val offlineClient = PreviewGitWriteClient(initialSnapshot = makeSnapshot(), initialOffline = true)
        val offlineVm = GitWriteViewModel(client = offlineClient, nowProvider = { clock.now() })

        offlineVm.load()
        val loadState = offlineVm.uiState.value.loadState
        assertTrue("Expected Offline loadState, got $loadState", loadState is GitWriteLoadState.Offline)
        assertTrue((loadState as GitWriteLoadState.Offline).message.isNotEmpty())
        assertTrue(offlineVm.uiState.value.lastError is GitWriteDomainError.Offline)

        // Reconnect and load, then go offline before mutating
        offlineClient.setOffline(false)
        offlineVm.load()
        assertNotNull(offlineVm.uiState.value.snapshot)

        offlineClient.setOffline(true)
        offlineVm.stageSingleFile("src/unstaged.kt")
        assertTrue(offlineVm.uiState.value.lastError is GitWriteDomainError.Offline)
        assertEquals(true, offlineVm.uiState.value.feedback?.isError)
        // Loaded snapshot remains intact so user can retry when reconnected
        assertNotNull(offlineVm.uiState.value.snapshot)
    }
}
