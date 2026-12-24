#if canImport(AppKit) && !targetEnvironment(macCatalyst)
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 32, lane 1: what VoiceOver reads in Korean, and what it reaches while a call covers the app.
@MainActor
final class Build32VoiceOverTests: XCTestCase {
    private static let ko = Locale(identifier: "ko")

    override func setUp() async throws { GoatL10n.setActiveLocale(Self.ko) }
    override func tearDown() async throws { GoatL10n.setActiveLocale(Locale(identifier: "en")) }

    private func labels(_ view: some View, size: CGSize = CGSize(width: 393, height: 700)) -> [String] {
        let screen = Build25Screen(view.environment(\.locale, Self.ko), size: size).settled()
        defer { screen.close() }
        return screen.labels
    }

    private func assertReads(_ expected: [String], not english: [String], in labels: [String], line: UInt = #line) {
        for text in expected { XCTAssertTrue(labels.contains(text), "\(text) is missing in \(labels)", line: line) }
        for text in english { XCTAssertFalse(labels.contains { $0.contains(text) }, "\(text) is left in \(labels)", line: line) }
    }

    func testTheInlineDiffReadsKorean() {
        let diff = ThreadInlineDiffView(unifiedDiff: "@@ -1 +1 @@\n-a\n+b", displayPath: "App.swift", onOpenFullDiff: {})
        assertReads(["App.swift 전체 diff 열기", "diff 복사"], not: ["Open full", "Copy diff"], in: labels(diff))
        assertReads(["diff 불러오는 중"], not: ["Loading"], in: labels(ThreadInlineDiffLoadingView()))
    }

    func testTheVoiceButtonReadsKorean() {
        assertReads(["라이브 음성 시작"], not: ["live voice"], in: labels(ThreadLiveVoiceEntryButton(enabled: true, isSessionActive: false, action: {})))
        assertReads(["라이브 음성 열기"], not: ["live voice"], in: labels(ThreadLiveVoiceEntryButton(enabled: true, isSessionActive: true, action: {})))
    }

    /// A list shows no rows to a test without a screen, so the names are asked for and the page is read as code.
    func testTheAppearancePageReadsEveryLanguage() throws {
        XCTAssertEqual(SettingsAppearancePage.spokenMode("라이트", Self.ko), "라이트 모드")
        XCTAssertEqual(SettingsAppearancePage.spokenTheme("GOAT", nil, Self.ko), "GOAT 테마")
        XCTAssertEqual(SettingsAppearancePage.spokenTheme("GOAT", .light, Self.ko), "GOAT 라이트 테마")
        XCTAssertEqual(SettingsAppearancePage.spokenTheme("GOAT", .dark, Self.ko), "GOAT 다크 테마")
        for language in GoatSupportedLocale.allCases where language != .en {
            let locale = Locale(identifier: language.rawValue)
            XCTAssertNotEqual(SettingsAppearancePage.spokenMode("X", locale), "X appearance", language.rawValue)
            for appearance in [SettingsThemeAppearance?.none, .light, .dark] {
                XCTAssertFalse(SettingsAppearancePage.spokenTheme("X", appearance, locale).hasSuffix("theme"), language.rawValue)
            }
        }
        let page = try code("Features/Settings/Pages/SettingsAppearancePage.swift")
        for call in ["Self.spokenMode(label, effectiveLocale)", "Self.spokenTheme(option.label, nil, effectiveLocale)", "Self.spokenTheme(label, appearance, effectiveLocale)"] {
            XCTAssertTrue(page.contains(".accessibilityLabel(\(call))"), call)
        }
    }

    private func code(_ path: String) throws -> String {
        try String(contentsOf: URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("Sources/" + path), encoding: .utf8)
    }

