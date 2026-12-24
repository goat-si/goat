import CoreText
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 31: the silent model notice, Korean text and the iPad list.
@MainActor
final class Build31PolishTests: XCTestCase {
    private typealias Harness = Build23ThreadDetailSteerSyncTests
    private static let ko = Locale(identifier: "ko_KR")
    private static let silent: [String: Any] = ["state": "silent", "runId": "run_1", "since": "2026-12-22T01:00:30Z"]

    // MARK: The silent model notice

    private func silentThread(_ requests: [[String: Any]], card: [String: Any] = [:]) async throws -> (ThreadDetailViewModel, Harness, Harness.Host) {
        let harness = Harness()
        nonisolated(unsafe) let lines = Harness.running + requests
        let host = try await harness.makeHost(lines: { lines })
        let vm = await harness.openThread(host)
        harness.sendCard(host, ["providerWait": Self.silent].merging(card) { _, new in new })
        vm.applyTurnControl()
        return (vm, harness, host)
    }

    func testTheNoticeShowsWhileNothingWaitsForThePerson() async throws {
        let (vm, _, _) = try await silentThread([])
        XCTAssertEqual(vm.visibleProviderWait?.state, .silent)
    }

    /// The model is not silent, it waits for the person.
    func testNoSilentNoticeWhileARequestWaits() async throws {
        let requests: [(String, [String: Any])] = [
            ("secret", ["kind": "secret", "secret": ["kind": "value", "label": "API key"]]),
            ("approval", ["kind": "approval", "requestKind": "command", "summary": "Run tests"]),
            ("question", ["kind": "question", "questions": [["id": "q1", "question": "Which one?", "options": [["label": "A"], ["label": "B"]]]]]),
        ]
        for (name, fields) in requests {
            let opened = Harness.line(6, "request.opened", fields.merging(["requestId": "req-\(name)", "runId": "run_1"]) { old, _ in old })
            let (vm, _, _) = try await silentThread([opened])
            XCTAssertTrue(ThreadOpenFacts.hasOpenRequest(in: vm.messages), "\(name) is open")
            XCTAssertNil(vm.visibleProviderWait, name)
            let resolved = Harness.line(7, "request.resolved", ["requestId": "req-\(name)", "runId": "run_1", "outcome": "accept"])
            let (answered, _, _) = try await silentThread([opened, resolved])
            XCTAssertFalse(ThreadOpenFacts.hasOpenRequest(in: answered.messages), "\(name) is answered")
            XCTAssertNotNil(answered.visibleProviderWait, "\(name) was answered, so silence is news again")
        }
    }

    /// A request outside the loaded page, or in a worker of the thread, is known only from the thread's card.
    func testNoSilentNoticeWhileTheCardSaysItWaits() async throws {
        for card: [String: Any] in [["openAsks": 1], ["children": ["needsYou": 1]]] {
            let (vm, _, _) = try await silentThread([], card: card)
            XCTAssertNil(vm.visibleProviderWait, "\(card)")
        }
    }

    func testAnExhaustedProviderStillSaysSoWhileARequestWaits() async throws {
        let opened = Harness.line(6, "request.opened", ["requestId": "req-1", "runId": "run_1", "kind": "approval", "summary": "Run tests"])
        let (vm, harness, host) = try await silentThread([opened])
        harness.sendCard(host, ["providerWait": ["state": "exhausted", "runId": "run_1", "since": "2026-12-22T01:00:30Z"]])
        vm.applyTurnControl()
        XCTAssertEqual(vm.visibleProviderWait?.state, .exhausted)
    }

    // MARK: Korean text

    func testDropMeansThrowAwayInKorean() {
        XCTAssertEqual(ThreadResendCardCopy.dropLabel(locale: Self.ko), "버리기")
        XCTAssertEqual(GoatL10n.sourceText("Drop", locale: Self.ko), "버리기")
        XCTAssertTrue(ThreadResendCardCopy.fallbackSummary(locale: Self.ko).contains("버리세요"))
        let question = InboxQuestion(id: "goat2:resend", header: "", question: "", options: [InboxQuestionOption(label: "Drop", value: "dropped")])
        XCTAssertEqual(InboxRequestCopy.label(of: question.options[0], in: question, Self.ko), "버리기")
    }

    func testAutoSettleNeverIsNotAboutArchiving() {
        XCTAssertEqual(GoatL10n.sourceText("Never", locale: Self.ko), "안 함")
    }

