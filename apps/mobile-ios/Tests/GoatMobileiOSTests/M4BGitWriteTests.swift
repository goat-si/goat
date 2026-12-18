import Foundation
import XCTest
@testable import GoatMobileiOSCore

private final class GitWriteTestClock: @unchecked Sendable {
    private let lock = NSLock()
    private var currentMs: UInt64

    init(startMs: UInt64 = 1_700_000_000_000) {
        self.currentMs = startMs
    }

    func now() -> UInt64 {
        lock.withLock { currentMs }
    }

    func advance(by deltaMs: UInt64) {
        lock.withLock { currentMs &+= deltaMs }
    }
}

final class M4BGitWriteTests: XCTestCase {
    private static func makeSnapshot(
        hasMergeConflicts: Bool = false,
        files: [GitWorkingFile]? = nil
    ) -> GitRepoSnapshot {
        GitRepoSnapshot(
            environmentId: "env-test",
            repoPath: "/repo/goat",
            currentBranch: "feat/git-write",
            hasMergeConflicts: hasMergeConflicts,
            files: files ?? [
                GitWorkingFile(
                    path: "src/staged.swift",
                    status: .modified,
                    staged: true,
                    unstaged: false,
                    untracked: false,
                    conflicted: false
                ),
                GitWorkingFile(
                    path: "src/unstaged.swift",
                    status: .modified,
                    staged: false,
                    unstaged: true,
                    untracked: false,
                    conflicted: false
                ),
                GitWorkingFile(
                    path: "src/new_file.swift",
                    status: .untracked,
                    staged: false,
                    unstaged: false,
                    untracked: true,
                    conflicted: false
                ),
            ],
            branches: ["feat/git-write", "goat2", "main"],
            worktrees: [
                GitWorktreeSummary(path: "/repo/goat", branch: "feat/git-write", headSha: "1111111", isCurrent: true),
                GitWorktreeSummary(path: "/repo/goat-wt2", branch: "goat2", headSha: "2222222", isCurrent: false),
            ]
        )
    }

    @MainActor
    func testStageAndUnstageFlowAndPathValidation() async throws {
        let clock = GitWriteTestClock()
        let client = PreviewGitWriteClient(snapshot: Self.makeSnapshot())
        let vm = GitWriteViewModel(client: client, nowProvider: { clock.now() })

        await vm.load()
        XCTAssertEqual(vm.stagedFiles.map(\.path), ["src/staged.swift"])
        XCTAssertEqual(vm.unstagedFiles.map(\.path), ["src/new_file.swift", "src/unstaged.swift"])

        // Toggle selection + stageSelected
        vm.toggleStageSelection("src/unstaged.swift")
        vm.toggleStageSelection("src/new_file.swift")
        XCTAssertEqual(vm.selectedStagePaths, ["src/unstaged.swift", "src/new_file.swift"])
        await vm.stageSelected()
        XCTAssertTrue(vm.selectedStagePaths.isEmpty)
        XCTAssertEqual(vm.stagedFiles.count, 3)
        XCTAssertTrue(vm.unstagedFiles.isEmpty)

        // Toggle unstage selection + unstageSelected
        vm.toggleUnstageSelection("src/new_file.swift")
        await vm.unstageSelected()
        XCTAssertTrue(vm.selectedUnstagePaths.isEmpty)
        XCTAssertEqual(vm.unstagedFiles.map(\.path), ["src/new_file.swift"])
        XCTAssertEqual(vm.unstagedFiles.first?.status, .untracked)

        // Single-file stage and unstage
        await vm.stageSingleFile("src/new_file.swift")
        XCTAssertEqual(vm.stagedFiles.count, 3)
        await vm.unstageSingleFile("src/staged.swift")
        XCTAssertEqual(vm.unstagedFiles.map(\.path), ["src/staged.swift"])

        // Invalid repo-relative paths rejected per Rust validation rules
        let invalidPaths = ["", "/etc/passwd", "\\win\\path", "C:\\foo.txt", ":!foo", ".", "./a", "../escape", "src/*.swift", "a//b", "a/\0b"]
        for bad in invalidPaths {
            do {
                _ = try await client.stage(paths: [bad])
                XCTFail("Expected invalidPath for \(bad)")
            } catch let error as GitWriteDomainError {
                guard case .invalidPath = error else {
                    return XCTFail("Expected .invalidPath for \(bad), got \(error)")
                }
            }
        }
    }

