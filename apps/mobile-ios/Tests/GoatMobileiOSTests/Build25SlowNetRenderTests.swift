#if canImport(UIKit) && !canImport(AppKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Opt-in PNGs (GOAT_SNAPSHOT_DIR=<dir>) of a thread screen on a slow, lost or failed connection, driven through the live
/// client. The clock of the screen is moved instead of waiting for the delays.
@MainActor
final class Build25SlowNetRenderTests: XCTestCase {
    private enum Shot: String, CaseIterable {
        case cached = "1-cached", skeleton = "2-skeleton", slow = "4-slow", slowSkeleton = "4-slow-skeleton"
        case stale = "5-stale", offline = "6-offline", offlineNothingSaved = "6-offline-nothing-saved", failed = "7-cold-failure"

        var hasSavedPage: Bool { [.cached, .slow, .stale, .offline].contains(self) }
        var isConnected: Bool { self != .offline && self != .offlineNothingSaved }
        var timesOut: Bool { self == .stale || self == .failed }
        /// Seconds the screen has been open.
        var elapsed: TimeInterval { self == .cached || self == .skeleton ? -0.6 : 6 }
    }

    private static let size = CGSize(width: 393, height: 852)

    private func lines(_ locale: Locale) -> [[String: Any]] {
        let isKorean = GoatL10n.isKoreanLocale(locale)
        let messages = [
            SlowNetHost.message(1, isKorean ? "로그인이 가끔 풀리는 문제를 찾아 줘" : "Find out why the login sometimes drops", user: true),
            SlowNetHost.message(2, isKorean
                ? "세션 토큰을 새로 받는 동안 이전 토큰으로 보낸 요청이 거절되고 있었습니다. 갱신이 끝날 때까지 요청을 잠시 기다리게 했습니다."
                : "Requests sent with the old token were refused while a new one was on its way. They now wait until the refresh ends."),
            SlowNetHost.message(3, isKorean ? "테스트도 추가했어?" : "Did you add a test?", user: true),
            SlowNetHost.message(4, isKorean
                ? "네. 갱신 중에 요청 세 개를 보내고 모두 성공하는지 확인합니다."
                : "Yes. It sends three requests during a refresh and checks that all of them succeed."),
        ]
        return messages.enumerated().map { index, line in
            line.merging(["runId": "r\(index / 2)", "at": "2026-12-22T01:0\(index):00Z"]) { _, new in new }
        }
    }

    func testWriteThreadOpenSnapshots() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR (TEST_RUNNER_GOAT_SNAPSHOT_DIR on a simulator) to write PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let previous = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(previous) }
        for locale in [Locale(identifier: "en"), Locale(identifier: "ko")] {
            GoatL10n.setActiveLocale(locale)
            for shot in Shot.allCases {
                for scheme in [ColorScheme.light, .dark] {
                    let image = try await render(shot, locale: locale, scheme: scheme)
                    let name = "\(shot.rawValue)-\(locale.identifier)-\(scheme == .dark ? "dark" : "light").png"
                    try XCTUnwrap(image.pngData()).write(to: directory.appendingPathComponent(name))
                }
            }
        }
    }

    private func render(_ shot: Shot, locale: Locale, scheme: ColorScheme) async throws -> UIImage {
        let host = try await SlowNetHost(connected: shot.isConnected)
        if !shot.timesOut {
            host.client.threadOpens.timing.pageTimeout = .seconds(60)
        }
        if shot.hasSavedPage {
            let saved = Date().addingTimeInterval(-12 * 60)
            host.bridge.savePage("thr-1", LiveGoatCoreClient.stamped(SlowNetHost.page(lines(locale)), at: saved))
        }
        host.bridge.answersPages = false
        let screen = host.screen()
        var offset: TimeInterval = 0
        screen.opening.now = { Date().addingTimeInterval(offset) }

        let palette = GoatColorPalette.resolved(for: scheme)
        let window = UIWindow(frame: CGRect(origin: .zero, size: Self.size))
        window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        window.rootViewController = UIHostingController(rootView: NavigationStack { ThreadDetailView(viewModel: screen) }
            .environment(\.goatPalette, palette).environment(\.colorScheme, scheme).environment(\.locale, locale)
            .environment(\.scenePhase, .active))
        window.makeKeyAndVisible()
        defer { window.isHidden = true; window.rootViewController = nil }

        let opening = Task { await screen.load() }
        if shot.timesOut || !shot.isConnected {
            await opening.value
        } else {
            await eventually("the request left") { !host.bridge.pages.isEmpty }
        }
        offset = shot.elapsed
        screen.syncSocketStatus()
        // discipline-allow: test-fixed-sleep layout settles before a render; no child process or deadline
        try? await Task.sleep(for: .milliseconds(900))
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        // A hostless test window has no scene, so drawHierarchy would be black.
        let image = UIGraphicsImageRenderer(size: Self.size, format: format).image { window.layer.render(in: $0.cgContext) }
        opening.cancel()
        host.bridge.answerHeldPages()
        return image
    }
}
#endif
