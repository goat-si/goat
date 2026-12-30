import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 17 Wave-1 Lane D+E red-first verification suite covering:
/// 1. P0 S5-02 Foreground Push Suppression (`ForegroundNotificationPolicy` / `GoatAppDelegate`)
/// 2. P0 S3-02 Multi-Host OS Badge Guard (`MultiHostBadgeCoordinator` / `GoatAppDelegate`)
/// 3. P0 S1-01 `onScreen` Presence Tracking (`OnScreenPresenceResolver` / `GoatAppRootView`)
/// 4. P1 Library Parity (Online-machine fallback for Library & PullRequests, real Bot Notes footer
///    + Notes reachability, Bot Files access, and Archived thread delete in Library).
@MainActor
final class Build17LibraryPushBadgeTests: XCTestCase {
    // MARK: - 2. P0 S3-02 Multi-Host OS Badge Guard

    func testNotificationEnvironmentIDExtractionFromUserInfoAndScopedThreadID() {
        XCTAssertEqual(
            MultiHostBadgeCoordinator.notificationEnvironmentID(from: ["environmentId": "env-mac-1"]),
            "env-mac-1"
        )
        XCTAssertEqual(
            MultiHostBadgeCoordinator.notificationEnvironmentID(from: ["data": ["machine_id": "env-linux-2"]]),
            "env-linux-2"
        )
        let scoped = HostScopedThreadID.format(environmentID: "env-mac-3", threadID: "thr-88")
        XCTAssertEqual(
            MultiHostBadgeCoordinator.notificationEnvironmentID(from: [:], fallbackThreadID: scoped),
            "env-mac-3"
        )
    }

    // MARK: - 4B, 4C, 4D. Real Bot Notes Footer, Bot Files Access & Archived Thread Delete in Library

    func testLibraryArchivedThreadsDeleteRemovesConfirmedThreadAndPreservesOnFailure() async {
        let t1 = ThreadSummary(
            id: "env-studio::thr-arch-1",
            title: "Old migration",
            projectName: "goat2",
            machineName: "Mac Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: true,
            machineID: "env-studio"
        )
        let t2 = ThreadSummary(
            id: "env-studio::thr-arch-2",
            title: "Release notes",
            projectName: "goat2",
            machineName: "Mac Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: true,
            machineID: "env-studio"
        )
        let client = Build17StubLibraryClient(
            botNotes: BotNotesSnapshot(revision: nil, notes: []),
            botFiles: [],
            archivedThreads: [t1, t2]
        )
        let model = LibraryArchivedThreadsModel(client: client, machineID: "env-studio")
        await model.load()
        XCTAssertEqual(model.threads.map(\.id), [t1.id, t2.id])

        model.requestDelete(t1)
        XCTAssertEqual(model.pendingDelete?.id, t1.id)
        await model.confirmDelete(connected: true)
        XCTAssertNil(model.pendingDelete)
        XCTAssertEqual(model.threads.map(\.id), [t2.id])
        let deleted = await client.deletedThreadIDs
        XCTAssertEqual(deleted, [t1.id])

        // Error path must retain the row and expose an error message.
        await client.setDeleteError(GoatCoreError.rpcFailure(message: "permission denied"))
        model.requestDelete(t2)
        await model.confirmDelete(connected: true)
        XCTAssertEqual(model.threads.map(\.id), [t2.id])
        XCTAssertNotNil(model.errorMessage)
    }

    // MARK: - R2 C-Gate Regression Tests (P1-4, P1-6, P1-7, P2-1, P2-2, P2-4)

    func testSilentDismissDeduplicationAndBotFileIdentityAndOfflineErrorClassification() {
        // P2-2: Silent dismiss dedup by eventId and (env, seq).
        let coordinator = MultiHostBadgeCoordinator { _ in }
        let pushWithEvent: [AnyHashable: Any] = ["type": "dismiss", "eventId": "ev-99", "environmentId": "env-a", "badgeCount": 0]
        XCTAssertTrue(coordinator.shouldProcessSilentDismiss(userInfo: pushWithEvent))
        XCTAssertFalse(coordinator.shouldProcessSilentDismiss(userInfo: pushWithEvent))

        let pushWithSeq: [AnyHashable: Any] = ["type": "dismiss", "environmentId": "env-a", "sequence": 42]
        XCTAssertTrue(coordinator.shouldProcessSilentDismiss(userInfo: pushWithSeq))
        XCTAssertFalse(coordinator.shouldProcessSilentDismiss(userInfo: pushWithSeq))

        // P2-1: LibraryBotFileEntry.id prefers artifactID over relativePath to avoid duplicate-filename collisions.
        let fileA = LibraryBotFileEntry(relativePath: "markdown/Report.md", artifactID: "art-1")
        let fileB = LibraryBotFileEntry(relativePath: "markdown/Report.md", artifactID: "art-2")
        XCTAssertNotEqual(fileA.id, fileB.id)
        XCTAssertEqual(fileA.id, "art-1")

        // P1-7: Offline error classifier rejects 404/auth errors and accepts .environmentOffline.
        XCTAssertTrue(PullRequestEnvironmentFallback.isOfflineError(GoatCoreError.environmentOffline(environmentID: "env-off")))
        XCTAssertFalse(PullRequestEnvironmentFallback.isOfflineError(GoatCoreError.authExpired(environmentID: "env-a")))
        XCTAssertFalse(PullRequestEnvironmentFallback.isOfflineError(GoatCoreError.rpcFailure(message: "404 Not Found")))
    }
}

// MARK: - Test Doubles

private actor Build17StubLibraryClient: GoatLibraryClientProtocol {
    private let botNotes: BotNotesSnapshot
    private let botFiles: [LibraryBotFileEntry]
    private var archived: [ThreadSummary]
    private(set) var deletedThreadIDs: [String] = []
    private(set) var lastRequestedBotNotesBotID: String?
    private var deleteError: (any Error)?

    init(botNotes: BotNotesSnapshot, botFiles: [LibraryBotFileEntry], archivedThreads: [ThreadSummary]) {
        self.botNotes = botNotes
        self.botFiles = botFiles
        self.archived = archivedThreads
    }

    func setDeleteError(_ error: (any Error)?) { deleteError = error }

    func loadLibraryProjects(machineID: String) async -> [LibraryProject] { [] }
    func loadPhoneCapabilities(machineID: String) async throws -> [String]? { [] }
    func loadHostMemorySnapshot(machineID: String) async throws -> HostMemorySnapshot { .unavailable }
    func readHostMemoryFile(machineID: String, path: String) async throws -> HostMemoryFileDocument {
        throw HostMemoryLocalError.readUnavailable
    }
    func loadBotNotes(machineID: String, botID: String) async throws -> BotNotesSnapshot {
        lastRequestedBotNotesBotID = botID
        return botNotes
    }
    func loadBotFiles(machineID: String) async throws -> [LibraryBotFileEntry] { botFiles }
    func loadArchivedThreads(machineID: String) async -> [ThreadSummary] { archived }
    func deleteArchivedThread(machineID: String, threadID: String) async throws {
        if let deleteError { throw deleteError }
        deletedThreadIDs.append(threadID)
        archived.removeAll { $0.id == threadID }
    }
}