    @MainActor
    func testCommitValidationMergeConflictGuardAndSuccessfulCommit() async {
        let clock = GitWriteTestClock()
        let client = PreviewGitWriteClient(snapshot: Self.makeSnapshot())
        let vm = GitWriteViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        // 1. Empty subject rejected
        vm.commitDraft = GitCommitDraft(subject: "   ", body: "", amend: false)
        XCTAssertEqual(vm.commitValidationError, .emptyCommitMessage)
        XCTAssertFalse(vm.canCommit)
        await vm.commit()
        XCTAssertEqual(vm.lastError, .emptyCommitMessage)

        // 2. Subject > 500 chars rejected
        vm.commitDraft = GitCommitDraft(subject: String(repeating: "a", count: MAX_COMMIT_SUBJECT_CHARS + 1))
        XCTAssertEqual(vm.commitValidationError, .commitMessageTooLong(actual: 501, limit: 500))
        await vm.commit()
        XCTAssertEqual(vm.lastError, .commitMessageTooLong(actual: 501, limit: 500))

        // 3. Body > 64 KiB rejected
        vm.commitDraft = GitCommitDraft(
            subject: "Valid subject",
            body: String(repeating: "x", count: MAX_COMMIT_BODY_BYTES + 1)
        )
        XCTAssertEqual(
            vm.commitValidationError,
            .commitMessageTooLong(actual: MAX_COMMIT_BODY_BYTES + 1, limit: MAX_COMMIT_BODY_BYTES)
        )

        // 4. Successful commit clears staged files and resets draft
        vm.commitDraft = GitCommitDraft(subject: "Add M4-B Git Write iOS surface", body: "Verified parity.", amend: false)
        XCTAssertNil(vm.commitValidationError)
        XCTAssertTrue(vm.canCommit)
        await vm.commit()
        XCTAssertNil(vm.lastError)
        XCTAssertTrue(vm.stagedFiles.isEmpty)
        XCTAssertEqual(vm.commitDraft, GitCommitDraft())

        // 5. No staged files rejected unless amend == true
        vm.commitDraft = GitCommitDraft(subject: "Another commit", body: "", amend: false)
        XCTAssertEqual(vm.commitValidationError, .noStagedFiles)
        await vm.commit()
        XCTAssertEqual(vm.lastError, .noStagedFiles)

        vm.commitDraft = GitCommitDraft(subject: "Amend commit message", body: "", amend: true)
        XCTAssertNil(vm.commitValidationError)
        await vm.commit()
        XCTAssertNil(vm.lastError)

        // 6. Merge conflict blocks commit
        let conflictClient = PreviewGitWriteClient(snapshot: Self.makeSnapshot(hasMergeConflicts: true))
        let conflictVM = GitWriteViewModel(client: conflictClient, nowProvider: { clock.now() })
        await conflictVM.load()
        conflictVM.commitDraft = GitCommitDraft(subject: "Should be blocked")
        XCTAssertEqual(conflictVM.commitValidationError, .mergeConflict)
        await conflictVM.commit()
        XCTAssertEqual(conflictVM.lastError, .mergeConflict)
    }

    @MainActor
    func testBranchValidationCheckoutAndCreate() async {
        let clock = GitWriteTestClock()
        let client = PreviewGitWriteClient(snapshot: Self.makeSnapshot())
        let vm = GitWriteViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        // Invalid git ref names rejected
        for bad in ["", "-bad", "/lead", "trail/", "a..b", "a//b", "foo.lock", "@", "a@{1}", "has space", "a/.hidden", "bad~1"] {
            await vm.createBranch(name: bad, checkout: true)
            if case .invalidBranchName = vm.lastError {
                // expected
            } else {
                XCTFail("Expected .invalidBranchName for '\(bad)', got \(String(describing: vm.lastError))")
            }
        }

        // Duplicate branch rejected
        await vm.createBranch(name: "main", checkout: false)
        XCTAssertEqual(vm.lastError, .branchAlreadyExists(branch: "main"))

        // Valid create + checkout
        await vm.createBranch(name: "feat/new-branch", checkout: true)
        XCTAssertNil(vm.lastError)
        XCTAssertEqual(vm.snapshot?.currentBranch, "feat/new-branch")
        XCTAssertTrue(vm.snapshot?.branches.contains("feat/new-branch") == true)

        // Checkout existing branch
        await vm.checkoutBranch("goat2")
        XCTAssertNil(vm.lastError)
        XCTAssertEqual(vm.snapshot?.currentBranch, "goat2")

        // Merge conflict blocks checkout and create+checkout, allows create without checkout
        let conflictClient = PreviewGitWriteClient(snapshot: Self.makeSnapshot(hasMergeConflicts: true))
        let conflictVM = GitWriteViewModel(client: conflictClient, nowProvider: { clock.now() })
        await conflictVM.load()
        await conflictVM.checkoutBranch("main")
        XCTAssertEqual(conflictVM.lastError, .mergeConflict)
        await conflictVM.createBranch(name: "feat/blocked", checkout: true)
        XCTAssertEqual(conflictVM.lastError, .mergeConflict)
        await conflictVM.createBranch(name: "feat/no-checkout", checkout: false)
        XCTAssertNil(conflictVM.lastError)
        XCTAssertTrue(conflictVM.snapshot?.branches.contains("feat/no-checkout") == true)
    }

