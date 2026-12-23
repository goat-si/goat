import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Wraps the preview artifact data and lets a test make chosen calls fail.
final class FailingArtifactsClient: GoatArtifactsClientProtocol, @unchecked Sendable {
    let inner = PreviewLibraryClient()
    var listError: ArtifactsClientError?
    var getError: ArtifactsClientError?
    var pinError: ArtifactsClientError?
    var restoreError: ArtifactsClientError?

    func listArtifacts(machineID: String) async throws -> [ArtifactRecord] {
        if let listError { throw listError }
        return try await inner.listArtifacts(machineID: machineID)
    }
    func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail {
        if let getError { throw getError }
        return try await inner.getArtifact(machineID: machineID, artifactID: artifactID)
    }
    func readArtifactText(machineID: String, artifactID: String, version: Int) async throws -> ArtifactText {
        try await inner.readArtifactText(machineID: machineID, artifactID: artifactID, version: version)
    }
    func setArtifactPinned(machineID: String, artifactID: String, version: Int, pinned: Bool) async throws -> ArtifactDetail {
        if let pinError { throw pinError }
        return try await inner.setArtifactPinned(machineID: machineID, artifactID: artifactID, version: version, pinned: pinned)
    }
    func renameArtifact(machineID: String, artifactID: String, title: String) async throws -> ArtifactDetail {
        try await inner.renameArtifact(machineID: machineID, artifactID: artifactID, title: title)
    }
    func setArtifactStarred(machineID: String, artifactID: String, starred: Bool) async throws -> ArtifactDetail {
        try await inner.setArtifactStarred(machineID: machineID, artifactID: artifactID, starred: starred)
    }
    func deleteArtifact(machineID: String, artifactID: String, expectedVersion: Int) async throws {
        try await inner.deleteArtifact(machineID: machineID, artifactID: artifactID, expectedVersion: expectedVersion)
    }
    func restoreArtifact(machineID: String, artifactID: String, version: Int, expectedVersion: Int) async throws -> ArtifactWrite {
        if let restoreError { throw restoreError }
        return try await inner.restoreArtifact(machineID: machineID, artifactID: artifactID, version: version, expectedVersion: expectedVersion)
    }
}

final class ArtifactsModelTests: XCTestCase {
    private func record(_ id: String, kind: String = "markdown", updated: Double, pinned: Int? = nil, title: String? = nil) -> ArtifactRecord {
        ArtifactRecord(
            artifactId: id, title: title ?? id, kind: kind, latestVersion: 1, latestVersionId: id + "_1",
            updatedAt: Date(timeIntervalSince1970: updated), createdAt: Date(timeIntervalSince1970: 0), pinnedCount: pinned
        )
    }

    func testGroupsPinnedAndRecentNewestFirstWithSearchAndKind() {
        let records = [
            record("a", updated: 10, pinned: 0),
            record("b", kind: "code", updated: 30, pinned: 2),
            record("c", updated: 20),
            record("d", kind: "code", updated: 40, pinned: 0, title: "Deploy notes"),
        ]
        let groups = ArtifactsModel.group(records, pinnedIDs: ["c"], query: "")
        XCTAssertEqual(groups.pinned.map(\.artifactId), ["b", "c"], "No pin count: the versions this phone read decide")
        XCTAssertEqual(groups.recent.map(\.artifactId), ["d", "a"])
        XCTAssertEqual(ArtifactsModel.group(records, pinnedIDs: [], query: "", kind: "code").recent.map(\.artifactId), ["d"])
        XCTAssertEqual(ArtifactsModel.group(records, pinnedIDs: [], query: "DEPLOY").recent.map(\.artifactId), ["d"])
        XCTAssertTrue(ArtifactsModel.group(records, pinnedIDs: [], query: "zzz").isEmpty)
    }

