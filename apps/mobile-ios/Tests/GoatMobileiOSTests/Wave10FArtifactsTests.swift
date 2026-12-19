import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import UniformTypeIdentifiers
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif

/// Thread-safe mock service supporting controlled async suspension, cancellation,
/// conflict injection, and call recording for deterministic Wave 10F-iOS Artifacts tests.
private actor TestArtifactsService: GoatArtifactsServiceProtocol {
    var recordsByID: [String: GoatArtifactRecord]
    var listCallCount: Int = 0
    var fetchCallCount: Int = 0
    var renameCallCount: Int = 0
    var deleteCallCount: Int = 0
    var pinCallCount: Int = 0
    var starCallCount: Int = 0
    var restoreCallCount: Int = 0
    var lastRenameExpectedVersion: Int?
    var lastDeleteExpectedVersion: Int?
    var nextListError: (any Error)?
    var nextFetchError: (any Error)?
    var nextRenameError: (any Error)?
    var nextDeleteError: (any Error)?
    var nextPinError: (any Error)?

    private var listGates: [Int: CheckedContinuation<[GoatArtifactRecord], any Error>] = [:]
    private var pausedListCalls: Set<Int> = []
    private var fetchGates: [String: CheckedContinuation<GoatArtifactRecord, any Error>] = [:]
    private var pausedFetchKeys: Set<String> = []
    private var deleteGates: [String: CheckedContinuation<Void, any Error>] = [:]
    private var pausedDeleteIDs: Set<String> = []

    init(records: [GoatArtifactRecord]) {
        var map: [String: GoatArtifactRecord] = [:]
        for record in records {
            map[record.id] = record
        }
        self.recordsByID = map
    }

    func pauseListCall(_ callNumber: Int) {
        pausedListCalls.insert(callNumber)
    }

    func waitForPausedListCall(_ callNumber: Int) async {
        while listGates[callNumber] == nil {
            await Task.yield()
        }
    }

    func resumeListCall(_ callNumber: Int, with records: [GoatArtifactRecord]) {
        if let continuation = listGates.removeValue(forKey: callNumber) {
            continuation.resume(returning: records)
        }
    }

    func cancelListCall(_ callNumber: Int) {
        if let continuation = listGates.removeValue(forKey: callNumber) {
            continuation.resume(throwing: CancellationError())
        }
    }

    func pauseFetch(id: String, version: Int?) {
        pausedFetchKeys.insert(Self.fetchKey(id: id, version: version))
    }

    func waitForPausedFetch(id: String, version: Int?) async {
        let key = Self.fetchKey(id: id, version: version)
        while fetchGates[key] == nil {
            await Task.yield()
        }
    }

    func resumeFetch(id: String, version: Int?, with record: GoatArtifactRecord) {
        let key = Self.fetchKey(id: id, version: version)
        if let continuation = fetchGates.removeValue(forKey: key) {
            continuation.resume(returning: record)
        }
    }

    func cancelFetch(id: String, version: Int?) {
        let key = Self.fetchKey(id: id, version: version)
        if let continuation = fetchGates.removeValue(forKey: key) {
            continuation.resume(throwing: CancellationError())
        }
    }

    func pauseDelete(id: String) {
        pausedDeleteIDs.insert(id)
    }

    func waitForPausedDelete(id: String) async {
        while deleteGates[id] == nil {
            await Task.yield()
        }
    }

    func resumeDelete(id: String, throwing error: (any Error)? = nil) {
        if let continuation = deleteGates.removeValue(forKey: id) {
            if let error {
                continuation.resume(throwing: error)
            } else {
                recordsByID.removeValue(forKey: id)
                continuation.resume(returning: ())
            }
        }
    }

    func setNextListError(_ error: (any Error)?) {
        nextListError = error
    }

    func setNextFetchError(_ error: (any Error)?) {
        nextFetchError = error
    }

    func setNextRenameError(_ error: (any Error)?) {
        nextRenameError = error
    }

    func setNextDeleteError(_ error: (any Error)?) {
        nextDeleteError = error
    }

    func setNextPinError(_ error: (any Error)?) {
        nextPinError = error
    }

    func replaceRecord(_ record: GoatArtifactRecord) {
        recordsByID[record.id] = record
    }

    func listArtifacts() async throws -> [GoatArtifactRecord] {
        listCallCount += 1
        let call = listCallCount
        if pausedListCalls.remove(call) != nil {
            return try await withCheckedThrowingContinuation { continuation in
                listGates[call] = continuation
            }
        }
        if let error = nextListError {
            nextListError = nil
            throw error
        }
        return Array(recordsByID.values)
    }

    func fetchArtifact(id: String, version: Int?) async throws -> GoatArtifactRecord {
        fetchCallCount += 1
        let key = Self.fetchKey(id: id, version: version)
        if pausedFetchKeys.remove(key) != nil {
            return try await withCheckedThrowingContinuation { continuation in
                fetchGates[key] = continuation
            }
        }
        if let error = nextFetchError {
            nextFetchError = nil
            throw error
        }
        guard let record = recordsByID[id] else {
            throw GoatArtifactsServiceError.notFound(artifactId: id)
        }
        if let version {
            return record.withSelectedVersion(version)
        }
        return record
    }

    func renameArtifact(id: String, newTitle: String, expectedVersion: Int) async throws -> GoatArtifactRecord {
        renameCallCount += 1
        lastRenameExpectedVersion = expectedVersion
        if let error = nextRenameError {
            nextRenameError = nil
            throw error
        }
        guard var record = recordsByID[id] else {
            throw GoatArtifactsServiceError.notFound(artifactId: id)
        }
        guard record.latestVersion == expectedVersion else {
            throw GoatArtifactsServiceError.versionConflict(
                expectedVersion: expectedVersion,
                actualVersion: record.latestVersion,
                latestRecord: record
            )
        }
        record.title = newTitle
        record.updatedAt = Date(timeIntervalSince1970: 1_766_100_050)
        recordsByID[id] = record
        return record
    }

    func deleteArtifact(id: String, expectedVersion: Int) async throws {
        deleteCallCount += 1
        lastDeleteExpectedVersion = expectedVersion
        if pausedDeleteIDs.remove(id) != nil {
            return try await withCheckedThrowingContinuation { continuation in
                deleteGates[id] = continuation
            }
        }
        if let error = nextDeleteError {
            nextDeleteError = nil
            throw error
        }
        guard let record = recordsByID[id] else {
            throw GoatArtifactsServiceError.notFound(artifactId: id)
        }
        guard record.latestVersion == expectedVersion else {
            throw GoatArtifactsServiceError.versionConflict(
                expectedVersion: expectedVersion,
                actualVersion: record.latestVersion,
                latestRecord: record
            )
        }
        recordsByID.removeValue(forKey: id)
    }

    func setVersionPinned(id: String, version: Int, pinned: Bool) async throws -> GoatArtifactRecord {
        pinCallCount += 1
        if let error = nextPinError {
            nextPinError = nil
            throw error
        }
        guard var record = recordsByID[id] else {
            throw GoatArtifactsServiceError.notFound(artifactId: id)
        }
        if pinned {
            let currentPinnedCount = record.versionHistory.filter(\.isPinned).count
            if currentPinnedCount >= GoatArtifactConstants.maxPinnedVersions {
                throw GoatArtifactsServiceError.pinLimitReached(maxPinned: GoatArtifactConstants.maxPinnedVersions)
            }
        }
        record.versionHistory = record.versionHistory.map { entry in
            guard entry.version == version else { return entry }
            return GoatArtifactVersion(
                version: entry.version,
                versionId: entry.versionId,
                content: entry.content,
                contentSha256: entry.contentSha256,
                rawBytes: entry.rawBytes,
                changeSummary: entry.changeSummary,
                isPinned: pinned,
                createdAt: entry.createdAt
            )
        }
        record.isPinned = record.versionHistory.contains(where: \.isPinned)
        recordsByID[id] = record
        return record
    }

    func setStarred(id: String, starred: Bool) async throws -> GoatArtifactRecord {
        starCallCount += 1
        guard var record = recordsByID[id] else {
            throw GoatArtifactsServiceError.notFound(artifactId: id)
        }
        record.isStarred = starred
        recordsByID[id] = record
        return record
    }

    func restoreVersion(id: String, version: Int, expectedVersion: Int) async throws -> GoatArtifactRecord {
        restoreCallCount += 1
        guard var record = recordsByID[id] else {
            throw GoatArtifactsServiceError.notFound(artifactId: id)
        }
        guard record.latestVersion == expectedVersion else {
            throw GoatArtifactsServiceError.versionConflict(
                expectedVersion: expectedVersion,
                actualVersion: record.latestVersion,
                latestRecord: record
            )
        }
        guard let source = record.versionHistory.first(where: { $0.version == version }) else {
            throw GoatArtifactsServiceError.notFound(artifactId: id)
        }
        let nextVersion = record.latestVersion + 1
        let restored = GoatArtifactVersion(
            version: nextVersion,
            versionId: "\(id)_v\(nextVersion)",
            content: source.content,
            contentSha256: source.contentSha256,
            rawBytes: source.rawBytes,
            changeSummary: "Restored v\(version)",
            isPinned: false,
            createdAt: Date(timeIntervalSince1970: 1_766_100_100)
        )
        record.latestVersion = nextVersion
        record.version = nextVersion
        record.content = source.content
        record.versionHistory.insert(restored, at: 0)
        record.updatedAt = restored.createdAt
        recordsByID[id] = record
        return record
    }

    private static func fetchKey(id: String, version: Int?) -> String {
        "\(id)#\(version.map(String.init) ?? "latest")"
    }
}