    @MainActor
    func testWorktreeCreateSwitchAndConfirmationInvalidation() async throws {
        let clock = GitWriteTestClock()
        let client = PreviewGitWriteClient(snapshot: Self.makeSnapshot())
        let vm = GitWriteViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        // Invalid worktree paths rejected
        for badPath in ["", "   ", "/repo/../escape", "a/../b"] {
            await vm.createWorktree(branch: "feat/wt", path: badPath)
            if case .worktreePathInvalid = vm.lastError {
                // expected
            } else {
                XCTFail("Expected .worktreePathInvalid for '\(badPath)', got \(String(describing: vm.lastError))")
            }
        }

        // Create worktree succeeds
        await vm.createWorktree(branch: "feat/wt-new", path: "/repo/goat-wt-new")
        XCTAssertNil(vm.lastError)
        XCTAssertTrue(vm.snapshot?.worktrees.contains(where: { $0.path == "/repo/goat-wt-new" }) == true)

        // Mint confirmation token before switching worktree
        let oldChallenge = try await client.requestConfirmation(
            action: .discardChanges,
            targets: ["src/unstaged.swift"],
            nowMs: clock.now()
        )

        // Switch worktree invalidates prior confirmation tokens and updates active worktree
        await vm.switchWorktree(path: "/repo/goat-wt2")
        XCTAssertNil(vm.lastError)
        XCTAssertEqual(vm.snapshot?.repoPath, "/repo/goat-wt2")
        XCTAssertEqual(vm.snapshot?.currentBranch, "goat2")
        XCTAssertEqual(vm.snapshot?.worktrees.first(where: \.isCurrent)?.path, "/repo/goat-wt2")

        do {
            _ = try await client.discardChanges(
                paths: ["src/unstaged.swift"],
                confirmationToken: oldChallenge.token,
                nowMs: clock.now()
            )
            XCTFail("Expected old token to be invalidated after switching worktree")
        } catch let error as GitWriteDomainError {
            XCTAssertEqual(error, .invalidConfirmationToken)
        }
    }