    func testPinToggleFollowsTheSharedRule() {
        func versions(pinned: Int, total: Int) -> [ArtifactVersionRecord] {
            (1...total).map { n in
                ArtifactVersionRecord(artifactId: "a", version: n, versionId: "v\(n)", contentSha256: "", rawBytes: 0, pinned: n <= pinned, change: "", createdAt: .distantPast)
            }
        }
        XCTAssertEqual(ArtifactsModel.pinToggle(versions(pinned: 1, total: 3), version: 1, connected: true), ArtifactPinToggle(action: .unpin, disabled: false, reason: nil))
        XCTAssertEqual(ArtifactsModel.pinToggle(versions(pinned: 1, total: 3), version: 2, connected: true), ArtifactPinToggle(action: .pin, disabled: false, reason: nil))
        XCTAssertEqual(ArtifactsModel.pinToggle(versions(pinned: 25, total: 26), version: 26, connected: true), ArtifactPinToggle(action: .pin, disabled: true, reason: .limit))
        XCTAssertEqual(ArtifactsModel.pinToggle(versions(pinned: 1, total: 2), version: 1, connected: false), ArtifactPinToggle(action: .unpin, disabled: true, reason: .offline))
        XCTAssertEqual(ArtifactsModel.selectVersion(versions(pinned: 0, total: 3), wanted: 2)?.version, 2)
        XCTAssertEqual(ArtifactsModel.selectVersion(versions(pinned: 0, total: 3), wanted: 9)?.version, 3)
    }

    func testCoreErrorsAreClassifiedByRNCodes() {
        XCTAssertEqual(ArtifactsClientError.classify(GoatCoreError.rpcFailure(message: "artifact_not_found: gone")), .notFound(message: "artifact_not_found: gone"))
        XCTAssertEqual(ArtifactsClientError.classify(GoatCoreError.rpcFailure(message: "pinned_version_limit_exceeded")), .pinLimit(message: "pinned_version_limit_exceeded"))
        XCTAssertEqual(ArtifactsClientError.classify(GoatCoreError.rpcFailure(message: "version_conflict at 3")), .versionConflict(message: "version_conflict at 3"))
        XCTAssertEqual(ArtifactsClientError.classify(GoatCoreError.rpcFailure(message: "permission_denied")), .denied(message: "permission_denied"))
        XCTAssertEqual(ArtifactsClientError.classify(GoatCoreError.rpcFailure(message: "disk full")), .host(message: "disk full"))
        XCTAssertNil(ArtifactsClientError.unavailable.hostMessage)
    }

    func testKindHelpersMatchRN() {
        XCTAssertEqual(ArtifactsModel.kindFilters.map(\.label), ["All", "HTML", "Markdown", "SVG", "Mermaid", "Chart", "Code"])
        XCTAssertEqual(ArtifactsModel.viewerMode(for: "svg"), .sandboxedHTML)
        XCTAssertEqual(ArtifactsModel.viewerMode(for: "mermaid"), .mermaid)
        XCTAssertEqual(ArtifactsModel.kindLabel("chart_json"), "Chart")
        XCTAssertEqual(ArtifactsModel.kindLabel("notebook"), "notebook")
        XCTAssertEqual(ArtifactsModel.sourceLabel(kind: "code", title: "retry.swift"), "swift")
        XCTAssertEqual(ArtifactsModel.sourceLabel(kind: "code", title: "notes.txt"), "Code")
        XCTAssertEqual(ArtifactsModel.lineNumbers("a\nb\nc"), "1\n2\n3")
        XCTAssertTrue(ArtifactsModel.sandboxDocument(kind: "svg", text: "<svg/>").hasPrefix("<!doctype html>"))
        XCTAssertTrue(ArtifactsModel.isValidTitle(" Report "))
        XCTAssertFalse(ArtifactsModel.isValidTitle("   "))
        XCTAssertFalse(ArtifactsModel.isValidTitle(String(repeating: "x", count: 201)))
        XCTAssertFalse(ArtifactsModel.isValidTitle("a\u{7}b"))
        XCTAssertEqual(ArtifactsModel.exportFileName(title: "Q4 report: final!", kind: "markdown"), "Q4_report_final_.md")
        XCTAssertEqual(ArtifactsBrowserModel.rowSubtitle(record("a", updated: 0), source: .live), "v1 · Markdown · Live")
    }
}