@MainActor
final class Wave10FArtifactsTests: XCTestCase {
    private nonisolated static let referenceDate = Date(timeIntervalSince1970: 1_766_100_600)

    private func makeFixtures() -> [GoatArtifactRecord] {
        [
            GoatArtifactRecord(
                id: "art_report01",
                title: "Q4 Latency Architecture Brief",
                kind: .markdown,
                version: 3,
                latestVersion: 3,
                versionHistory: [
                    GoatArtifactVersion(
                        version: 3,
                        versionId: "ver_report_3",
                        content: "# Q4 Latency Brief\n\n- P95 relay RTT dropped to 18ms\n- Native iOS SQLite cutover verified",
                        contentSha256: "sha256:rep3",
                        rawBytes: 91,
                        changeSummary: "Added cutover metrics",
                        isPinned: true,
                        createdAt: Date(timeIntervalSince1970: 1_766_100_000)
                    ),
                    GoatArtifactVersion(
                        version: 2,
                        versionId: "ver_report_2",
                        content: "# Q4 Latency Brief (v2)\n\nDraft measurements before WAL quiesce.",
                        contentSha256: "sha256:rep2",
                        rawBytes: 63,
                        changeSummary: "Added draft benchmarks",
                        isPinned: false,
                        createdAt: Date(timeIntervalSince1970: 1_766_090_000)
                    ),
                    GoatArtifactVersion(
                        version: 1,
                        versionId: "ver_report_1",
                        content: "# Q4 Latency Brief (v1)\n\nInitial outline.",
                        contentSha256: "sha256:rep1",
                        rawBytes: 40,
                        changeSummary: "Created",
                        isPinned: false,
                        createdAt: Date(timeIntervalSince1970: 1_766_080_000)
                    ),
                ],
                content: "# Q4 Latency Brief\n\n- P95 relay RTT dropped to 18ms\n- Native iOS SQLite cutover verified",
                threadId: "thr_latency_01",
                machineName: "mac-studio",
                updatedAt: Date(timeIntervalSince1970: 1_766_100_000),
                isPinned: true,
                isPromoted: true
            ),
            GoatArtifactRecord(
                id: "art_chart02",
                title: "Daily Token Burn Breakdown",
                kind: .chartJson,
                version: 2,
                latestVersion: 2,
                versionHistory: [
                    GoatArtifactVersion(
                        version: 2,
                        versionId: "ver_chart_2",
                        content: #"{"type":"bar","title":"Daily Tokens","series":[{"label":"Mon","value":42},{"label":"Tue","value":58}]}"#,
                        contentSha256: "sha256:ch2",
                        rawBytes: 102,
                        changeSummary: "Updated Tuesday data",
                        isPinned: false,
                        createdAt: Date(timeIntervalSince1970: 1_766_099_500)
                    ),
                    GoatArtifactVersion(
                        version: 1,
                        versionId: "ver_chart_1",
                        content: #"{"type":"bar","title":"Daily Tokens","series":[{"label":"Mon","value":42}]}"#,
                        contentSha256: "sha256:ch1",
                        rawBytes: 75,
                        changeSummary: "Created",
                        isPinned: false,
                        createdAt: Date(timeIntervalSince1970: 1_766_095_000)
                    ),
                ],
                content: #"{"type":"bar","title":"Daily Tokens","series":[{"label":"Mon","value":42},{"label":"Tue","value":58}]}"#,
                threadId: "thr_usage_02",
                machineName: "mac-studio",
                updatedAt: Date(timeIntervalSince1970: 1_766_099_500),
                isPinned: false,
                isPromoted: false
            ),
            GoatArtifactRecord(
                id: "art_html03",
                title: "Release Readiness Dashboard",
                kind: .html,
                version: 1,
                latestVersion: 1,
                versionHistory: [
                    GoatArtifactVersion(
                        version: 1,
                        versionId: "ver_html_1",
                        content: "<!doctype html><html><body><h1>Readiness 100%</h1></body></html>",
                        contentSha256: "sha256:ht1",
                        rawBytes: 64,
                        changeSummary: "Created",
                        isPinned: false,
                        createdAt: Date(timeIntervalSince1970: 1_766_098_000)
                    ),
                ],
                content: "<!doctype html><html><body><h1>Readiness 100%</h1></body></html>",
                threadId: "thr_rel_03",
                machineName: "lidge-build",
                updatedAt: Date(timeIntervalSince1970: 1_766_098_000),
                isPinned: false,
                isPromoted: false
            ),
            GoatArtifactRecord(
                id: "art_code04",
                title: "pen_retry_backoff.swift",
                kind: .code,
                version: 1,
                latestVersion: 1,
                versionHistory: [
                    GoatArtifactVersion(
                        version: 1,
                        versionId: "ver_code_1",
                        content: "func backoffMillis(attempt: Int) -> Int {\n    min(30_000, 250 * (1 << max(0, attempt)))\n}",
                        contentSha256: "sha256:cd1",
                        rawBytes: 88,
                        changeSummary: "Created",
                        isPinned: false,
                        createdAt: Date(timeIntervalSince1970: 1_766_097_000)
                    ),
                ],
                content: "func backoffMillis(attempt: Int) -> Int {\n    min(30_000, 250 * (1 << max(0, attempt)))\n}",
                threadId: "thr_pen_04",
                machineName: "macmini-ts",
                updatedAt: Date(timeIntervalSince1970: 1_766_097_000),
                isPinned: false,
                isPromoted: false
            ),
        ]
    }

    // MARK: - Search, Kind Filtering & Grouping

