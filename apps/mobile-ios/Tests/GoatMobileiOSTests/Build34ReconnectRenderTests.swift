#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Opt-in PNGs (GOAT_SNAPSHOT_DIR=<dir>) of a bot chat and a thread that lost their connection, and of unsent messages. The clock is moved
/// instead of waiting for the delays.
@MainActor
final class Build34ReconnectRenderTests: XCTestCase {
    private enum Shot: String, CaseIterable {
        case botReconnecting = "bot-1-reconnecting", botOfflineSaved = "bot-2-phone-offline-saved", botUnreachable = "bot-3-unreachable"
        case botColdFailure = "bot-4-cold-failure", botLoading = "bot-5-loading", botOutboxOffline = "bot-6-outbox-offline"
        case botOutboxOnline = "bot-7-outbox-online"
    }

    private static let size = CGSize(width: 393, height: 852)

    private func directory() throws -> URL {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR (TEST_RUNNER_GOAT_SNAPSHOT_DIR on a simulator) to write PNGs")
        }
        let url = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func write(
        _ name: String, _ view: some View, locale: Locale, scheme: ColorScheme, to directory: URL, prepare: () async throws -> Void
    ) async throws {
        let window = UIWindow(frame: CGRect(origin: .zero, size: Self.size))
        window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        window.rootViewController = UIHostingController(rootView: NavigationStack { view }
            .environment(\.goatPalette, .resolved(for: scheme)).environment(\.colorScheme, scheme).environment(\.locale, locale)
            .environment(\.scenePhase, .active))
        window.makeKeyAndVisible()
        defer { window.isHidden = true; window.rootViewController = nil }
        // discipline-allow: test-fixed-sleep layout settles before a render; no child process or deadline
        try await Task.sleep(for: .milliseconds(400))
        try await prepare()
        // discipline-allow: test-fixed-sleep layout settles before a render; no child process or deadline
        try await Task.sleep(for: .milliseconds(700))
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        // A hostless test window has no scene, so drawHierarchy would be black.
        let image = UIGraphicsImageRenderer(size: Self.size, format: format).image { window.layer.render(in: $0.cgContext) }
        let suffix = "\(locale.identifier)-\(scheme == .dark ? "dark" : "light")"
        try XCTUnwrap(image.pngData()).write(to: directory.appendingPathComponent("\(name)-\(suffix).png"))
    }

    private func model(_ shot: Shot) async -> GoatBotFullViewModel {
        let service = ScriptedGoatBotService()
        if shot == .botColdFailure { await service.setError("loadChat", GoatCoreError.environmentOffline(environmentID: "mac-studio")) }
        if shot == .botLoading { await service.hold("loadChat:chat-main") }
        let model = shot == .botLoading
            ? GoatBotFullViewModel(service: service, clock: GoatBotFullFixtures.clock) : await GoatBotFullTestHarness.loaded(service)
        model.recovery.delay = { _ in .seconds(600) }
        model.link.isPhoneOffline = { shot == .botOfflineSaved }
        guard shot != .botLoading, shot != .botColdFailure else { return model }
        model.briefing = nil
        model.approvals = []
        let at = GoatBotFullFixtures.referenceDate
        func row(_ id: String, _ kind: GoatBotChatRowKind, _ text: String, _ minute: Double, _ delivery: GoatBotDelivery = .sent) -> GoatBotChatRow {
            GoatBotChatRow(id: id, kind: kind, text: text, createdAt: at.addingTimeInterval(minute * 60), delivery: delivery)
        }
        var rows = [
            row("u1", .user, "Is the release ready?", 0), row("b1", .bot, "Almost. Two checks are still running, and both passed last night.", 1),
        ]
        switch shot {
        case .botOutboxOffline:
            model.bot?.isConnected = false
            rows += [
                row("local-1", .user, "Ship it when they are green", 3, .waitingForConnection),
                row("local-2", .user, "And tell me when it is out", 4, .waitingForConnection),
            ]
        case .botOutboxOnline:
            model.outboxLine = ["local-2": true, "local-3": false]
            rows += [
                row("local-0", .user, "Summarise the open issues", 2, .failed(rejection: nil, reason: .provider)),
                row("local-1", .user, "Merge the docs change", 12, .failed(rejection: nil, reason: .unknownDelivery)),
                row("local-2", .user, "Then start the build", 22, .sending), row("local-3", .user, "And post the notes", 32, .sending),
            ]
        default: break
        }
        model.replaceRows(rows)
        if shot == .botReconnecting || shot == .botUnreachable { model.linkHealthProvider = { .init(path: .reconnecting) } }
        model.isShowingSavedMessages = shot == .botOfflineSaved
        return model
    }

    func testWriteBotChats() async throws {
        let directory = try directory(), previous = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(previous) }
        for locale in [Locale(identifier: "en"), Locale(identifier: "ko")] {
            GoatL10n.setActiveLocale(locale)
            for shot in Shot.allCases {
                for scheme in [ColorScheme.light, .dark] {
                    let model = await model(shot)
                    try await write(shot.rawValue, GoatBotChatView(viewModel: model), locale: locale, scheme: scheme, to: directory) {
                        let ahead: TimeInterval = shot == .botUnreachable ? 20 : shot == .botLoading ? 0 : 8
                        model.link.now = { Date().addingTimeInterval(ahead) }
                        model.syncLink()
                        model.link.advance()
                    }
                    model.cancelAllTasks()
                }
            }
        }
    }

    func testWriteThreads() async throws {
        let directory = try directory(), previous = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(previous) }
        for locale in [Locale(identifier: "en"), Locale(identifier: "ko")] {
            GoatL10n.setActiveLocale(locale)
            for name in ["thread-1-reconnecting", "thread-2-unreachable", "thread-3-outbox"] {
                for scheme in [ColorScheme.light, .dark] {
                    let host = try await SlowNetHost(connected: false)
                    host.bridge.savePage("thr-1", LiveGoatCoreClient.stamped(SlowNetHost.page([
                        SlowNetHost.message(1, "Find out why the login sometimes drops", user: true),
                        SlowNetHost.message(2, "Requests sent with the old token were refused while a new one was on its way."),
                    ]), at: Date().addingTimeInterval(-300)))
                    let thread = host.screen()
                    try await write(name, ThreadDetailView(viewModel: thread), locale: locale, scheme: scheme, to: directory) {
                        await thread.load()
                        thread.opening.now = { Date().addingTimeInterval(6) }
                        if name == "thread-2-unreachable" {
                            thread.opening.noteFailure(ThreadOpenFailure(kind: .unreachable, details: ""), socket: nil)
                        }
                        if name == "thread-3-outbox" {
                            let written = Date(timeIntervalSinceNow: -60), threadID = thread.threadID
                            func entry(_ id: String, _ text: String, _ status: OutboxEntryStatus = .queued) -> OutboxMessageEntry {
                                OutboxMessageEntry(id: "outbox-\(id)", threadID: threadID, text: text, createdAt: written, status: status)
                            }
                            thread.outboxEntries = [
                                entry("1", "Did you add a test?"), entry("2", "Open a pull request", .failed("The host refused it.")),
                                entry("3", "Then merge it"),
                            ]
                        }
                        thread.syncSocketStatus()
                    }
                }
            }
        }
    }
}
#endif