@MainActor
final class ArtifactsBrowserModelTests: XCTestCase {
    func testDisconnectedShowsTheConnectCardWithoutCallingTheHost() async {
        let client = FailingArtifactsClient()
        client.listError = .host(message: "must not be called")
        let model = ArtifactsBrowserModel(client: client, machineID: "mac-studio", machineLabel: "mac-studio")
        await model.loadList(connected: false)
        XCTAssertEqual(model.listState, .error(message: ""))
        let copy = model.errorCopy(message: "", connected: false)
        XCTAssertEqual(copy.title, "Connect to mac-studio to browse artifacts")
        XCTAssertEqual(copy.body, "Artifacts you open while connected stay readable here offline.")
    }

    func testUnattachedClientShowsCouldNotLoadArtifacts() async {
        let model = ArtifactsBrowserModel(client: UnattachedArtifactsClient(), machineID: "a", machineLabel: "a")
        await model.loadList(connected: true)
        XCTAssertEqual(model.listState, .error(message: ""))
        XCTAssertEqual(model.errorCopy(message: "", connected: true).title, "Could not load artifacts")
        XCTAssertEqual(model.errorCopy(message: "", connected: true).body, "Try again in a moment.")
    }

    func testDenialHidesTheHostTextAndOtherFailuresShowIt() async {
        let client = FailingArtifactsClient()
        let model = ArtifactsBrowserModel(client: client, machineID: "mac-studio", machineLabel: "mac-studio")
        client.listError = .denied(message: "permission_denied")
        await model.loadList(connected: true)
        XCTAssertEqual(model.listState, .error(message: ""))
        client.listError = .host(message: "Store is busy")
        await model.loadList(connected: true)
        XCTAssertEqual(model.listState, .error(message: "Store is busy"))
    }

    func testLiveListGroupsAndEmptyCopy() async {
        let model = ArtifactsBrowserModel(client: PreviewLibraryClient(), machineID: "mac-studio", machineLabel: "mac-studio")
        await model.loadList(connected: true)
        let groups = model.groups(query: "")
        XCTAssertEqual(groups?.pinned.map(\.artifactId), ["art_latency"])
        XCTAssertEqual(groups?.recent.map(\.artifactId), ["art_tokens", "art_beta", "art_backoff"])
        XCTAssertEqual(model.emptyTitle(query: ""), "No artifacts yet")
        model.kind = "svg"
        XCTAssertEqual(model.groups(query: "")?.isEmpty, true)
        XCTAssertEqual(model.emptyTitle(query: ""), "No matching artifacts")
    }
}

@MainActor
final class ArtifactViewerModelTests: XCTestCase {
    private func route(_ id: String = "art_latency", actions: Bool = false) -> ArtifactViewerRoute {
        ArtifactViewerRoute(machineID: "mac-studio", machineLabel: "mac-studio", artifactID: id, showActions: actions)
    }

    func testOpensLatestVersionLiveAndShowsTheMetaLine() async {
        let model = ArtifactViewerModel(route: route(), client: PreviewLibraryClient())
        await model.start(connected: true, connecting: false)
        XCTAssertEqual(model.title, "Pen relay latency report")
        XCTAssertEqual(model.version, 3)
        XCTAssertEqual(model.versionLine, "v3 of 3 · Latest · mac-studio")
        guard case .ready(let text, .live) = model.text else { return XCTFail("text should be live") }
        XCTAssertTrue(text.hasPrefix("# Pen relay latency report"))
        XCTAssertTrue(model.writable)
        await model.selectVersion(1)
        XCTAssertEqual(model.versionLine, "v1 of 3 · mac-studio")
    }

    func testRowEllipsisOpensMoreAtOnce() {
        XCTAssertEqual(ArtifactViewerModel(route: route(actions: true), client: PreviewLibraryClient()).sheet, .more)
        XCTAssertNil(ArtifactViewerModel(route: route(), client: PreviewLibraryClient()).sheet)
    }

    func testDisconnectedWithoutARecordWaitsOrFails() async {
        let waiting = ArtifactViewerModel(route: route(), client: PreviewLibraryClient())
        await waiting.start(connected: false, connecting: true)
        XCTAssertEqual(waiting.gateStatus, .waiting)
        let failed = ArtifactViewerModel(route: route(), client: PreviewLibraryClient())
        await failed.start(connected: false, connecting: false)
        XCTAssertEqual(failed.gateStatus, .failed)
    }