    func testSearchAndKindFilteringGroupsPinnedBeforeRecent() async {
        let service = TestArtifactsService(records: makeFixtures())
        let vm = ArtifactsViewModel(service: service, machineName: "mac-studio")
        await vm.loadArtifacts()

        XCTAssertEqual(vm.loadState, .loaded)
        XCTAssertEqual(vm.groups.pinned.map(\.id), ["art_report01"])
        XCTAssertEqual(vm.groups.recent.map(\.id), ["art_chart02", "art_html03", "art_code04"])

        vm.selectedKind = .chartJson
        XCTAssertEqual(vm.groups.pinned.count, 0)
        XCTAssertEqual(vm.groups.recent.map(\.id), ["art_chart02"])

        vm.selectedKind = .all
        vm.searchQuery = "  lidge-build  "
        XCTAssertEqual(vm.filteredArtifacts.map(\.id), ["art_html03"])

        vm.searchQuery = "backoff"
        XCTAssertEqual(vm.filteredArtifacts.map(\.id), ["art_code04"])

        vm.clearFilters()
        XCTAssertFalse(vm.hasActiveFilters)
        XCTAssertEqual(vm.filteredArtifacts.count, 4)
    }

    func testTitleValidationRejectsEmptyOverlongAndControlCharacters() {
        XCTAssertNil(GoatArtifactTitleValidation.validatedTitle(from: "   \n  "))
        XCTAssertNil(GoatArtifactTitleValidation.validatedTitle(from: String(repeating: "a", count: 201)))
        XCTAssertNil(GoatArtifactTitleValidation.validatedTitle(from: "Bad\u{0007}Title"))
        XCTAssertNil(GoatArtifactTitleValidation.validatedTitle(from: "Esc\u{001B}Title"))
        XCTAssertEqual(
            GoatArtifactTitleValidation.validatedTitle(from: "  Recessed Precision Spec  "),
            "Recessed Precision Spec"
        )
    }

    func testContractConstantsAndPreviewRenameDoNotFabricateVersion() async throws {
        XCTAssertEqual(GoatArtifactConstants.maxPinnedVersions, 25)
        let previewService = PreviewGoatArtifactsService()
        let before = try await previewService.fetchArtifact(id: "art_q4_latency", version: nil)
        let renamed = try await previewService.renameArtifact(
            id: "art_q4_latency",
            newTitle: "Q4 Relay Latency Brief",
            expectedVersion: before.latestVersion
        )
        XCTAssertEqual(renamed.title, "Q4 Relay Latency Brief")
        XCTAssertEqual(renamed.latestVersion, before.latestVersion)
        XCTAssertEqual(renamed.versionHistory.count, before.versionHistory.count)
    }

    // MARK: - Version Switching & Restore

    func testVersionSwitchingLoadsRequestedVersionAndTracksLatestStatus() async {
        let fixtures = makeFixtures()
        let service = TestArtifactsService(records: fixtures)
        let vm = ArtifactsViewModel(service: service, machineName: "mac-studio")
        await vm.loadArtifacts()

        await vm.openArtifact(fixtures[0])
        XCTAssertEqual(vm.selectedArtifact?.version, 3)
        XCTAssertEqual(vm.selectedArtifact?.isViewingLatest, true)
        XCTAssertTrue(vm.selectedArtifact?.resolvedContent.contains("18ms") == true)

        await vm.selectVersion(1)
        XCTAssertEqual(vm.selectedArtifact?.version, 1)
        XCTAssertEqual(vm.selectedArtifact?.isViewingLatest, false)
        XCTAssertTrue(vm.selectedArtifact?.resolvedContent.contains("Initial outline.") == true)

        let restored = await vm.restoreSelectedVersion()
        XCTAssertTrue(restored)
        XCTAssertEqual(vm.selectedArtifact?.latestVersion, 4)
        XCTAssertEqual(vm.selectedArtifact?.version, 4)
        XCTAssertEqual(vm.selectedArtifact?.isViewingLatest, true)
        XCTAssertTrue(vm.selectedArtifact?.resolvedContent.contains("Initial outline.") == true)
    }

    // MARK: - ExpectedVersion Optimistic Conflict Handling

    func testRenameExpectedVersionConflictRollsBackAndRecoversOnRetry() async {
        let fixtures = makeFixtures()
        let service = TestArtifactsService(records: fixtures)
        let vm = ArtifactsViewModel(service: service, machineName: "mac-studio")
        await vm.loadArtifacts()
        await vm.openArtifact(fixtures[0])

        var remote = fixtures[0]
        remote.latestVersion = 4
        remote.version = 4
        remote.title = "Q4 Latency Architecture Brief (Remote v4)"
        await service.replaceRecord(remote)

        let firstAttempt = await vm.renameSelectedArtifact(to: "Renamed Locally")
        XCTAssertFalse(firstAttempt)
        let expectedSent = await service.lastRenameExpectedVersion
        XCTAssertEqual(expectedSent, 3)

        let conflict = try? XCTUnwrap(vm.activeConflict)
        XCTAssertEqual(conflict?.expectedVersion, 3)
        XCTAssertEqual(conflict?.actualVersion, 4)
        XCTAssertEqual(vm.selectedArtifact?.latestVersion, 4)
        XCTAssertEqual(vm.selectedArtifact?.title, "Q4 Latency Architecture Brief (Remote v4)")

        let retried = await vm.retryConflictWithLatestVersion()
        XCTAssertTrue(retried)
        XCTAssertNil(vm.activeConflict)
        XCTAssertEqual(vm.selectedArtifact?.title, "Renamed Locally")
        XCTAssertEqual(vm.selectedArtifact?.latestVersion, 4)
    }

    // MARK: - P1-1 & P1-2: Delete Confirmation Guard, Version Pinning & Dialog Dismissal Race

    func testDeleteConfirmationGuardBlocksUnconfirmedDeleteAndSupportsCancelAndConfirm() async {
        let fixtures = makeFixtures()
        let service = TestArtifactsService(records: fixtures)
        let vm = ArtifactsViewModel(service: service, machineName: "mac-studio")
        await vm.loadArtifacts()
        await vm.openArtifact(fixtures[1])

        let premature = await vm.confirmDelete()
        XCTAssertFalse(premature)
        let unapprovedCapture = await vm.confirmDelete(captured: fixtures[1])
        XCTAssertFalse(unapprovedCapture)
        let callsAfterPremature = await service.deleteCallCount
        XCTAssertEqual(callsAfterPremature, 0)

        vm.requestDelete(fixtures[1])
        XCTAssertEqual(vm.pendingDeleteArtifact?.id, fixtures[1].id)
        let callsAfterRequest = await service.deleteCallCount
        XCTAssertEqual(callsAfterRequest, 0)

        vm.cancelDelete()
        XCTAssertNil(vm.pendingDeleteArtifact)
        let callsAfterCancel = await service.deleteCallCount
        XCTAssertEqual(callsAfterCancel, 0)

        // Simulate SwiftUI confirmationDialog synchronous capture followed immediately by dialog dismissal cancelDelete()
        vm.requestDelete(fixtures[1])
        let captured = vm.takePendingDeleteForConfirmation()
        XCTAssertEqual(captured?.id, fixtures[1].id)
        vm.cancelDelete() // SwiftUI binding dismissal runs before async Task begins
        let deleted = await vm.confirmDelete(captured: captured)
        XCTAssertTrue(deleted)
        let callsAfterConfirm = await service.deleteCallCount
        let expectedVersionSent = await service.lastDeleteExpectedVersion
        XCTAssertEqual(callsAfterConfirm, 1)
        XCTAssertEqual(expectedVersionSent, fixtures[1].latestVersion)
        XCTAssertNil(vm.pendingDeleteArtifact)
        XCTAssertNil(vm.selectedArtifact)
        XCTAssertFalse(vm.artifacts.contains(where: { $0.id == fixtures[1].id }))
    }