    /// Every entry has words in all nine languages.
    func testTheCatalogIsCompleteInNineLanguages() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let data = try Data(contentsOf: root.appendingPathComponent("Resources/Localizable.xcstrings"))
        let strings = try XCTUnwrap((JSONSerialization.jsonObject(with: data) as? [String: Any])?["strings"] as? [String: [String: Any]])
        XCTAssertGreaterThanOrEqual(strings.count, 3_926)
        for (key, entry) in strings where key.hasPrefix("source:") {
            let translations = entry["localizations"] as? [String: [String: Any]] ?? [:]
            for language in ["de", "en", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"] {
                let value = (translations[language]?["stringUnit"] as? [String: Any])?["value"] as? String
                XCTAssertFalse(value?.trimmingCharacters(in: .whitespaces).isEmpty ?? true, "\(key) in \(language)")
            }
        }
    }

    // MARK: The iPad list

    /// Labels at 12 pt: 봇, 스레드, 받은함, 라이브러리, 설정. The list is 280 to 380 pt wide, which leaves 242 to 342 for the tabs.
    func testALongTabLabelGetsTheWidthItNeeds() {
        let labels: [CGFloat] = [20, 33, 33, 55, 22]
        for available: CGFloat in [242, 282, 342] {
            let widths = WorkspaceTabRowLayout.widths(labels: labels, available: available)
            XCTAssertEqual(widths.reduce(0, +), available, accuracy: 0.01)
            for (width, label) in zip(widths, labels) {
                XCTAssertGreaterThanOrEqual(width, label, "at \(available)")
                XCTAssertGreaterThanOrEqual(width, 44, "at \(available)")
            }
        }
        XCTAssertEqual(Set(WorkspaceTabRowLayout.widths(labels: labels, available: 342)).count, 1, "with room all tabs are the same")
        XCTAssertEqual(WorkspaceTabRowLayout.widths(labels: [20, 33, 33, 55], available: 360), [90, 90, 90, 90], "the iPhone dock stays as it was")
    }

    /// In the narrowest list a label keeps most of its size. The strip shrinks it to 60% before it cuts it off.
    func testEveryLanguageKeepsMostOfATabLabel() {
        for language in ["de", "en", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"] {
            let locale = Locale(identifier: language)
            let titles = WorkspaceTab.allCases.map { $0.localizedTitle(locale: locale) } + [GoatL10n.string(.settingsTitle, locale: locale)]
            let labels = titles.map { title -> CGFloat in
                let font = CTFontCreateUIFontForLanguage(.system, 12, nil)!
                let line = CTLineCreateWithAttributedString(NSAttributedString(string: title, attributes: [.init(kCTFontAttributeName as String): font]))
                return CGFloat(CTLineGetTypographicBounds(line, nil, nil, nil))
            }
            for (title, (width, label)) in zip(titles, zip(WorkspaceTabRowLayout.widths(labels: labels, available: 242), labels)) {
                XCTAssertGreaterThanOrEqual(width / label, 0.72, "\(language) \(title): \(Int(label)) pt in \(Int(width))")
            }
        }
    }

    /// "Bandeja de entrada" and the others do not fit: the long ones give way, every tab stays a touch target.
    func testLabelsThatCannotFitShrinkTogether() {
        let widths = WorkspaceTabRowLayout.widths(labels: [24, 30, 104, 58, 44], available: 242)
        XCTAssertEqual(widths.reduce(0, +), 242, accuracy: 0.01)
        XCTAssertTrue(widths.allSatisfy { $0 >= 43.99 }, "\(widths)")
        XCTAssertEqual(widths.max(), widths[2])
    }

    func testEveryTabSaysWhatToChoose() {
        for slot in WorkspaceTab.allCases.map({ WorkspaceSlot.tab($0) }) + [.settings] {
            let prompt = WorkspaceEmptyDetail.prompt(for: slot, locale: Self.ko)
            XCTAssertFalse(prompt.title.isEmpty)
            XCTAssertFalse(prompt.detail.isEmpty)
            XCTAssertEqual(prompt.offersNewThread, slot == .tab(.bots) || slot == .tab(.threads))
        }
        XCTAssertEqual(WorkspaceEmptyDetail.prompt(for: .tab(.library), locale: Self.ko).title, "항목을 선택하세요")
    }

    func testTheOpenThreadIsTheSelectedRow() async {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        await workspace.refresh()
        func thread(_ id: String, on machine: String) -> ThreadSummary {
            ThreadSummary(id: id, title: id, projectName: "p", machineName: machine, previewText: "", runState: .idle, unreadCount: 0,
                          isPinned: false, isArchived: false, machineID: machine)
        }
        let row = thread("macbookpro2::thr-pen-route", on: "macbookpro2")
        XCTAssertFalse(workspace.isOpenThread(row))
        for id in ["thr-pen-route", "macbookpro2::thr-pen-route"] {
            workspace.openThread(id: id, machineID: "macbookpro2")
            XCTAssertTrue(workspace.isOpenThread(row), id)
            XCTAssertTrue(workspace.isOpenThread(thread("thr-pen-route", on: "macbookpro2")), id)
            XCTAssertFalse(workspace.isOpenThread(thread("mac-studio::thr-pen-route", on: "mac-studio")), "the same id on another computer")
            XCTAssertFalse(workspace.isOpenThread(thread("macbookpro2::thr-other", on: "macbookpro2")))
        }
    }
}

