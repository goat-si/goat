import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Parity pass 12, New task picker routes.
@MainActor
final class S8P12NewTaskPickerRouteTests: XCTestCase {
    private func source(_ path: String) throws -> String {
        try String(
            contentsOf: URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
                .deletingLastPathComponent().appendingPathComponent(path),
            encoding: .utf8
        )
    }

    /// P12O1-01: the sheet draws its own header, so the route hides the navigation bar as the thread's picker route
    /// does (ComposerPickerRouteView.swift:25-27).
    func testBothNewTaskPickerRoutesHideTheNavigationBar() throws {
        let file = try source("Sources/Features/Threads/NewTask/NewTaskSettingsRoutes.swift")
        XCTAssertEqual(file.components(separatedBy: ".toolbar(.hidden, for: .navigationBar)").count - 1, 2,
                       "NewTaskThreadSettingsScreen and NewTaskModelPickerScreen each hide the bar")
    }

    /// P12O1-02: with no active draft there is nothing to edit; the route closes instead of drawing an empty sheet.
    func testWithoutAnActiveDraftThePickerRoutesClose() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("s8p12-\(UUID().uuidString)")
        addTeardownBlock { try? FileManager.default.removeItem(at: directory) }
        let flow = NewTaskFlowStore(
            client: PreviewGoatCoreClient(),
            store: NewTaskDraftStore(fileURL: directory.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        )
        let models = NewTaskDraftModelCache(flow: flow)
        XCTAssertEqual(NewTaskDestinations.pickerRouteContent(models: models), .close)
        _ = models.model(for: GoatThreadDraft(requestId: "d", environmentId: "mac-studio", projectId: "proj-goat"))
        XCTAssertEqual(NewTaskDestinations.pickerRouteContent(models: models), .picker)
    }
}