    func testStagedDeletePinsConfirmedVersionAcrossRefreshAndConflictRetryReStagesConfirmation() async {
        let fixtures = makeFixtures()
        let service = TestArtifactsService(records: fixtures)
        let vm = ArtifactsViewModel(service: service, machineName: "mac-studio")
        await vm.loadArtifacts()
        await vm.openArtifact(fixtures[0]) // v3

        // User requests delete at v3
        vm.requestDelete(fixtures[0])

        // Remote advances to v4 and catalog refreshes BEFORE user taps confirm
        var remoteV4 = fixtures[0]
        remoteV4.latestVersion = 4
        remoteV4.version = 4
        remoteV4.title = "Q4 Latency Architecture Brief (v4)"
        await service.replaceRecord(remoteV4)
        await vm.refreshArtifacts()

        // Confirming MUST still send expectedVersion == 3 (what the user approved), NEVER silently delete v4!
        let firstConfirm = await vm.confirmDelete()
        XCTAssertFalse(firstConfirm)
        let sentVersion = await service.lastDeleteExpectedVersion
        XCTAssertEqual(sentVersion, 3)
        XCTAssertEqual(vm.activeConflict?.operation, .delete)
        XCTAssertEqual(vm.activeConflict?.actualVersion, 4)
        XCTAssertTrue(vm.artifacts.contains(where: { $0.id == "art_report01" && $0.latestVersion == 4 }))

        // Retrying a delete conflict MUST NOT silently delete v4 — it must re-stage pendingDeleteArtifact for re-confirmation!
        let callsBeforeRetry = await service.deleteCallCount
        let retryResult = await vm.retryConflictWithLatestVersion()
        XCTAssertFalse(retryResult)
        let callsAfterRetry = await service.deleteCallCount
        XCTAssertEqual(callsAfterRetry, callsBeforeRetry)
        XCTAssertEqual(vm.pendingDeleteArtifact?.id, "art_report01")
        XCTAssertEqual(vm.pendingDeleteArtifact?.latestVersion, 4)

        // Explicit second confirmation deletes v4
        let secondConfirm = await vm.confirmDelete()
        XCTAssertTrue(secondConfirm)
        let finalVersionSent = await service.lastDeleteExpectedVersion
        XCTAssertEqual(finalVersionSent, 4)
        XCTAssertFalse(vm.artifacts.contains(where: { $0.id == "art_report01" }))
    }

    // MARK: - P1-3: Stale Read Isolation Against Concurrent Mutations & Surgical Rollback

    func testStaleListLoadDoesNotOverwriteNewerCompletedLoad() async {
        let fixtures = makeFixtures()
        let service = TestArtifactsService(records: fixtures)
        let vm = ArtifactsViewModel(service: service, machineName: "mac-studio")

        await service.pauseListCall(1)

        let firstTask = Task { await vm.loadArtifacts() }
        await service.waitForPausedListCall(1)

        let freshServiceRecord = GoatArtifactRecord(
            id: "art_fresh99",
            title: "Fresh Artifact From Newer Load",
            kind: .markdown,
            version: 1,
            latestVersion: 1,
            versionHistory: [],
            content: "Fresh",
            threadId: nil,
            machineName: "mac-studio",
            updatedAt: Self.referenceDate,
            isPinned: false,
            isPromoted: false
        )
        await service.replaceRecord(freshServiceRecord)

        let secondTask = Task { await vm.loadArtifacts() }
        await secondTask.value
        XCTAssertTrue(vm.artifacts.contains(where: { $0.id == "art_fresh99" }))

        await service.resumeListCall(1, with: [fixtures[0]])
        await firstTask.value

        XCTAssertTrue(vm.artifacts.contains(where: { $0.id == "art_fresh99" }))
    }

    func testLateDetailFetchCannotRevertCompletedRename() async {
        let fixtures = makeFixtures()
        let service = TestArtifactsService(records: fixtures)
        let vm = ArtifactsViewModel(service: service, machineName: "mac-studio")
        await vm.loadArtifacts()
        await vm.openArtifact(fixtures[0])

        // Start a slow detail fetch at v3
        await service.pauseFetch(id: "art_report01", version: 3)
        let slowDetailTask = Task { await vm.selectVersion(3) }
        await service.waitForPausedFetch(id: "art_report01", version: 3)

        // Rename completes while slow detail fetch is in flight
        let renamed = await vm.renameArtifact(id: "art_report01", to: "Authoritative Renamed Title")
        XCTAssertTrue(renamed)
        XCTAssertEqual(vm.selectedArtifact?.title, "Authoritative Renamed Title")

        // Stale detail fetch returns old title — MUST be dropped
        await service.resumeFetch(id: "art_report01", version: 3, with: fixtures[0])
        await slowDetailTask.value

        XCTAssertEqual(vm.selectedArtifact?.title, "Authoritative Renamed Title")
        XCTAssertEqual(vm.artifacts.first(where: { $0.id == "art_report01" })?.title, "Authoritative Renamed Title")
    }

    func testLateListFetchCannotResurrectDeletedArtifact() async {
        let fixtures = makeFixtures()
        let service = TestArtifactsService(records: fixtures)
        let vm = ArtifactsViewModel(service: service, machineName: "mac-studio")
        await vm.loadArtifacts()

        // Pause list refresh #2 (which will carry stale catalog containing art_chart02)
        await service.pauseListCall(2)
        let slowRefreshTask = Task { await vm.refreshArtifacts() }
        await service.waitForPausedListCall(2)

        // User deletes art_chart02
        vm.requestDelete(fixtures[1])
        let deleted = await vm.confirmDelete()
        XCTAssertTrue(deleted)
        XCTAssertFalse(vm.artifacts.contains(where: { $0.id == "art_chart02" }))

        // Stale list fetch resolves with art_chart02 still present — MUST NOT resurrect it!
        await service.resumeListCall(2, with: fixtures)
        await slowRefreshTask.value

        XCTAssertFalse(vm.artifacts.contains(where: { $0.id == "art_chart02" }))
    }

    func testFailedDeleteRollbackPreservesUnrelatedSelection() async {
        let fixtures = makeFixtures()
        let service = TestArtifactsService(records: fixtures)
        let vm = ArtifactsViewModel(service: service, machineName: "mac-studio")
        await vm.loadArtifacts()
        await vm.openArtifact(fixtures[1])

        await service.pauseDelete(id: "art_chart02")
        vm.requestDelete(fixtures[1])
        let deleteTask = Task { await vm.confirmDelete() }
        await service.waitForPausedDelete(id: "art_chart02")

        // While delete is in flight, user switches to another artifact
        await vm.openArtifact(fixtures[0])
        XCTAssertEqual(vm.selectedArtifact?.id, "art_report01")

        // Delete fails -> rollback restores art_chart02 in catalog WITHOUT clobbering selectedArtifact (art_report01)
        await service.resumeDelete(id: "art_chart02", throwing: GoatArtifactsServiceError.transport("Temporary error"))
        let deleted = await deleteTask.value
        XCTAssertFalse(deleted)
        XCTAssertTrue(vm.artifacts.contains(where: { $0.id == "art_chart02" }))
        XCTAssertEqual(vm.selectedArtifact?.id, "art_report01")
    }

    func testStaleVersionFetchDoesNotOverwriteNewerSelectedVersion() async {
        let fixtures = makeFixtures()
        let service = TestArtifactsService(records: fixtures)
        let vm = ArtifactsViewModel(service: service, machineName: "mac-studio")
        await vm.loadArtifacts()
        await vm.openArtifact(fixtures[0])

        await service.pauseFetch(id: "art_report01", version: 1)
        let slowV1Task = Task { await vm.selectVersion(1) }
        await service.waitForPausedFetch(id: "art_report01", version: 1)

        await vm.selectVersion(2)
        XCTAssertEqual(vm.selectedArtifact?.version, 2)

        await service.resumeFetch(id: "art_report01", version: 1, with: fixtures[0].withSelectedVersion(1))
        await slowV1Task.value

        XCTAssertEqual(vm.selectedArtifact?.version, 2)
        XCTAssertTrue(vm.selectedArtifact?.resolvedContent.contains("(v2)") == true)
    }

