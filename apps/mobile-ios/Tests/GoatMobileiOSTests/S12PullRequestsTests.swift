import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Lane S12 Pull Requests parity tests: route registration (13 RN routes), account menu entry point,
/// per-environment filter persistence (U5-25), saved views, query/activity/file rules, word wrap (U5-30),
/// detail tab reset (U5-26), thread linked PRs, and anti-fabrication checks (TICKET-19, U5-23..U5-29).
@MainActor
final class S12PullRequestsTests: XCTestCase {
    private let sampleTarget = GoatPullRequestTarget(
        environmentId: "mac-studio",
        projectId: "proj-goat",
        repository: "goat-si/goat",
        number: 6528
    )

    // MARK: - Per-Environment Filter Persistence & Saved Views (U5-25)

    func testFiltersPersistPerEnvironmentAcrossRelaunch() {
        let storage = MemoryPullRequestStorage()
        let settings = SettingsPreferences(storage: MemoryPreferenceStorage())
        let store1 = PullRequestPreferencesStore(storage: storage, settingsPreferences: settings)

        store1.selectEnvironment("mac-studio")
        store1.updateControls { $0.state = .closed; $0.involvement = .authored }
        store1.selectEnvironment("cc-linux-01")
        store1.updateControls { $0.state = .merged; $0.filters.checks = .failing }

        let store2 = PullRequestPreferencesStore(storage: storage, settingsPreferences: settings)
        XCTAssertEqual(store2.selectedEnvironmentId, "cc-linux-01")
        XCTAssertEqual(store2.activeControls.state, .merged)
        XCTAssertEqual(store2.activeControls.filters.checks, .failing)

        store2.selectEnvironment("mac-studio")
        XCTAssertEqual(store2.activeControls.state, .closed)
        XCTAssertEqual(store2.activeControls.involvement, .authored)
    }

    func testSavedViewsCRUDLimitAndUnreadableRecovery() {
        let storage = MemoryPullRequestStorage()
        storage.saveData(Data("not-json-array".utf8), forKey: "goat.pr.pullRequestSavedViews")
        let settings = SettingsPreferences(storage: MemoryPreferenceStorage())
        let unreadableStore = PullRequestPreferencesStore(storage: storage, settingsPreferences: settings)
        XCTAssertEqual(unreadableStore.savedViewsStatus, .unreadable)
        XCTAssertFalse(unreadableStore.canAddSavedView)

        unreadableStore.clearUnreadableSavedViews()
        XCTAssertEqual(unreadableStore.savedViewsStatus, .ok)
        XCTAssertTrue(unreadableStore.canAddSavedView)

        let created = unreadableStore.createSavedView(
            name: "PRs Requesting My Review",
            environmentId: "mac-studio",
            controls: PullRequestListControls(state: .open, involvement: .reviewing),
            query: "label:ios"
        )
        XCTAssertNotNil(created)
        XCTAssertNil(unreadableStore.createSavedView(
            name: "prs requesting my review",
            environmentId: nil,
            controls: .defaultControls,
            query: ""
        ), "Duplicate case-insensitive view name must be rejected")

        if let id = created?.id {
            XCTAssertTrue(unreadableStore.renameSavedView(id: id, to: "My iOS Reviews"))
            XCTAssertEqual(unreadableStore.savedViews.first?.name, "My iOS Reviews")
            unreadableStore.deleteSavedView(id: id)
            XCTAssertTrue(unreadableStore.savedViews.isEmpty)
        }
    }

    // MARK: - Anti-Fabrication & Pass-6 Parity Guards (TICKET-19, U5-23..U5-29, P6G4-01..13)

