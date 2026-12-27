import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 29, lane 2: the screens a Korean reader sees most, and the catalog behind them in all nine languages.
final class Build29KoreanTextTests: XCTestCase {
    private static let ko = Locale(identifier: "ko")
    private static let en = Locale(identifier: "en")
    private static let languages: Set<String> = ["de", "en", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"]
    private static let root = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

    private static func catalog() throws -> [String: [String: String]] {
        let data = try Data(contentsOf: root.appendingPathComponent("Resources/Localizable.xcstrings"))
        let strings = try XCTUnwrap((JSONSerialization.jsonObject(with: data) as? [String: Any])?["strings"] as? [String: [String: Any]])
        return strings.mapValues { entry in
            (entry["localizations"] as? [String: [String: [String: String]]] ?? [:]).compactMapValues { $0["stringUnit"]?["value"] }
        }
    }

    // MARK: - The catalog

    func testEveryKeyHasTextInEveryLanguage() throws {
        let catalog = try Self.catalog()
        XCTAssertGreaterThanOrEqual(catalog.count, 2_167 + 692, "No key of Build 28 is dropped")
        let placeholder = try NSRegularExpression(pattern: #"%(?:\d+\$)?(?:@|lld|d)"#)
        func placeholders(_ text: String) -> [String] {
            placeholder.matches(in: text, range: NSRange(text.startIndex..., in: text)).map { String(text[Range($0.range, in: text)!]) }.sorted()
        }
        for (key, texts) in catalog {
            XCTAssertEqual(Set(texts.keys), Self.languages, key)
            for (language, text) in texts {
                XCTAssertFalse(text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, "\(key) \(language)")
                if key.hasPrefix("source:") {
                    XCTAssertEqual(placeholders(text), placeholders(key), "\(key) \(language)")
                }
            }
        }
    }

    func testEverySourceTextInTheCodeIsInTheCatalog() throws {
        let catalog = try Self.catalog()
        let sources = Self.root.appendingPathComponent("Sources")
        let files = try XCTUnwrap(FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil))
        var checked = 0
        for case let file as URL in files where file.pathExtension == "swift" {
            let code = try String(contentsOf: file, encoding: .utf8).split(separator: "\n", omittingEmptySubsequences: false)
                .filter { !$0.trimmingCharacters(in: .whitespaces).hasPrefix("//") }.joined(separator: "\n")
            var calls = ["sourceText(", "ThreadOrganizeCopy.text("]
            if code.contains("func localized(_ english: GoatL10nSourceText)") { calls.append("localized(") }
            for call in calls {
                for template in Self.literals(after: call, in: code) {
                    XCTAssertNotNil(catalog["source:" + template], "\(file.lastPathComponent): \(template)")
                    checked += 1
                }
            }
        }
        XCTAssertGreaterThan(checked, 700)
    }

    /// JSONSerialization and the string catalog compiler keep only one copy of a key that appears twice in one object, so
    /// a merge that adds the same key on both sides would ship one copy's text without any error (#7492 and #7497 both
    /// added the QR HTTPS refusal). This reads the raw file to catch that.
    func testTheRawCatalogHasNoDuplicateKeys() throws {
        XCTAssertEqual(
            try Self.duplicateKeys(in: Data(#"{"strings":{"a":{},"b":{"x":[{"y":"{,}","y":2}],"\u0078":0},"a":{"z":0}}}"#.utf8)),
            ["strings > b > x > y", "strings > b > x", "strings > a"],
            "The scanner finds duplicates at every depth"
        )
        let data = try Data(contentsOf: Self.root.appendingPathComponent("Resources/Localizable.xcstrings"))
        XCTAssertEqual(try Self.duplicateKeys(in: data), [])
    }

    /// The path of every key that appears again in the same JSON object, in the order the repeats appear.
    private static func duplicateKeys(in data: Data) throws -> [String] {
        struct Container {
            let isObject: Bool
            var keys: Set<String> = []
            var expectsKey: Bool
            var lastKey = ""
        }
        let quoteByte = UInt8(ascii: "\""), backslash = UInt8(ascii: "\\")
        return try data.withUnsafeBytes { (bytes: UnsafeRawBufferPointer) throws -> [String] in
            guard let base = bytes.baseAddress else { return [] }
            var stack: [Container] = []
            var duplicates: [String] = []
            var index = 0
            while index < bytes.count {
                switch bytes[index] {
                case quoteByte:
                    // The string ends at the next quote that follows an even number of backslashes.
                    var end = index
                    repeat {
                        guard let quote = memchr(base + end + 1, Int32(quoteByte), bytes.count - end - 1) else {
                            throw CocoaError(.propertyListReadCorrupt)
                        }
                        end = base.distance(to: UnsafeRawPointer(quote))
                        var slashes = 0
                        while bytes[end - 1 - slashes] == backslash { slashes += 1 }
                        if slashes.isMultiple(of: 2) { break }
                    } while true
                    if let top = stack.indices.last, stack[top].isObject, stack[top].expectsKey {
                        let raw = bytes[(index + 1)..<end]
                        let key = raw.contains(backslash)
                            ? try XCTUnwrap(JSONSerialization.jsonObject(with: Data(bytes[index...end]), options: .fragmentsAllowed) as? String)
                            : String(decoding: raw, as: UTF8.self)
                        if !stack[top].keys.insert(key).inserted {
                            duplicates.append((stack.dropLast().map(\.lastKey) + [key]).filter { !$0.isEmpty }.joined(separator: " > "))
                        }
                        stack[top].lastKey = key
                        stack[top].expectsKey = false
                    }
                    index = end
                case UInt8(ascii: "{"): stack.append(Container(isObject: true, expectsKey: true))
                case UInt8(ascii: "["): stack.append(Container(isObject: false, expectsKey: false))
                case UInt8(ascii: "}"), UInt8(ascii: "]"): _ = stack.popLast()
                case UInt8(ascii: ","):
                    if let top = stack.indices.last, stack[top].isObject { stack[top].expectsKey = true }
                default: break
                }
                index += 1
            }
            return duplicates
        }
    }

    /// The string literals passed first to a call, with each interpolation as its numbered placeholder.
    private static func literals(after call: String, in code: String) -> [String] {
        code.components(separatedBy: call).dropFirst().compactMap { rest in
            var characters = Array(rest.drop { $0.isWhitespace })[...]
            guard characters.popFirst() == "\"" else { return nil }
            var template = "", count = 0
            while let character = characters.popFirst(), character != "\"" {
                guard character == "\\" else { template.append(character); continue }
                guard let escaped = characters.popFirst() else { break }
                guard escaped == "(" else { template.append(escaped == "n" ? "\n" : escaped); continue }
                var depth = 1
                while depth > 0, let inner = characters.popFirst() { depth += inner == "(" ? 1 : inner == ")" ? -1 : 0 }
                count += 1
                template += "%\(count)$@"
            }
            return template
        }
    }

    func testTheFeatureKeysOfEnglishAndKoreanAreInEveryLanguage() throws {
        let catalog = try Self.catalog()
        for key in MobileFeatureL10n.Key.allCases {
            XCTAssertEqual(catalog[key.rawValue].map { Set($0.keys) }, Self.languages, key.rawValue)
        }
        XCTAssertEqual(MobileFeatureL10n.string(.inboxFilterApprovals, locale: Locale(identifier: "de")), "Freigaben")
        XCTAssertEqual(MobileFeatureL10n.format(.inboxNeedYouCount, locale: Self.ko, 3), "3건 대기 중")
    }

    // MARK: - Pull requests

    func testThePullRequestFiltersReadKorean() {
        XCTAssertEqual(PullRequestListStateFilter.allCases.map { $0.label(Self.ko) }, ["열림", "닫힘", "병합됨", "모든 상태"])
        XCTAssertEqual(PullRequestInvolvementFilter.allCases.map { $0.label(Self.ko) }, ["모든 PR", "내 리뷰", "내가 작성"])
        XCTAssertEqual(PullRequestDraftFilter.allCases.map { $0.label(Self.ko) }, ["초안만", "초안 숨기기"])
        XCTAssertEqual(PullRequestReviewFilter.allCases.map { $0.label(Self.ko) }, ["승인됨", "변경 요청됨", "리뷰 필요", "리뷰 없음"])
        XCTAssertEqual(PullRequestChecksFilter.allCases.map { $0.menuTitle(Self.ko) }, ["검사 통과", "검사 실패"])
        XCTAssertEqual(PullRequestListEmptyReason.noMatchingPullRequests.title(Self.ko), "일치하는 풀 리퀘스트 없음")
        XCTAssertEqual(PullRequestListEmptyReason.environmentOffline.title(Self.ko), "환경이 오프라인입니다")
        XCTAssertEqual(
            PullRequestListEmptyReason.environmentOffline.detail(Self.ko), "이 기기에 저장되지 않은 풀 리퀘스트를 불러오려면 다시 연결하세요."
        )
        XCTAssertEqual(PullRequestListStateFilter.open.label(Self.en), "Open")
    }

    // MARK: - Threads

    private func menu(_ locale: Locale) -> [ThreadRowMenuEntry] {
        var context = ThreadRowActionContext(
            row: ThreadListRowModel(
                thread: ThreadListFixtures.thread("a"), lifecycle: ThreadListLifecycle(), variant: .card, snoozed: false, pinned: false,
                canMoveUp: false, canMoveDown: false
            ),
            capabilities: [.settlement, .snooze, .pinning], calls: [.settle, .snooze, .rename, .delete],
            presets: ThreadsSnoozePresets.resolve([.after(minutes: 180)], now: Date(timeIntervalSince1970: 0), locale: locale)
        )
        context.locale = locale
        context.canFork = true
        context.canForkIntoWorktree = true
        return ThreadRowActionResolver.layoutMenu(ThreadRowActionResolver.menu(context), nested: true, locale: locale)
    }

    func testTheThreadMenuReadsKoreanAndKeepsItsLayout() throws {
        let korean = menu(Self.ko), english = menu(Self.en)
        XCTAssertEqual(korean.map(\.title), ["스레드 복사", "스레드 ID 복사", "정리", "다시 알림", "고정", "더보기"])
        XCTAssertEqual(english.map(\.title), ["Copy thread", "Copy thread ID", "Settle", "Snooze", "Pin", "More"])
        XCTAssertEqual(korean.map(\.action), english.map(\.action))
        XCTAssertEqual(korean[3].children.map(\.title), ["3시간 후", "사용자 지정…"])
        let more = try XCTUnwrap(korean.last).children
        XCTAssertEqual(more.map(\.title), ["스레드 포크", "이름 변경", "보관", "삭제"])
        XCTAssertEqual(more.first?.children.map(\.title), ["스레드 포크", "새 워크트리에 스레드 포크"])
    }

    func testTheSnoozeRowsReadEveryLanguage() {
        let friday = Date(timeIntervalSince1970: 1_798_160_400) // 2026-12-25 01:00 UTC, a Friday
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        func labels(_ language: String) -> [String] {
            ThreadsSnoozePresets.resolve(
                [.after(minutes: 90), .at(day: "sunday", hour: 9, minute: 0), .at(day: "friday", hour: 9, minute: 0)],
                now: friday, calendar: calendar, locale: Locale(identifier: language)
            ).map(\.label)
        }
        XCTAssertEqual(labels("en"), ["In 90 minutes", "Sunday", "Next Friday"])
        XCTAssertEqual(labels("ko"), ["90분 후", "일요일", "다음 금요일"])
        XCTAssertEqual(labels("fr"), ["Dans 90 minutes", "Dimanche", "Vendredi prochain"])
        XCTAssertEqual(labels("zh"), ["90 分钟后", "星期日", "下星期五"])
    }

    // MARK: - Inbox

    func testTheInboxNamesItsRequestsInKorean() {
        func label(_ kind: InboxDecisionKind) -> String {
            let item = InboxDecisionItem(
                id: "i", threadID: "t", kind: kind, title: "T", summary: "", requiresBiometricApproval: false, machineID: "m"
            )
            return inboxKindLabel(for: item, locale: Self.ko)
        }
        XCTAssertEqual([.userInput, .approval, .decision, .secret, .handoff].map(label), ["질문", "승인", "결정", "시크릿", "인수인계"])
        XCTAssertEqual(InboxApprovalRequest.defaultOptions.map { $0.localizedLabel(Self.ko) }, ["이번만 허용", "이 세션 동안 허용", "거절"])
        XCTAssertEqual(InboxApprovalOption(decision: .accept, label: "Ship it").localizedLabel(Self.ko), "Ship it", "Other words stay as sent")
        XCTAssertEqual(InboxApprovalOption(decision: .acceptAlways, label: "Allow always").localizedLabel(Self.ko), "항상 허용")
        let handoff = InboxHandoffRequest(title: "T", reason: "", target: .desktop, kindLabel: "signin", stateLabel: "waiting", canCancel: false)
        XCTAssertEqual(handoff.metaLabel(Self.ko), "데스크톱 · 기다리는 중")
        XCTAssertEqual(inboxFocusStatusLabel(position: 1, total: 3, locale: Self.ko), "3개 중 1")
    }

    // MARK: - Computers, pairing and the account

    func testTheDefaultComputerHeadingInEveryLanguage() throws {
        let texts = try XCTUnwrap(Self.catalog()["source:Default computer"])
        XCTAssertEqual(texts["ko"], "기본 기기")
        XCTAssertEqual(Set(texts.values).count, 9)
        XCTAssertEqual(SettingsMachineCopy.defaultComputer, "Default computer")
    }

    func testAnotherComputerNeedsAFirstOne() {
        XCTAssertEqual(PairingCopy.title(for: .addServer, hasMachines: false, locale: Self.ko), "컴퓨터 연결")
        XCTAssertEqual(PairingCopy.title(for: .addServer, hasMachines: true, locale: Self.ko), "다른 기기 연결")
        XCTAssertEqual(PairingCopy.title(for: .addServer, hasMachines: false, locale: Self.en), "Pair a computer")
        XCTAssertEqual(PairingCopy.title(for: .addServer, hasMachines: true, locale: Self.en), "Pair another computer")
        XCTAssertEqual(PairingCopy.title(for: .hub, hasMachines: false, locale: Self.ko), "컴퓨터 연결")
    }

    @MainActor
    func testThePairingFormCountsItsComputers() async {
        for (machines, title) in [([], "Pair a computer"), ([MachineSummary.fixture("a")], "Pair another computer")] as [([MachineSummary], String)] {
            let model = PairingViewModel(
                client: SpyPairingClient(machines: machines), identity: .preview, route: AddEnvironmentRoute(intent: .addServer)
            )
            await model.load()
            XCTAssertEqual(model.title, title)
        }
    }

    func testThePairingFormSaysWhereWordsAndFilesGo() throws {
        XCTAssertEqual(PairingCopy.aiProviderNote(locale: Self.ko), "입력한 프롬프트와 공유한 파일은 연결된 컴퓨터에 설정된 AI 제공업체로 전송됩니다.")
        let form = try String(contentsOf: Self.root.appendingPathComponent("Sources/Features/Pairing/AddEnvironmentView.swift"), encoding: .utf8)
        let note = try XCTUnwrap(form.range(of: "hint(PairingCopy.aiProviderNote("))
        let scanner = try XCTUnwrap(form.range(of: "PairingScanCard(viewModel:"))
        XCTAssertLessThan(note.lowerBound, scanner.lowerBound, "It is read before the first scan")
    }

    /// "pr_status_open" holds the verb, 열기.
    func testAnOpenPullRequestIsNamedByItsState() {
        XCTAssertEqual(ForgeText.statusOpen.string(Self.ko), "열림")
        XCTAssertEqual(ForgeText.statusOpen.string(Locale(identifier: "de")), "Offen")
    }

    func testTheAccountCardOfThePairingScreenReadsKorean() {
        func text(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: Self.ko) }
        XCTAssertEqual(text("GOAT Account"), "GOAT 계정")
        XCTAssertEqual(text("Online on your account"), "내 계정에서 온라인")
        XCTAssertEqual(text("Removed from machine"), "컴퓨터에서 제거됨")
        XCTAssertEqual(text("Connect"), "연결")
        XCTAssertEqual(text("Approve on \("Mac Studio")"), "Mac Studio에서 승인하세요")
        XCTAssertEqual(text("Unbind mesh"), "메시 연결 해제")
    }

    func testDeletingTheAccountReadsKorean() {
        func text(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: Self.ko) }
        XCTAssertEqual(text("Before you delete"), "삭제하기 전에 확인하세요")
        XCTAssertEqual(text("Permanently deleted"), "영구적으로 삭제되는 항목")
        XCTAssertEqual(text("Stays on your computer"), "컴퓨터에 그대로 유지되는 항목")
        XCTAssertEqual(text("Permanently delete account"), "계정 영구 삭제")
        XCTAssertEqual(SettingsAccountCopy.deletePhrase, "DELETE ACCOUNT", "The computer checks this phrase")
    }
}

// MARK: - The sweep of a live work-log label

#if os(macOS)
@MainActor
final class Build29WorkLogSweepTests: XCTestCase {
    func testTheSweepNeedsAScreenThatIsSeen() {
        func sweeps(tab: Bool = true, onScreen: Bool = true) -> Bool {
            ThreadShimmerLabel.shouldAnimate(reduceMotion: false, scenePhase: .active, tabActive: tab, isOnScreen: onScreen)
        }
        XCTAssertTrue(sweeps())
        XCTAssertFalse(sweeps(tab: false))
        XCTAssertFalse(sweeps(onScreen: false))
    }