    // MARK: - P1-4: Cancellation Recovery (Zero Infinite Skeleton)

    func testCancelledInitialLoadRecoversToIdleAndDetailCancellationClearsLoadingFlag() async {
        let fixtures = makeFixtures()
        let service = TestArtifactsService(records: fixtures)
        let vm = ArtifactsViewModel(service: service, machineName: "mac-studio")

        await service.pauseListCall(1)
        let cancelledListTask = Task { await vm.loadArtifacts() }
        await service.waitForPausedListCall(1)
        XCTAssertEqual(vm.loadState, .loading)

        await service.cancelListCall(1)
        await cancelledListTask.value
        // Must recover back to .idle so SwiftUI .task re-entry triggers a fresh load!
        XCTAssertEqual(vm.loadState, .idle)

        await vm.loadArtifacts()
        XCTAssertEqual(vm.loadState, .loaded)

        // Detail load cancellation must also reset isLoadingArtifactDetail
        await service.pauseFetch(id: "art_report01", version: nil)
        let cancelledDetailTask = Task { await vm.openArtifact(fixtures[0]) }
        await service.waitForPausedFetch(id: "art_report01", version: nil)
        XCTAssertTrue(vm.isLoadingArtifactDetail)

        await service.cancelFetch(id: "art_report01", version: nil)
        await cancelledDetailTask.value
        XCTAssertFalse(vm.isLoadingArtifactDetail)
    }

    // MARK: - P1-5: Write Gating on Failed Detail & Non-Swallowed Conflict Reload

    func testDetailFetchFailureDisablesMutationsAndConflictReloadSurfacesErrors() async {
        let fixtures = makeFixtures()
        let service = TestArtifactsService(records: fixtures)
        let vm = ArtifactsViewModel(service: service, machineName: "mac-studio")
        await vm.loadArtifacts()

        // Detail fetch fails while cached content is non-empty
        await service.setNextFetchError(GoatArtifactsServiceError.offline(machineName: "mac-studio"))
        await vm.openArtifact(fixtures[0])

        XCTAssertNotNil(vm.viewerErrorMessage)
        XCTAssertFalse(vm.canMutateSelectedArtifact)
        let blockedRename = await vm.renameSelectedArtifact(to: "Blocked Offline Rename")
        XCTAssertFalse(blockedRename)
        let renameCalls = await service.renameCallCount
        XCTAssertEqual(renameCalls, 0)

        // Live fetch succeeds -> writes enabled again
        await vm.selectVersion(3)
        XCTAssertNil(vm.viewerErrorMessage)
        XCTAssertTrue(vm.canMutateSelectedArtifact)

        // Create a conflict with nil remoteRecord, then fail reloadAfterConflict
        await service.setNextRenameError(
            GoatArtifactsServiceError.versionConflict(expectedVersion: 3, actualVersion: 4, latestRecord: nil)
        )
        let conflicted = await vm.renameSelectedArtifact(to: "Needs Reload")
        XCTAssertFalse(conflicted)
        XCTAssertNotNil(vm.activeConflict)

        await service.setNextFetchError(GoatArtifactsServiceError.transport("Host unreachable"))
        let reloaded = await vm.reloadAfterConflict()
        XCTAssertFalse(reloaded)
        // Conflict preserved and error explicitly surfaced (never swallowed)
        XCTAssertNotNil(vm.activeConflict)
        XCTAssertEqual(vm.actionErrorMessage, "Host unreachable")
    }

    // MARK: - P1-6: RN Turn Artifact Projection, Deduplication, Pending Recovery & Remote Exclusion

    func testTurnArtifactProjectorExtractsDeduplicatesResolvesPendingAndExcludesRemoteThreads() {
        let activities = [
            // 1. goat_call artifact.create returning v1 wrapped in status=ok envelope
            GoatTurnToolActivity(
                sourceItemId: "item_1",
                runId: "run_a",
                toolName: "mcp_goat_goat_call",
                inputJSON: #"{"path":"artifact.create","args":{"title":"Latency Spec","kind":"markdown"}}"#,
                outputJSON: #"{"status":"ok","value":{"artifact":{"artifactId":"art_abc123","title":"Latency Spec","kind":"markdown","latestVersion":1},"version":{"version":1}}}"#
            ),
            // 2. goat_call artifact.update in same run without output payload -> derives expectedVersion + 1 == 2 and deduplicates
            GoatTurnToolActivity(
                sourceItemId: "item_2",
                runId: "run_a",
                toolName: "goat_call",
                inputJSON: #"{"path":"artifact.update","args":{"artifactId":"art_abc123","expectedVersion":1}}"#,
                outputJSON: nil
            ),
            // 3. Direct tool name with content[0].text JSON envelope
            GoatTurnToolActivity(
                sourceItemId: "item_3",
                runId: "run_a",
                toolName: "mcp__goat_artifact_promote",
                inputJSON: #"{"title":"Burn Chart","kind":"chart_json"}"#,
                outputJSON: #"{"content":[{"text":"{\"artifact\":{\"artifactId\":\"art_chart99\",\"title\":\"Burn Chart\",\"kind\":\"chart_json\",\"latestVersion\":3}}"}]}"#
            ),
            // 4. Failed tool call (isError: true) -> must be ignored
            GoatTurnToolActivity(
                sourceItemId: "item_err",
                runId: "run_a",
                toolName: "goat_call",
                inputJSON: #"{"path":"artifact.create","args":{"title":"Failed"}}"#,
                outputJSON: #"{"isError":true,"artifact":{"artifactId":"art_bad1"}}"#
            ),
            // 5. Pending create item whose output has not yet been fetched (resolved later via resolvePendingItem)
            GoatTurnToolActivity(
                sourceItemId: "item_pending",
                runId: "run_b",
                toolName: "goat_call",
                inputJSON: #"{"path":"artifact.create","args":{"title":"Pending Diagram","kind":"mermaid"}}"#,
                outputJSON: nil
            ),
        ]

        let grouped = GoatTurnArtifactProjector.collectByRun(
            activities: activities,
            threadId: "thr_local_1",
            machineName: "mac-studio"
        )
        let runA = grouped["run_a"] ?? []
        XCTAssertEqual(runA.count, 2)
        XCTAssertEqual(runA[0].artifactId, "art_abc123")
        XCTAssertEqual(runA[0].title, "Latency Spec")
        XCTAssertEqual(runA[0].version, 2)
        XCTAssertEqual(runA[0].changeStatus, .updated)

        XCTAssertEqual(runA[1].artifactId, "art_chart99")
        XCTAssertEqual(runA[1].kind, .chartJson)
        XCTAssertEqual(runA[1].version, 3)
        XCTAssertEqual(runA[1].changeStatus, .saved)

        // Pending item recovers once detail output arrives
        let pending = try? XCTUnwrap(grouped["run_b"]?.first)
        XCTAssertEqual(pending?.isResolved, false)
        XCTAssertEqual(pending?.pendingSourceItemId, "item_pending")
        let recovered = pending.flatMap {
            GoatTurnArtifactProjector.resolvePendingItem(
                $0,
                from: #"{"structuredContent":{"artifact":{"artifactId":"art_mmd77","title":"Pending Diagram","kind":"mermaid","latestVersion":1}}}"#
            )
        }
        XCTAssertEqual(recovered?.artifactId, "art_mmd77")
        XCTAssertEqual(recovered?.version, 1)
        XCTAssertEqual(recovered?.isResolved, true)

        // Remote-machine thread IDs MUST be excluded (turnArtifactCards.tsx:12)
        XCTAssertTrue(GoatTurnArtifactProjector.isRemoteMachineThreadID("goat2-remote:node%2D1:thr_remote"))
        XCTAssertFalse(GoatTurnArtifactProjector.isRemoteMachineThreadID("thr_local_1"))
        let remoteGrouped = GoatTurnArtifactProjector.collectByRun(
            activities: activities,
            threadId: "goat2-remote:node-1:thr_remote"
        )
        XCTAssertTrue(remoteGrouped.isEmpty)
    }

