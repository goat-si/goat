import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 23 L5, composer and thread search slice.
@MainActor
final class Build23ThreadDetailSteerSyncComposerTests: XCTestCase {

    // MARK: - 7. A search hit is loaded and jumped to

    func testLoadingForAHitIsBoundedAndFailuresAreNamed() async {
        let endless = FakePages(foundAfter: .max)
        let bounded = await ThreadHistoryJumpLoader.run(endless.source, pause: .zero)
        XCTAssertEqual(bounded, .notFound(.pageLimit))
        XCTAssertEqual(endless.loads, ThreadHistoryJumpLoader.maxPages)

        let failing = FakePages(foundAfter: .max)
        failing.failure = "offline"
        let failed = await ThreadHistoryJumpLoader.run(failing.source, pause: .zero)
        XCTAssertEqual(failed, .notFound(.loadFailed("offline")))

        let short = FakePages(foundAfter: .max)
        short.pageCount = 2
        let exhausted = await ThreadHistoryJumpLoader.run(short.source, pause: .zero)
        XCTAssertEqual(exhausted, .notFound(.notInHistory))
        XCTAssertEqual(short.loads, 2)

        let folded = FakePages(foundAfter: .max)
        folded.pageCount = 0
        folded.deferredRuns = ["r1", "r2"]
        folded.foundInRun = "r2"
        let unfolded = await ThreadHistoryJumpLoader.run(folded.source, pause: .zero)
        XCTAssertEqual(unfolded, .found)
    }

    func testCancellingAJumpStopsLoading() async {
        let pages = FakePages(foundAfter: .max)
        let controller = ThreadHistoryJumpController()
        pages.onLoad = { if pages.loads == 2 { controller.cancel() } }
        var revealed = false
        controller.start(source: pages.source) { revealed = true }
        await controller.waitForCompletion()
        XCTAssertEqual(pages.loads, 2)
        XCTAssertEqual(controller.phase, .idle)
        XCTAssertFalse(revealed)
    }

    // MARK: - Fixtures

    nonisolated static func pullRequest(number: Int, title: String) -> PullRequestListEntry {
        PullRequestListEntry(
            environmentId: "env", projectId: "p1", repository: "o/r", number: number, title: title,
            url: "https://github.com/o/r/pull/\(number)", state: .open, headBranch: "b\(number)", baseBranch: "main", headSha: "s"
        )
    }

    nonisolated static func file(_ id: String) -> ComposerAttachmentItem {
        ComposerAttachmentItem(id: id, fileName: "\(id).pdf", mimeType: "application/pdf", sizeLabel: "1 KB", localURI: "")
    }

    nonisolated static func message(_ id: String) -> ThreadMessageItem {
        ThreadMessageItem(id: id, role: .assistant, authorLabel: "GOAT", body: "body \(id)", timestampLabel: "", isStreaming: false)
    }

    nonisolated static let models: [ComposerModelOption] = [
        ComposerModelOption(id: "claude-opus-5", displayName: "Claude Opus 5", providerLabel: "Claude", providerInstanceID: "claude"),
        ComposerModelOption(id: "gpt-6", displayName: "GPT 6", providerLabel: "Codex", providerInstanceID: "codex"),
        ComposerModelOption(id: "gpt-5", displayName: "GPT 5", providerLabel: "Codex", providerInstanceID: "codex", isLegacy: true),
        ComposerModelOption(id: "gpt-h", displayName: "GPT Hidden", providerLabel: "Codex", providerInstanceID: "codex", isHidden: true),
        ComposerModelOption(id: "gemini", displayName: "Gemini", providerLabel: "Antigravity", providerInstanceID: "anti"),
    ]

    nonisolated static func accounts(
        codexEnabled: Bool = true, codexStatus: String = "ready", antigravityAuth: String = "authenticated"
    ) -> SettingsProviderEnvironment {
        func account(_ id: String, _ driver: String, enabled: Bool = true, status: String = "ready", auth: String = "authenticated") -> SettingsProviderAccount {
            SettingsProviderAccount(
                instanceID: id, driver: driver, displayName: nil, enabled: enabled, installed: true, authStatus: auth,
                authType: nil, email: nil, canLogout: nil, canAuthenticate: nil, documentationURL: nil, modelRoute: nil, status: status
            )
        }
        return SettingsProviderEnvironment(
            id: "env", label: "Mac", canManageProviders: false, canMutateProviderInstance: false, canRefreshProviders: false,
            canRemoveAuthMethod: false, supportsProviderInstancePreconditions: false, providerInstances: [:],
            providers: [
                account("claude", "claudeAgent"),
                account("codex", "codex", enabled: codexEnabled, status: codexStatus),
                account("anti", "antigravity", auth: antigravityAuth),
            ]
        )
    }
}

/// Counts the older-page loads a jump makes and says when its message has arrived.
@MainActor
private final class FakePages {
    var loads = 0
    var pageCount = Int.max
    var failure: String?
    var deferredRuns: [String] = []
    var foundInRun: String?
    var onLoad: () -> Void = {}
    private let foundAfter: Int
    private var openedRuns: Set<String> = []

    init(foundAfter: Int) { self.foundAfter = foundAfter }

    var source: ThreadHistoryJumpSource {
        ThreadHistoryJumpSource(
            isPresent: { self.loads >= self.foundAfter || self.foundInRun.map(self.openedRuns.contains) == true },
            hasMore: { self.loads < self.pageCount },
            isBusy: { false },
            loadOlder: {
                self.loads += 1
                self.onLoad()
                return self.failure == nil
            },
            errorMessage: { self.failure },
            deferredRunIDs: { self.deferredRuns },
            loadDeferred: { self.openedRuns.insert($0) }
        )
    }
}