#if canImport(UIKit)
import UIKit

extension Build31PolishTests {
    @MainActor @Observable
    final class Appearance { var scheme = ColorScheme.light }

    private struct Hub: View {
        let appearance: Appearance
        let model: SettingsHubViewModel

        var body: some View {
            NavigationStack { SettingsHubView(model: model) }
                .environment(\.goatPalette, .resolved(for: appearance.scheme))
                .environment(\.colorScheme, appearance.scheme)
        }
    }

    /// On an iPad the Settings list stays on screen while Appearance beside it switches between Light and Dark.
    func testEverySettingsRowFollowsLightAndDark() async throws {
        let model = SettingsHubPreviewFixtures.model(), appearance = Appearance()
        await model.load()
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 380, height: 1_700))
        window.rootViewController = UIHostingController(rootView: Hub(appearance: appearance, model: model))
        window.makeKeyAndVisible()
        defer {
            window.isHidden = true
            window.rootViewController = nil
        }
        for scheme in [ColorScheme.light, .dark, .light, .dark] {
            appearance.scheme = scheme
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            // discipline-allow: test-fixed-sleep real UIKit layout and display frames; no child process or deadline
            try await Task.sleep(for: .seconds(0.6))
            window.layoutIfNeeded()
            let palette = GoatColorPalette.resolved(for: scheme)
            let surfaces = try rowSurfaces(in: window)
            XCTAssertGreaterThan(surfaces.count { $0.1 == palette.card.hexString }, 8)
            // A header has no surface of its own and shows the screen.
            for (name, colour) in surfaces where colour != palette.screen.hexString {
                XCTAssertEqual(colour, palette.card.hexString, "\(name) in \(scheme)")
            }
        }
    }

    /// The colour at the left edge of each row, where nothing is drawn on its surface.
    private func rowSurfaces(in window: UIWindow) throws -> [(String, String)] {
        func cells(_ view: UIView) -> [UICollectionViewCell] { ((view as? UICollectionViewCell).map { [$0] } ?? []) + view.subviews.flatMap(cells) }
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let image = UIGraphicsImageRenderer(bounds: window.bounds, format: format).image { window.layer.render(in: $0.cgContext) }
        let bitmap = try XCTUnwrap(image.cgImage)
        var bytes = [UInt8](repeating: 0, count: bitmap.width * bitmap.height * 4)
        let context = try XCTUnwrap(CGContext(
            data: &bytes, width: bitmap.width, height: bitmap.height, bitsPerComponent: 8, bytesPerRow: bitmap.width * 4,
            space: XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB)), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        context.draw(bitmap, in: CGRect(x: 0, y: 0, width: bitmap.width, height: bitmap.height))
        return cells(window).enumerated().compactMap { index, cell in
            let frame = cell.convert(cell.bounds, to: window)
            guard cell.bounds.height >= 40, window.bounds.contains(frame) else { return nil }
            let at = (Int(frame.midY) * bitmap.width + Int(frame.minX) + 6) * 4
            return ("row \(index) at \(Int(frame.midY))", String(format: "#%02X%02X%02X", bytes[at], bytes[at + 1], bytes[at + 2]))
        }
    }
}
#endif