    func testRefreshDuringPausedDeleteRemovesDeletedItemAndLastItemDeleteNeverSticksLoading() async {
        // Case A: refresh finishes while delete is paused -> delete completion must remove item cleanly
        let fixtures = makeFixtures()
        let service = TestArtifactsService(records: fixtures)
        let vm = ArtifactsViewModel(service: service, machineName: "mac-studio")
        await vm.loadArtifacts()

        await service.pauseDelete(id: "art_chart02")
        vm.requestDelete(fixtures[1])
        let deleteTask = Task { await vm.confirmDelete() }
        await service.waitForPausedDelete(id: "art_chart02")

        // Interleaved refresh completes BEFORE delete finishes, re-inserting art_chart02
        await vm.refreshArtifacts()
        XCTAssertTrue(vm.artifacts.contains(where: { $0.id == "art_chart02" }))

        await service.resumeDelete(id: "art_chart02")
        let deleted = await deleteTask.value
        XCTAssertTrue(deleted)
        XCTAssertFalse(vm.artifacts.contains(where: { $0.id == "art_chart02" }))
        XCTAssertEqual(vm.loadState, .loaded)

        // Case B: single-item catalog — delete last item while a refresh is in flight must NEVER stick in .loading
        let singleService = TestArtifactsService(records: [fixtures[0]])
        let singleVM = ArtifactsViewModel(service: singleService, machineName: "mac-studio")
        await singleVM.loadArtifacts()
        XCTAssertEqual(singleVM.loadState, .loaded)

        await singleService.pauseDelete(id: fixtures[0].id)
        singleVM.requestDelete(fixtures[0])
        let lastDeleteTask = Task { await singleVM.confirmDelete() }
        await singleService.waitForPausedDelete(id: fixtures[0].id)

        await singleService.pauseListCall(2)
        let lastRefreshTask = Task { await singleVM.refreshArtifacts() }
        await singleService.waitForPausedListCall(2)

        await singleService.resumeDelete(id: fixtures[0].id)
        let lastDeleted = await lastDeleteTask.value
        XCTAssertTrue(lastDeleted)

        await singleService.resumeListCall(2, with: [fixtures[0]])
        await lastRefreshTask.value

        XCTAssertEqual(singleVM.loadState, .loaded)
        XCTAssertTrue(singleVM.artifacts.isEmpty)
    }

    func testArtifactAMutationAndConflictReloadNeverDisturbUnrelatedArtifactB() async {
        let fixtures = makeFixtures()
        let service = TestArtifactsService(records: fixtures)
        let vm = ArtifactsViewModel(service: service, machineName: "mac-studio")
        await vm.loadArtifacts()
        await vm.openArtifact(fixtures[0])

        // Case A: A's paused delete failing must NOT invalidate B's concurrent detail load
        await service.pauseDelete(id: fixtures[0].id)
        vm.requestDelete(fixtures[0])
        let deleteATask = Task { await vm.confirmDelete() }
        await service.waitForPausedDelete(id: fixtures[0].id)

        await service.pauseFetch(id: fixtures[1].id, version: nil)
        let openBTask = Task { await vm.openArtifact(fixtures[1]) }
        await service.waitForPausedFetch(id: fixtures[1].id, version: nil)

        await service.resumeDelete(id: fixtures[0].id, throwing: GoatArtifactsServiceError.transport("Delete A failed"))
        _ = await deleteATask.value

        await service.resumeFetch(id: fixtures[1].id, version: nil, with: fixtures[1])
        await openBTask.value

        XCTAssertEqual(vm.selectedArtifact?.id, fixtures[1].id)
        XCTAssertEqual(vm.detailSource, .live)
        XCTAssertFalse(vm.isLoadingArtifactDetail)

        // Case B: A's conflict reload resolving while failed B is open must NOT unlock writes on B
        await vm.openArtifact(fixtures[0])
        await service.setNextRenameError(
            GoatArtifactsServiceError.versionConflict(expectedVersion: 3, actualVersion: 4, latestRecord: nil)
        )
        _ = await vm.renameSelectedArtifact(to: "Trigger Conflict")
        XCTAssertEqual(vm.activeConflict?.id, fixtures[0].id)

        await service.pauseFetch(id: fixtures[0].id, version: nil)
        let reloadATask = Task { await vm.reloadAfterConflict() }
        await service.waitForPausedFetch(id: fixtures[0].id, version: nil)

        await service.setNextFetchError(GoatArtifactsServiceError.offline(machineName: "mac-studio"))
        await vm.openArtifact(fixtures[1])
        XCTAssertEqual(vm.selectedArtifact?.id, fixtures[1].id)
        XCTAssertNotNil(vm.viewerErrorMessage)
        XCTAssertFalse(vm.canMutateSelectedArtifact)

        await service.resumeFetch(id: fixtures[0].id, version: nil, with: fixtures[0])
        _ = await reloadATask.value

        // B's failed state and write lock MUST remain intact!
        XCTAssertEqual(vm.selectedArtifact?.id, fixtures[1].id)
        XCTAssertNotNil(vm.viewerErrorMessage)
        XCTAssertFalse(vm.canMutateSelectedArtifact)
    }

    func testGoatCallAliasesNameArgumentsToolInputResourceVerbAndConflictRejection() {
        let activities = [
            // {name, arguments} alias
            GoatTurnToolActivity(
                sourceItemId: "alias_1",
                runId: "run_alias",
                toolName: "goat_call",
                inputJSON: #"{"name":"artifact.create","arguments":{"title":"From Name Alias","kind":"markdown"}}"#,
                outputJSON: #"{"artifact":{"artifactId":"art_alias1","title":"From Name Alias","kind":"markdown","latestVersion":1}}"#
            ),
            // {tool, input} alias
            GoatTurnToolActivity(
                sourceItemId: "alias_2",
                runId: "run_alias",
                toolName: "goat_call",
                inputJSON: #"{"tool":"artifact.update","input":{"artifactId":"art_alias2","title":"From Tool Alias","expectedVersion":2}}"#,
                outputJSON: nil
            ),
            // {resource, verb, args} alias
            GoatTurnToolActivity(
                sourceItemId: "alias_3",
                runId: "run_alias",
                toolName: "goat_call",
                inputJSON: #"{"resource":"artifact","verb":"promote","args":{"title":"From Resource Verb","kind":"svg"}}"#,
                outputJSON: #"{"artifact":{"artifactId":"art_alias3","title":"From Resource Verb","kind":"svg","latestVersion":1}}"#
            ),
            // Conflicting aliases -> must be rejected
            GoatTurnToolActivity(
                sourceItemId: "alias_conflict",
                runId: "run_alias",
                toolName: "goat_call",
                inputJSON: #"{"path":"artifact.create","name":"artifact.delete","args":{"title":"Conflict"}}"#,
                outputJSON: #"{"artifact":{"artifactId":"art_bad9","title":"Conflict","latestVersion":1}}"#
            ),
        ]

        let grouped = GoatTurnArtifactProjector.collectByRun(activities: activities, threadId: "thr_local")
        let items = grouped["run_alias"] ?? []
        XCTAssertEqual(items.map(\.artifactId), ["art_alias1", "art_alias2", "art_alias3"])
        XCTAssertEqual(items[1].version, 3)
        XCTAssertEqual(items[2].changeStatus, .saved)

        // Stack view forwards resolver cleanly
        let stack = TurnArtifactCardsStackView(
            runId: "run_alias",
            threadId: "thr_local",
            activities: activities,
            resolveOutput: { _ in nil },
            onOpen: { _ in }
        )
        XCTAssertEqual(stack.items.count, 3)
        XCTAssertNotNil(stack.resolveOutput)

        // Boolean true vs integer 1 in conflicting args aliases must be rejected
        let boolVsIntConflict = [
            GoatTurnToolActivity(
                sourceItemId: "alias_bool_int",
                runId: "run_bool_int",
                toolName: "goat_call",
                inputJSON: #"{"path":"artifact.create","args":{"title":"A","flag":true},"arguments":{"title":"A","flag":1}}"#,
                outputJSON: #"{"artifact":{"artifactId":"art_bool1","title":"A","kind":"markdown","latestVersion":1}}"#
            ),
        ]
        XCTAssertTrue(GoatTurnArtifactProjector.collectByRun(activities: boolVsIntConflict, threadId: "thr_local").isEmpty)
    }