    func testPinLimitAndPinChangesUseRNWords() async {
        let client = FailingArtifactsClient()
        let model = ArtifactViewerModel(route: route("art_tokens"), client: client)
        await model.start(connected: true, connecting: false)
        client.pinError = .pinLimit(message: "pinned_version_limit_exceeded")
        await model.togglePin(version: 2, pinned: true)
        XCTAssertEqual(model.pinMessage, "This artifact already has 25 pinned versions. Unpin one first.")
        client.pinError = nil
        await model.togglePin(version: 2, pinned: true)
        XCTAssertNil(model.pinMessage)
        XCTAssertEqual(model.currentPinToggle?.action, .unpin)
    }

    func testRenameValidatesThenSavesAndStarToggles() async {
        let model = ArtifactViewerModel(route: route("art_beta"), client: PreviewLibraryClient())
        await model.start(connected: true, connecting: false)
        model.beginRename()
        XCTAssertEqual(model.renameValue, "iOS beta dashboard")
        model.editRename("   ")
        await model.performRename()
        XCTAssertTrue(model.renameError)
        model.editRename("Beta board")
        await model.performRename()
        XCTAssertFalse(model.renameOpen)
        XCTAssertEqual(model.title, "Beta board")
        await model.performStar()
        XCTAssertEqual(model.artifact?.starred, true)
    }

    func testDeleteReportsDoneAndRestoreConflictUsesRNWords() async {
        let client = FailingArtifactsClient()
        let model = ArtifactViewerModel(route: route("art_backoff"), client: client)
        await model.start(connected: true, connecting: false)
        client.restoreError = .versionConflict(message: "version_conflict")
        await model.performRestore(version: 1)
        XCTAssertEqual(model.actionError, "This artifact changed. Refresh and try again.")
        client.restoreError = nil
        await model.refreshAfterError()
        XCTAssertNil(model.actionError)
        await model.performRestore(version: 1)
        XCTAssertEqual(model.version, 3)
        XCTAssertEqual(model.versions.first?.change, "Restored v1")
        let deleted = await model.performDelete()
        XCTAssertTrue(deleted)
        XCTAssertNil(model.sheet)
    }

    func testDenialClosesTheViewerToTheListError() async {
        let client = FailingArtifactsClient()
        client.getError = .denied(message: nil)
        let model = ArtifactViewerModel(
            route: ArtifactViewerRoute(
                machineID: "mac-studio", machineLabel: "mac-studio", artifactID: "art_latency",
                record: try? await client.inner.getArtifact(machineID: "mac-studio", artifactID: "art_latency").artifact
            ),
            client: client
        )
        await model.start(connected: true, connecting: false)
        XCTAssertEqual(model.closedMessage, "")
    }

    func testViewerOffersRetryOnlyWhenTheClientCanLoad() async {
        let unattached = ArtifactViewerModel(route: route(), client: UnattachedArtifactsClient())
        await unattached.start(connected: true, connecting: false)
        XCTAssertEqual(unattached.gateStatus, .failed, "The unattached client cannot fetch the artifact")
        XCTAssertFalse(unattached.offersRetry(connected: true), "Retry would call the same client and can never load")

        let failing = FailingArtifactsClient()
        failing.getError = .host(message: "Store is busy")
        let attached = ArtifactViewerModel(route: route(), client: failing)
        await attached.start(connected: true, connecting: false)
        XCTAssertEqual(attached.gateStatus, .failed)
        XCTAssertTrue(attached.offersRetry(connected: true), "A working client that failed once is retried, as RN does")
        XCTAssertFalse(attached.offersRetry(connected: false), "RN shows Retry only on a connected machine")
    }

    func testOfflineTextIsUnavailableWithRNWords() async {
        let client = PreviewLibraryClient()
        let record = try? await client.getArtifact(machineID: "mac-studio", artifactID: "art_latency").artifact
        let model = ArtifactViewerModel(
            route: ArtifactViewerRoute(machineID: "mac-studio", machineLabel: "mac-studio", artifactID: "art_latency", record: record),
            client: client
        )
        await model.start(connected: false, connecting: false)
        XCTAssertEqual(model.text, .unavailable(message: nil))
        XCTAssertFalse(model.writable)
    }
}