    func testTheSweepStopsWhenItsTabIsHidden() throws {
        try XCTSkipIf(NSWorkspace.shared.accessibilityDisplayShouldReduceMotion, "Reduce Motion keeps the label still")
        let state = Build29SweepState()
        let screen = Build24Window(Build29SweepScreen(state: state), size: CGSize(width: 300, height: 40))
        defer { screen.close() }
        XCTAssertTrue(screen.waits { state.sweeps == [true] }, "It sweeps while the tab is open: \(state.sweeps)")
        state.tabActive = false
        XCTAssertTrue(screen.waits { state.sweeps == [true, false] }, "It stops with the tab: \(state.sweeps)")
        state.tabActive = true
        XCTAssertTrue(screen.waits { state.sweeps == [true, false, true] }, "It sweeps again: \(state.sweeps)")
    }

    /// Reads the source: a window without a display draws no frames that could show the end of the sweep.
    func testTheSweepEndsWithAnAnimation() throws {
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Threads/Detail/ThreadWorkLogGlyphs.swift")
        let code = try String(contentsOf: file, encoding: .utf8)
        XCTAssertTrue(code.contains("withAnimation(.linear(duration: 0)) { sweep = false }"))
        XCTAssertFalse(code.contains("disablesAnimations"))
    }
}

@MainActor @Observable
private final class Build29SweepState {
    var tabActive = true
    @ObservationIgnored private(set) var sweeps: [Bool] = []

    /// Keeps the changes: SwiftUI may say the same state twice.
    func record(_ on: Bool) { if sweeps.last != on { sweeps.append(on) } }
}

private struct Build29SweepScreen: View {
    let state: Build29SweepState

    var body: some View {
        label.environment(\.workspaceTabActive, state.tabActive)
    }

    private var label: ThreadShimmerLabel {
        var label = ThreadShimmerLabel("Working", glyph: .thought)
        label.onSweepChange = { state.record($0) }
        return label
    }
}
#endif