    func testStaleConflictRetryAcrossAwaitCannotRevertNewerSaveOrReStageDeleteInOtherViewer() async {
        // Case A: nil-remote rename conflict -> pause retry fetch -> close/reopen A & save "Second" -> resume old retry
        let fixtures = makeFixtures()
        let service = TestArtifactsService(records: fixtures)
        let vm = ArtifactsViewModel(service: service, machineName: "mac-studio")
        await vm.loadArtifacts()
        await vm.openArtifact(fixtures[0])

        await service.setNextRenameError(
            GoatArtifactsServiceError.versionConflict(expectedVersion: 3, actualVersion: 4, latestRecord: nil)
        )
        _ = await vm.renameSelectedArtifact(to: "First")
        XCTAssertEqual(vm.activeConflict?.id, fixtures[0].id)

        await service.pauseFetch(id: fixtures[0].id, version: nil)
        let staleRetryTask = Task { await vm.retryConflictWithLatestVersion() }
        await service.waitForPausedFetch(id: fixtures[0].id, version: nil)

        // User closes viewer, reopens A, and saves "Second" BEFORE the stale retry resumes!
        vm.closeViewer()
        await vm.openArtifact(fixtures[0])
        let savedSecond = await vm.renameSelectedArtifact(to: "Second")
        XCTAssertTrue(savedSecond)
        XCTAssertEqual(vm.selectedArtifact?.title, "Second")

        // Now resume the stale retry — it MUST exit cleanly without reverting "Second" to "First"!
        await service.resumeFetch(id: fixtures[0].id, version: nil, with: fixtures[0])
        let staleRetryResult = await staleRetryTask.value
        XCTAssertFalse(staleRetryResult)
        XCTAssertEqual(vm.selectedArtifact?.title, "Second")
        let storedRecord = await service.recordsByID[fixtures[0].id]
        XCTAssertEqual(storedRecord?.title, "Second")

        // Case B: nil-remote delete conflict -> pause retry fetch -> close viewer & open B -> resume old retry -> must NOT re-stage A delete!
        await vm.openArtifact(fixtures[0])
        await service.setNextDeleteError(
            GoatArtifactsServiceError.versionConflict(expectedVersion: 3, actualVersion: 4, latestRecord: nil)
        )
        vm.requestDelete(fixtures[0])
        _ = await vm.confirmDelete()
        XCTAssertEqual(vm.activeConflict?.operation, .delete)

        await service.pauseFetch(id: fixtures[0].id, version: nil)
        let staleDeleteRetryTask = Task { await vm.retryConflictWithLatestVersion() }
        await service.waitForPausedFetch(id: fixtures[0].id, version: nil)

        vm.closeViewer()
        await vm.openArtifact(fixtures[1])
        await service.resumeFetch(id: fixtures[0].id, version: nil, with: fixtures[0])
        let staleDeleteRetryResult = await staleDeleteRetryTask.value

        XCTAssertFalse(staleDeleteRetryResult)
        XCTAssertNil(vm.pendingDeleteArtifact)
        XCTAssertEqual(vm.selectedArtifact?.id, fixtures[1].id)
    }

    // MARK: - Error Recovery, Pin/Star & Turn Artifact Metadata

    func testLoadErrorAndRetryRecoversCatalog() async {
        let fixtures = makeFixtures()
        let service = TestArtifactsService(records: fixtures)
        await service.setNextListError(GoatArtifactsServiceError.offline(machineName: "mac-studio"))
        let vm = ArtifactsViewModel(service: service, machineName: "mac-studio")

        await vm.loadArtifacts()
        if case .failed(let message) = vm.loadState {
            XCTAssertTrue(message.contains("mac-studio"))
        } else {
            XCTFail("Expected failed load state, got \(vm.loadState)")
        }

        await vm.loadArtifacts()
        XCTAssertEqual(vm.loadState, .loaded)
        XCTAssertEqual(vm.artifacts.count, fixtures.count)
    }

    func testPinToggleStarToggleAndPinLimitHandling() async {
        let fixtures = makeFixtures()
        let service = TestArtifactsService(records: fixtures)
        let vm = ArtifactsViewModel(service: service, machineName: "mac-studio")
        await vm.loadArtifacts()
        await vm.openArtifact(fixtures[1])

        XCTAssertEqual(vm.selectedArtifact?.hasPinnedVersion, false)
        let pinned = await vm.togglePin(forVersion: 2)
        XCTAssertTrue(pinned)
        XCTAssertEqual(vm.selectedArtifact?.hasPinnedVersion, true)

        let starred = await vm.toggleStarredSelectedArtifact()
        XCTAssertTrue(starred)
        XCTAssertEqual(vm.selectedArtifact?.isStarred, true)

        await service.setNextPinError(GoatArtifactsServiceError.pinLimitReached(maxPinned: GoatArtifactConstants.maxPinnedVersions))
        let blocked = await vm.togglePin(forVersion: 1)
        XCTAssertFalse(blocked)
        XCTAssertTrue(vm.actionErrorMessage?.contains("25 pinned versions") == true)
    }

    func testTurnArtifactItemSummaryShowsSupersededLatestVersionAndQuietStatus() {
        let item = GoatTurnArtifactItem(
            artifactId: "art_q4_latency",
            title: "Q4 Pen Relay Latency Report",
            kind: .markdown,
            version: 2,
            latestVersion: 3,
            machineName: "mac-studio",
            changeStatus: .updated
        )
        XCTAssertEqual(item.detailSummary, "Markdown · v2 · v3 latest · mac-studio")
        XCTAssertEqual(item.changeStatus.quietLabel, "Updated")
        XCTAssertEqual(GoatArtifactChangeStatus.created.quietLabel, "Created")
        XCTAssertEqual(GoatArtifactChangeStatus.saved.quietLabel, "Saved")
        XCTAssertEqual(GoatArtifactChangeStatus.offline.quietLabel, "Offline")
    }

    // MARK: - Design Gate & PHIL-03 Compliance