    func testTheSidebarButtonHasATranslatedName() throws {
        XCTAssertTrue(try code("Navigation/WorkspacePadShell.swift").contains(#".accessibilityLabel(GoatL10n.sourceText("Toggle sidebar"))"#))
        XCTAssertEqual(GoatL10n.sourceText("Toggle sidebar"), "사이드바 전환")
        XCTAssertEqual(GoatL10n.sourceText("Dismiss suggestions"), "제안 닫기")
    }

    // MARK: - The chat under a call

    private struct Chat: View {
        @Environment(\.liveVoiceRootHostID) private var hostID
        let open: (UUID?) -> Void
        var body: some View {
            VStack {
                Text("Chat below")
                Button("Call") { open(hostID) }
            }
        }
    }

    /// The notice comes before the first call to a computer. Under it, and under the call, the chat is out of reach.
    func testVoiceOverStaysInTheNoticeAndTheCall() async throws {
        let rig = Build23VoiceRig(), store = rig.makeStore()
        let screen = Build25Screen(
            Chat { store.openOrResume(target: rig.thread, computerName: "Studio", client: rig, presenterID: $0) }
                .liveVoiceOverlayMount(store: store, dictation: GlobalVoiceInputStore()),
            size: CGSize(width: 393, height: 700)
        ).settled()
        defer { screen.close() }
        XCTAssertTrue(screen.labels.contains("Chat below"))

        XCTAssertTrue(screen.press("Call"))
        XCTAssertTrue(store.awaitsStart)
        XCTAssertFalse(screen.settled().labels.contains("Chat below"), "The notice covers the chat")

        store.startAfterNotice()
        await rig.waitUntil { store.isConnected }
        XCTAssertFalse(screen.settled().labels.contains("Chat below"), "The call covers the chat")

        store.minimize()
        XCTAssertTrue(screen.settled().labels.contains("Chat below"), "The pill leaves the chat in reach")

        await store.endAndDismiss()
        XCTAssertTrue(screen.settled().labels.contains("Chat below"))
    }

    // MARK: - The app's window under the call's window (iOS)

    private final class Window { var hidden = false }

    private func cover() -> VoiceOverlayCover<Window> { VoiceOverlayCover(isHidden: { $0.hidden }, setHidden: { $0.hidden = $1 }) }

    func testTheAppComesBackWhenNothingCoversIt() {
        let app = Window(), cover = cover()
        cover.cover(app)
        XCTAssertTrue(app.hidden)
        cover.cover(app)
        XCTAssertTrue(app.hidden, "A second update changes nothing")
        cover.cover(nil)
        XCTAssertFalse(app.hidden, "Minimized, ended, or the view went away")
        cover.cover(nil)
        XCTAssertFalse(app.hidden)
    }

    func testMovingToAnotherWindowGivesTheFirstOneBack() {
        let first = Window(), second = Window(), cover = cover()
        cover.cover(first)
        cover.cover(second)
        XCTAssertFalse(first.hidden)
        XCTAssertTrue(second.hidden)
        cover.cover(nil)
        XCTAssertFalse(second.hidden)
    }

    func testAWindowSomethingElseHidStaysHidden() {
        let app = Window(), cover = cover()
        app.hidden = true
        cover.cover(app)
        cover.cover(nil)
        XCTAssertTrue(app.hidden)
    }
}
#endif

#if os(iOS)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// The real windows. The package's test target has no host app, so these need a runner that provides a window scene.
@MainActor
final class Build32VoiceOverWindowTests: XCTestCase {
    private func scene() throws -> UIWindowScene {
        guard let scene = UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }).first else {
            throw XCTSkip("no window scene in this test runner")
        }
        return scene
    }

    private func host(call: Bool, content: Bool = true) -> VoiceOverlayWindowHost {
        VoiceOverlayWindowHost(
            overlay: AnyView(EmptyView()), regions: VoiceOverlayRegions(), colorScheme: .light, isPresentingCall: call, hasContent: content
        )
    }

    func testTheAppWindowIsOutOfReachOnlyUnderACall() throws {
        let scene = try scene(), first = UIWindow(windowScene: scene), second = UIWindow(windowScene: scene)
        // UIKit reports a window that is not on screen as hidden, and the app's window is always on screen.
        for window in [first, second] { window.isHidden = false }
        defer { for window in [first, second] { window.isHidden = true } }
        let coordinator = VoiceOverlayWindowHost.Coordinator(regions: VoiceOverlayRegions())
        coordinator.attach(to: first)
        XCTAssertFalse(first.accessibilityElementsHidden)

        coordinator.update(host(call: true))
        XCTAssertTrue(first.accessibilityElementsHidden)
        XCTAssertEqual(coordinator.window?.accessibilityViewIsModal, true)

        coordinator.update(host(call: false))
        XCTAssertFalse(first.accessibilityElementsHidden, "Minimized, or dictation alone: the pill and the app are both in reach")
        XCTAssertEqual(coordinator.window?.accessibilityViewIsModal, false)

        coordinator.update(host(call: true))
        coordinator.attach(to: second)
        XCTAssertFalse(first.accessibilityElementsHidden, "The first window comes back")
        XCTAssertTrue(second.accessibilityElementsHidden)

        coordinator.attach(to: nil)
        XCTAssertFalse(second.accessibilityElementsHidden, "The view left its window")

        coordinator.attach(to: second)
        XCTAssertTrue(second.accessibilityElementsHidden)
        coordinator.update(host(call: false, content: false))
        XCTAssertFalse(second.accessibilityElementsHidden, "Ended")

        coordinator.update(host(call: true))
        coordinator.tearDown()
        XCTAssertFalse(second.accessibilityElementsHidden)
    }
}
#endif