    @MainActor
    func testSingleUseConfirmationChallengeDiscardAndStashSecurityFence() async throws {
        let clock = GitWriteTestClock(startMs: 1_700_000_000_000)
        let client = PreviewGitWriteClient(snapshot: Self.makeSnapshot())
        let vm = GitWriteViewModel(client: client, nowProvider: { clock.now() })
        await vm.load()

        // 1. Missing token rejected fail-closed
        do {
            _ = try await client.discardChanges(paths: ["src/unstaged.swift"], confirmationToken: nil, nowMs: clock.now())
            XCTFail("Expected .confirmationRequired for nil token")
        } catch let error as GitWriteDomainError {
            XCTAssertEqual(error, .confirmationRequired(action: .discardChanges, target: "discard 1 file(s)"))
        }

        // 2. Request discard confirmation + verify TTL, deterministic FNV-1a, and token format
        XCTAssertEqual(GitWriteValidation.fnv1a64(""), 0xcbf2_9ce4_8422_2325)
        XCTAssertEqual(GitWriteValidation.fnv1a64("foobar"), 0x8594_4171_f739_67e8)
        await vm.requestDiscardConfirmation(paths: ["src/unstaged.swift"])
        let issuedChallenge = try XCTUnwrap(vm.activeConfirmation?.challenge)
        XCTAssertTrue(issuedChallenge.token.hasPrefix("gitc_"))
        XCTAssertEqual(issuedChallenge.expiresAtMs, issuedChallenge.issuedAtMs + CONFIRMATION_TTL_MS)
        clock.advance(by: 15_000)
        XCTAssertEqual(vm.remainingConfirmationSeconds(), 45)

        // 3. Mismatched targets rejected (token remains unconsumed for mismatched attempt)
        do {
            _ = try await client.discardChanges(
                paths: ["src/new_file.swift"],
                confirmationToken: issuedChallenge.token,
                nowMs: clock.now()
            )
            XCTFail("Expected .invalidConfirmationToken for mismatched targets")
        } catch let error as GitWriteDomainError {
            XCTAssertEqual(error, .invalidConfirmationToken)
        }

        // 4. Arm and consume valid token once via ViewModel
        vm.setConfirmationArmed(true)
        XCTAssertTrue(vm.isConfirmationArmed)
        await vm.confirmPendingChallenge()
        XCTAssertNil(vm.lastError)
        XCTAssertNil(vm.activeConfirmation)
        XCTAssertFalse(vm.unstagedFiles.contains(where: { $0.path == "src/unstaged.swift" }))

        // 5. Replay of consumed token rejected with .invalidConfirmationToken
        do {
            _ = try await client.discardChanges(
                paths: ["src/unstaged.swift"],
                confirmationToken: issuedChallenge.token,
                nowMs: clock.now()
            )
            XCTFail("Expected replay rejection")
        } catch let error as GitWriteDomainError {
            XCTAssertEqual(error, .invalidConfirmationToken)
        }

        // 6. Expired token rejected with .confirmationExpired
        await vm.requestStashConfirmation(message: "wip", includeUntracked: false)
        let stashChallenge = try XCTUnwrap(vm.activeConfirmation?.challenge)
        clock.advance(by: CONFIRMATION_TTL_MS + 1)
        XCTAssertEqual(vm.remainingConfirmationSeconds(), 0)
        await vm.confirmPendingChallenge()
        XCTAssertEqual(vm.lastError, .confirmationExpired)
        XCTAssertNil(vm.activeConfirmation)
        // Verify expired token is also purged on direct retry
        do {
            _ = try await client.stash(message: "wip", includeUntracked: false, confirmationToken: stashChallenge.token, nowMs: clock.now())
            XCTFail("Expected expired token to be purged")
        } catch let error as GitWriteDomainError {
            XCTAssertEqual(error, .invalidConfirmationToken)
        }

        // 7. Cancel pending challenge leaves working tree untouched, then fresh stash with includeUntracked succeeds
        await vm.requestStashConfirmation(message: "save all", includeUntracked: true)
        let stashToken = try XCTUnwrap(vm.activeConfirmation?.challenge.token)
        // Mismatched includeUntracked rejected
        do {
            _ = try await client.stash(message: "save all", includeUntracked: false, confirmationToken: stashToken, nowMs: clock.now())
            XCTFail("Expected mismatch for includeUntracked")
        } catch let error as GitWriteDomainError {
            XCTAssertEqual(error, .invalidConfirmationToken)
        }
        vm.cancelPendingChallenge()
        XCTAssertNil(vm.activeConfirmation)
        XCTAssertFalse(vm.snapshot?.files.isEmpty ?? true)

        await vm.requestStashConfirmation(message: "save all", includeUntracked: true)
        await vm.confirmPendingChallenge()
        XCTAssertNil(vm.lastError)
        XCTAssertTrue(vm.snapshot?.files.isEmpty == true)
    }

    @MainActor
    func testOfflineInitialLoadAndMidSessionDisconnect() async {
        let clock = GitWriteTestClock()
        let offlineClient = PreviewGitWriteClient(snapshot: Self.makeSnapshot(), isOffline: true)
        let offlineVM = GitWriteViewModel(client: offlineClient, nowProvider: { clock.now() })

        await offlineVM.load()
        if case .offline(let message) = offlineVM.loadState {
            XCTAssertFalse(message.isEmpty)
        } else {
            XCTFail("Expected .offline loadState, got \(offlineVM.loadState)")
        }
        if case .offline = offlineVM.lastError {
            // expected
        } else {
            XCTFail("Expected .offline lastError")
        }

        // Reconnect and load, then go offline before mutating
        await offlineClient.setOffline(false)
        await offlineVM.load()
        XCTAssertNotNil(offlineVM.snapshot)

        await offlineClient.setOffline(true)
        await offlineVM.stageSingleFile("src/unstaged.swift")
        if case .offline = offlineVM.lastError {
            // expected
        } else {
            XCTFail("Expected .offline error on mutation while disconnected")
        }
        XCTAssertEqual(offlineVM.feedback?.isError, true)
        // Loaded snapshot remains intact so user can retry when reconnected
        XCTAssertNotNil(offlineVM.snapshot)
    }
}