    func testWave10FArtifactsSourcesPassNativeDesignGateAndHaveNoGreenCreatedDot() throws {
        let artifactsDir = NativeDesignGateTests.sourcesDirectory
            .appendingPathComponent("Features/Artifacts", isDirectory: true)
        let expectedFiles = [
            "ArtifactsModels.swift",
            "ArtifactsViewModel.swift",
            "ArtifactsBrowserView.swift",
            "ArtifactViewerView.swift",
            "TurnArtifactCardView.swift",
        ]

        var allViolations: [String] = []
        for fileName in expectedFiles {
            let url = artifactsDir.appendingPathComponent(fileName)
            XCTAssertTrue(FileManager.default.fileExists(atPath: url.path), "Missing file: \(fileName)")
            let text = try String(contentsOf: url, encoding: .utf8)
            allViolations += try NativeDesignGateTests.violations(in: text, path: "Sources/Features/Artifacts/\(fileName)")
        }
        XCTAssertEqual(allViolations, [], "NativeDesignGate violations:\n" + allViolations.joined(separator: "\n"))

        let cardSource = try String(
            contentsOf: artifactsDir.appendingPathComponent("TurnArtifactCardView.swift"),
            encoding: .utf8
        )
        XCTAssertFalse(cardSource.contains("statusOnline"), "TurnArtifactCardView must not use green statusOnline color (PHIL-03)")
        XCTAssertFalse(cardSource.contains("Circle()"), "TurnArtifactCardView must not render a status dot (PHIL-03)")
    }

    // MARK: - Opt-In 2x Light & Dark Visual Proof Snapshots

    func testRenderWave10FArtifactsLightAndDarkSnapshots() throws {
        guard let outputPath = ProcessInfo.processInfo.environment["GOAT_WAVE10F_SNAPSHOT_DIR"], !outputPath.isEmpty else {
            throw XCTSkip("Set GOAT_WAVE10F_SNAPSHOT_DIR to render 2x Light & Dark Wave 10F proof PNGs")
        }
        let dir = URL(fileURLWithPath: outputPath, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)

        let fixtures = PreviewGoatArtifactsService.defaultFixtures
        let turnItems = [
            GoatTurnArtifactItem(record: fixtures[0], changeStatus: .created),
            GoatTurnArtifactItem(record: fixtures[1], changeStatus: .updated),
            GoatTurnArtifactItem(record: fixtures[2], changeStatus: .saved),
            GoatTurnArtifactItem(record: fixtures[3], changeStatus: .offline),
        ]

        var written: [String] = []
        for (themeName, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            let browserVM = ArtifactsViewModel(
                service: PreviewGoatArtifactsService(),
                machineName: "mac-studio",
                initialArtifacts: fixtures,
                nowProvider: { Self.referenceDate }
            )
            let viewerPreviewVM = ArtifactsViewModel(
                service: PreviewGoatArtifactsService(),
                machineName: "mac-studio",
                initialArtifacts: fixtures,
                initialSelectedArtifact: fixtures[0],
                initialViewerTab: .preview,
                nowProvider: { Self.referenceDate }
            )
            let viewerSourceVM = ArtifactsViewModel(
                service: PreviewGoatArtifactsService(),
                machineName: "mac-studio",
                initialArtifacts: fixtures,
                initialSelectedArtifact: fixtures[3],
                initialViewerTab: .source,
                nowProvider: { Self.referenceDate }
            )

            let browserShot = ArtifactsBrowserView(viewModel: browserVM)
                .frame(width: 390, height: 780)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)

            let previewShot = ArtifactViewerView(viewModel: viewerPreviewVM, onBack: {})
                .frame(width: 390, height: 780)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)

            let sourceShot = ArtifactViewerView(viewModel: viewerSourceVM, onBack: {})
                .frame(width: 390, height: 780)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)

            let turnCardsShot = VStack(alignment: .leading, spacing: 14) {
                Text("Turn Artifact Cards")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foregroundMuted.color)
                TurnArtifactCardsStackView(items: turnItems, onOpen: { _ in })
                Text("Compact Chips")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foregroundMuted.color)
                HStack(spacing: 8) {
                    TurnArtifactChipView(item: turnItems[0], onOpen: { _ in })
                    TurnArtifactChipView(item: turnItems[1], onOpen: { _ in })
                }
            }
            .padding(16)
            .frame(width: 390, height: 420, alignment: .topLeading)
            .background(palette.screen.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)

            try renderHostedPNG(
                browserShot,
                size: CGSize(width: 390, height: 780),
                scheme: scheme,
                to: dir.appendingPathComponent("wave10f-browser-\(themeName)@2x.png")
            )
            try renderHostedPNG(
                previewShot,
                size: CGSize(width: 390, height: 780),
                scheme: scheme,
                to: dir.appendingPathComponent("wave10f-viewer-preview-\(themeName)@2x.png")
            )
            try renderHostedPNG(
                sourceShot,
                size: CGSize(width: 390, height: 780),
                scheme: scheme,
                to: dir.appendingPathComponent("wave10f-viewer-source-\(themeName)@2x.png")
            )
            try renderImageRendererPNG(
                turnCardsShot,
                to: dir.appendingPathComponent("wave10f-turn-cards-\(themeName)@2x.png")
            )
            written += [
                "wave10f-browser-\(themeName)@2x.png",
                "wave10f-viewer-preview-\(themeName)@2x.png",
                "wave10f-viewer-source-\(themeName)@2x.png",
                "wave10f-turn-cards-\(themeName)@2x.png",
            ]
        }

        XCTAssertEqual(written.count, 8)
    }

    private func renderImageRendererPNG<V: View>(_ view: V, to url: URL) throws {
        let renderer = ImageRenderer(content: view)
        renderer.scale = 2.0
        let cgImage = try XCTUnwrap(renderer.cgImage, "ImageRenderer failed to produce CGImage for \(url.lastPathComponent)")
        try writePNG(cgImage: cgImage, to: url)
    }

    private func renderHostedPNG<V: View>(_ view: V, size: CGSize, scheme: ColorScheme, to url: URL) throws {
        #if canImport(AppKit)
        let hostingView = NSHostingView(rootView: view)
        hostingView.frame = CGRect(origin: .zero, size: size)
        let appearanceName: NSAppearance.Name = scheme == .dark ? .darkAqua : .aqua
        hostingView.appearance = NSAppearance(named: appearanceName)

        let window = NSWindow(
            contentRect: CGRect(origin: .zero, size: size),
            styleMask: [.borderless],
            backing: .buffered,
            defer: false
        )
        window.appearance = hostingView.appearance
        window.contentView = hostingView
        window.layoutIfNeeded()
        hostingView.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.15))
        hostingView.layoutSubtreeIfNeeded()

        let scale = 2
        let pixelWidth = Int(size.width) * scale
        let pixelHeight = Int(size.height) * scale
        guard let rep = NSBitmapImageRep(
            bitmapDataPlanes: nil,
            pixelsWide: pixelWidth,
            pixelsHigh: pixelHeight,
            bitsPerSample: 8,
            samplesPerPixel: 4,
            hasAlpha: true,
            isPlanar: false,
            colorSpaceName: .deviceRGB,
            bytesPerRow: 0,
            bitsPerPixel: 0
        ) else {
            XCTFail("Could not allocate 2x NSBitmapImageRep")
            return
        }
        rep.size = size
        hostingView.cacheDisplay(in: hostingView.bounds, to: rep)
        let cgImage = try XCTUnwrap(rep.cgImage, "Failed to capture CGImage from NSHostingView")
        try writePNG(cgImage: cgImage, to: url)
        window.orderOut(nil)
        #elseif canImport(UIKit)
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        controller.safeAreaRegions = []
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.setNeedsLayout()
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.25))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
        }
        let data = try XCTUnwrap(image.pngData())
        try data.write(to: url)
        window.isHidden = true
        #else
        try renderImageRendererPNG(view, to: url)
        #endif
    }

    private func writePNG(cgImage: CGImage, to url: URL) throws {
        guard let destination = CGImageDestinationCreateWithURL(
            url as CFURL,
            UTType.png.identifier as CFString,
            1,
            nil
        ) else {
            XCTFail("Could not create PNG destination at \(url.path)")
            return
        }
        CGImageDestinationAddImage(destination, cgImage, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination), "Could not write PNG to \(url.path)")
    }
}
