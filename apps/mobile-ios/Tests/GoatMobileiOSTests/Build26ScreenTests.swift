import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 26, lane 7: parts of a screen that have to start by themselves, on a real window. Testing only their models hid that
/// a task on a view with nothing in it never runs.
#if os(macOS)
@MainActor
final class Build26ScreenTests: XCTestCase {
    func testTheToolsSectionLoadsWhenThePageOpens() throws {
        let service = ToolsService()
        let screen = Build24Window(
            List { SettingsBotToolsHost(makeModel: { SettingsBotToolsModel(environmentID: "env", service: service) }) }.frame(height: 400),
            size: CGSize(width: 390, height: 400)
        )
        defer { screen.close() }
        XCTAssertTrue(screen.waits { service.loads > 0 }, "Nothing asked the computer for the tools")
    }

    func testSavedMessagesSaySoWhenTheComputerIsSlow() {
        let screen = Build24Window(
            // Bare in a stack, as the chat has it. A frame of its own would keep an empty row alive.
            VStack(spacing: 0) {
                // Long enough that the first picture is taken before the notice, also on a busy Mac.
                GoatBotSavedMessagesRow(delay: .seconds(2))
                Color.clear.frame(height: 40)
            },
            size: CGSize(width: 390, height: 80)
        )
        defer { screen.close() }
        XCTAssertTrue(screen.changes(within: 10), "The notice never appeared")
    }
}

private final class ToolsService: SettingsBotToolsServing, @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    var loads: Int { lock.withLock { count } }

    func loadSettingsBotTools(environmentID: String) async throws -> SettingsBotToolsSnapshot {
        lock.withLock { count += 1 }
        return SettingsBotToolsSnapshot(
            bots: [.init(id: "helper", name: "Helper", tools: .everything, cacheWindow: nil)],
            isWritable: true, supportsTools: true, supportsExcept: true, supportsCache: true
        )
    }
    func saveSettingsBotTools(
        environmentID: String, botID: String, kind: SettingsBotToolKind, selection: SettingsBotToolSelection, editedFrom original: SettingsBotToolSelection
    ) async throws {}
    func saveSettingsBotCacheWindow(environmentID: String, botID: String, minutes: Int?) async throws {}
}
#endif