    func testReviewDraftsPersistAcrossCoordinatorRelaunch() {
        let storage = MemoryPullRequestStorage()
        let settings = SettingsPreferences(storage: MemoryPreferenceStorage())
        let prefs1 = PullRequestPreferencesStore(storage: storage, settingsPreferences: settings)
        let coord1 = PullRequestCoordinatorStore(client: PreviewGoatCoreClient(), preferences: prefs1)

        let inline = PendingReviewComment(
            id: "draft-1",
            path: "apps/mobile-ios/README.md",
            oldPath: nil,
            position: .added(newLine: 42),
            headSHA: "abc1234",
            code: "+let x = 1",
            body: "Add unit test"
        )
        coord1.updateDraft(for: sampleTarget) { draft in
            draft.summary = "Looks solid overall"
            draft.comment = "Follow-up note"
            draft.comments = [inline]
            draft.replacingDraftID = "draft-1"
        }

        let prefs2 = PullRequestPreferencesStore(storage: storage, settingsPreferences: settings)
        let coord2 = PullRequestCoordinatorStore(client: PreviewGoatCoreClient(), preferences: prefs2)
        let restored = coord2.draft(for: sampleTarget)
        XCTAssertEqual(restored.summary, "Looks solid overall")
        XCTAssertEqual(restored.comment, "Follow-up note")
        XCTAssertEqual(restored.comments, [inline])
        XCTAssertEqual(restored.replacingDraftID, "draft-1")

        coord2.updateDraft(for: sampleTarget) { $0 = PullRequestReviewDraftState() }
        let prefs3 = PullRequestPreferencesStore(storage: storage, settingsPreferences: settings)
        let coord3 = PullRequestCoordinatorStore(client: PreviewGoatCoreClient(), preferences: prefs3)
        XCTAssertTrue(coord3.draft(for: sampleTarget).isEmpty)
    }

    func testStackMergeEvaluatorGuardsAndConfirmation() {
        let l1 = PullRequestStackLayer(projectId: "p", repository: "r", number: 10, headBranch: "b1", headSha: "sha1", state: .open, isDraft: false, position: 1, total: 2)
        let l2 = PullRequestStackLayer(projectId: "p", repository: "r", number: 11, headBranch: "b2", headSha: "sha2", state: .open, isDraft: false, position: 2, total: 2, isCurrent: true)
        let freshStack = PullRequestStackRecord(number: 10, baseBranch: "main", layers: [l1, l2], isFresh: true)

        let ready = PullRequestStackMergeEvaluator.evaluate(stack: freshStack, number: 11, singular: "pull request", supportsStackActions: true, isStackLoaded: true, stackLoadError: nil)
        XCTAssertNil(ready.blockedReason)
        XCTAssertEqual(ready.layers.map(\.number), [10, 11])
        XCTAssertEqual(ready.heads, [PullRequestStackExpectedHead(number: 10, headSha: "sha1"), PullRequestStackExpectedHead(number: 11, headSha: "sha2")])

        let unsupported = PullRequestStackMergeEvaluator.evaluate(stack: freshStack, number: 11, singular: "pull request", supportsStackActions: false, isStackLoaded: true, stackLoadError: nil)
        XCTAssertEqual(unsupported.blockedReason, "This environment can display stacks but cannot merge them.")

        let stale = PullRequestStackMergeEvaluator.evaluate(stack: PullRequestStackRecord(number: 10, baseBranch: "main", layers: [l1, l2], isFresh: false), number: 11, singular: "pull request", supportsStackActions: true, isStackLoaded: true, stackLoadError: nil)
        XCTAssertEqual(stale.blockedReason, "Refresh the stack before merging.")

        let failedRefresh = PullRequestStackMergeEvaluator.evaluate(stack: freshStack, number: 11, singular: "pull request", supportsStackActions: true, isStackLoaded: false, stackLoadError: "offline")
        XCTAssertEqual(failedRefresh.blockedReason, "Refresh the stack before merging.")

        let draftLower = PullRequestStackLayer(projectId: "p", repository: "r", number: 10, headBranch: "b1", headSha: "sha1", state: .open, isDraft: true, position: 1, total: 2)
        let draftEval = PullRequestStackMergeEvaluator.evaluate(stack: PullRequestStackRecord(number: 10, baseBranch: "main", layers: [draftLower, l2], isFresh: true), number: 11, singular: "pull request", supportsStackActions: true, isStackLoaded: true, stackLoadError: nil)
        XCTAssertEqual(draftEval.blockedReason, "Mark every layer being merged ready for review.")

        let missingSha = PullRequestStackLayer(projectId: "p", repository: "r", number: 10, headBranch: "b1", headSha: nil, state: .open, isDraft: false, position: 1, total: 2)
        let missingShaEval = PullRequestStackMergeEvaluator.evaluate(stack: PullRequestStackRecord(number: 10, baseBranch: "main", layers: [missingSha, l2], isFresh: true), number: 11, singular: "pull request", supportsStackActions: true, isStackLoaded: true, stackLoadError: nil)
        XCTAssertEqual(missingShaEval.blockedReason, "Refresh the stack to load its latest revisions before merging.")
    }
}
