import XCTest
@testable import GoatMobileiOSCore

/// Build 30, lane 1: the screens Build 29 left partly in English. The catalog itself is checked in Build29KoreanTextTests.
final class Build30KoreanTextTests: XCTestCase {
    private static let ko = Locale(identifier: "ko")
    private static let root = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

    private func korean(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: Self.ko) }

    /// Texts without a locale of their own follow the language of the app.
    private func inLanguage<T>(_ language: String, _ body: () throws -> T) rethrows -> T {
        let before = GoatL10n.activeLocale
        GoatL10n.setActiveLocale(Locale(identifier: language))
        defer { GoatL10n.setActiveLocale(before) }
        return try body()
    }

    private func code(_ path: String) throws -> String {
        try String(contentsOf: Self.root.appendingPathComponent("Sources/" + path), encoding: .utf8)
    }

    // MARK: - Library

    @MainActor
    func testTheMemoryPageReadsKorean() {
        XCTAssertEqual(korean("Sync on"), "동기화 켜짐")
        inLanguage("ko") {
            XCTAssertEqual(HostMemoryBrowserModel.fileCountLabel(1), "메모리 파일 1개")
            XCTAssertEqual(HostMemoryBrowserModel.fileCountLabel(12), "메모리 파일 12개")
            XCTAssertEqual(HostMemoryBrowserModel.conflictLabel(2), "충돌 2개")
            XCTAssertEqual(LibraryBotNotesFooterView.emptyTitle, "아직 노트가 없습니다")
            XCTAssertEqual(LibraryBotNotesFooterView.offlineCopy(), "GOAT Bot이(가) 오프라인인 동안에는 노트를 볼 수 없습니다.")
            XCTAssertEqual(HostMemoryLocalError.notFound.errorDescription, "메모리 파일을 찾을 수 없습니다.")
            XCTAssertEqual(LibraryTabModel.searchPlaceholder(for: .memory), "메모리 파일 필터")
        }
        XCTAssertEqual(HostMemoryBrowserModel.fileCountLabel(1), "1 memory file")
        XCTAssertEqual(LibraryBotNotesFooterView.emptyTitle, "No notes yet")
    }

    func testTheMemorySettingsFollowTheLanguageOfTheApp() {
        inLanguage("ko") {
            XCTAssertEqual(SettingsMemoryRouteViewModel.Tab.allCases.map(\.title), ["개요", "기록", "구성"])
            XCTAssertEqual(SettingsMemoryV2Helpers.retentionOptions.map(\.label), ["삭제하지 않음", "30일", "90일"])
            XCTAssertEqual(SettingsMemoryV2Helpers.formatDateLabel(nil), "없음")
        }
        inLanguage("de") { XCTAssertEqual(SettingsMemoryV2Helpers.retentionLabel(for: "30d"), "30 Tage") }
        XCTAssertEqual(SettingsMemoryV2Helpers.retentionLabel(for: "30d"), "30 days")
    }

    // MARK: - Account

    func testTheAccountPageReadsKorean() throws {
        XCTAssertEqual(korean("Account ID"), "계정 ID")
        XCTAssertEqual(korean("Revoke now"), "지금 해제")
        XCTAssertEqual(korean("Delete account"), "계정 삭제")
        XCTAssertEqual(korean("Account deleted"), "계정이 삭제되었습니다")
        XCTAssertEqual(korean("Sign in with Apple"), "Apple로 로그인")
        XCTAssertEqual(korean("Paired devices"), "연결된 기기")
        XCTAssertTrue(try code("Features/Settings/Account/SettingsAccountPage.swift").contains(#"Text(GoatL10n.sourceText("Account ID"))"#))
    }

    // MARK: - Threads

    func testRowAgesReadEveryLanguage() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        func ages(_ language: String) -> [String] {
            [30, 5 * 60, 3 * 3_600, 369 * 86_400].map {
                ThreadRelativeTime.label(since: now.addingTimeInterval(-$0), now: now, locale: Locale(identifier: language))
            }
        }
        XCTAssertEqual(ages("en"), ["<1m", "5m", "3h", "369d"])
        XCTAssertEqual(ages("ko"), ["1분 미만", "5분", "3시간", "369일"])
        XCTAssertEqual(ages("ja"), ["1分未満", "5分", "3時間", "369日"])
        XCTAssertEqual(ages("zh"), ["不到 1 分钟", "5 分钟", "3 小时", "369 天"])
        XCTAssertEqual(ages("de"), ["<1 Min.", "5 Min.", "3 Std.", "369 T."])
        XCTAssertEqual(ages("es"), ["<1 min", "5 min", "3 h", "369 d"])
        XCTAssertEqual(ages("fr"), ["<1 min", "5 min", "3 h", "369 j"])
        XCTAssertEqual(ages("pt-BR"), ["<1 min", "5 min", "3 h", "369 d"])
        XCTAssertEqual(ages("ru"), ["<1 мин", "5 мин", "3 ч", "369 д"])
        XCTAssertEqual(snoozeWakeLabel(until: now.addingTimeInterval(7_200), now: now, calendar: .current, locale: Self.ko), "2시간")
    }

    func testTheThreadsHeaderIsReadInTheLanguageOfTheApp() throws {
        XCTAssertEqual("GOAT, " + GoatL10n.string(.tabThreads, locale: Self.ko), "GOAT, 스레드")
        XCTAssertFalse(try code("Navigation/WorkspaceTabHeader.swift").contains(#""GOAT, Threads""#))
    }

    func testTheThreadToolbarReadsKorean() {
        XCTAssertEqual(korean("Files"), "파일")
        XCTAssertEqual(korean("Terminal"), "터미널")
        XCTAssertEqual(korean("New task"), "새 작업")
        XCTAssertEqual(korean("Git actions"), "Git 작업")
        inLanguage("ko") {
            XCTAssertEqual(ThreadHeaderLogic.terminalButtonLabel(liveCount: 0), "터미널 열기")
            XCTAssertEqual(ThreadHeaderLogic.terminalButtonLabel(liveCount: 2), "터미널 열기(2개 실행 중)")
        }
        XCTAssertEqual(ThreadHeaderLogic.boardMenuSubtitle(needsYou: 1, active: 2, locale: Self.ko), "1건 확인 필요 · 2개 활성")
        XCTAssertEqual(ThreadHeaderLogic.boardMenuSubtitle(needsYou: 2, active: 0, locale: Locale(identifier: "fr")), "2 vous attendent")
    }

    /// Found on an iPhone with Build 29: the composer of an open thread said "Ask anything".
    func testTheComposerOfAThreadReadsEveryLanguage() {
        func placeholder(_ language: String) -> String {
            inLanguage(language) { ComposerPlaceholder.resolve(pendingApprovalSupportsFeedback: nil) }
        }
        XCTAssertEqual(placeholder("ko"), "무엇이든 물어보세요")
        XCTAssertEqual(placeholder("en"), "Ask anything")
        XCTAssertEqual(Set(GoatSupportedLocale.allCases.map { placeholder($0.rawValue) }).count, 9)
        inLanguage("ko") {
            XCTAssertEqual(ComposerPlaceholder.resolve(pendingApprovalSupportsFeedback: true), "피드백과 함께 거절")
            XCTAssertEqual(ComposerPlaceholder.resolve(pendingApprovalSupportsFeedback: false), "메시지와 함께 거절")
            XCTAssertEqual(ComposerAttachmentMenuModel.persistenceSubtitle, "이 스레드에서 긴 작업을 계속 이어서 합니다. 시간과 토큰을 더 사용할 수 있습니다.")
        }
    }

    @MainActor
    func testAnEmptyThreadReadsKorean() {
        XCTAssertEqual(inLanguage("ko") { ThreadFeedPlaceholderView.empty.title }, "아직 대화가 없습니다")
        XCTAssertEqual(ThreadFeedPlaceholderView.empty.title, "No conversation yet")
    }

    // MARK: - Scheduled tasks and usage

    func testRoutineTimesReadKorean() {
        inLanguage("ko") {
            XCTAssertEqual(ScheduledTaskPresentation.interval(milliseconds: 3_600_000), "매시간")
            XCTAssertEqual(ScheduledTaskPresentation.interval(milliseconds: 5_400_000), "1시간 30분마다")
            XCTAssertEqual(ScheduledTaskPresentation.repeatLabel(weekdays: [1, 3]), "월, 수")
            XCTAssertEqual(ScheduledTaskPresentation.repeatLabel(weekdays: [1, 2, 3, 4, 5]), "평일")
        }
        XCTAssertEqual(ScheduledTaskPresentation.interval(milliseconds: 5_400_000), "Every 1 hour 30 minutes")
    }

    func testUsageReadsKorean() {
        inLanguage("ko") {
            XCTAssertEqual(UsageFormatting.percentLeftLabel(40), "40% 남음")
            XCTAssertEqual(UsageFormatting.quotaResetSuffix(delayMs: 90 * 60_000), "↻ 1시간 30분")
            XCTAssertEqual(UsageFormatting.quotaResetSuffix(delayMs: 30_000), "↻ 1분 미만")
        }
        let german = UsageResetCreditChoice.banked(count: 2, expiresIn: "3 Std.", locale: Locale(identifier: "de"))
        XCTAssertEqual(german.summary, "2 Reset-Guthaben vorhanden · nächstes läuft ab in 3 Std.")
        XCTAssertEqual(UsageResetCreditChoice.banked(count: 1, expiresIn: nil).summary, "1 reset credit banked")
    }

    /// Words that need another translation than the same English elsewhere.
    func testSameEnglishWithAnotherMeaningHasItsOwnText() {
        func text(_ key: String, _ language: String) -> String {
            GoatL10n.string(forKey: key, defaultValue: "", locale: Locale(identifier: language))
        }
        XCTAssertEqual(text("usage_cost_input", "fr"), "Entrée", "Not the answer a thread waits for")
        XCTAssertEqual(text("usage_limits_source", "de"), "Quelle", "Not source code")
        XCTAssertEqual(text("usage_heatmap_more", "ko"), "많음", "Not the More menu")
        XCTAssertEqual(text("account_relay_active", "ko"), "연결됨")
        XCTAssertEqual(text("account_deletion_step_pending", "ko"), "대기 중")
    }

    /// A stored constant would keep the language the app had when it was first read. Follows a constant over its lines.
    func testNoStoredConstantHoldsATranslation() throws {
        let files = try XCTUnwrap(FileManager.default.enumerator(at: Self.root.appendingPathComponent("Sources"), includingPropertiesForKeys: nil))
        for case let file as URL in files where file.pathExtension == "swift" {
            for constant in Self.storedConstants(in: try String(contentsOf: file, encoding: .utf8)) {
                XCTAssertFalse(constant.contains("sourceText("), "\(file.lastPathComponent): \(constant.prefix(160))")
            }
        }
        XCTAssertEqual(
            Self.storedConstants(in: "static let a = Alert(\n  b\n)\n  let c = 1\nstatic let d =\n  e\n"),
            ["static let a = Alert(\n  b\n)", "static let d =\n  e"]
        )
    }

    private static func storedConstants(in code: String) -> [String] {
        var found: [String] = [], current: [Substring] = [], depth = 0
        for line in code.split(separator: "\n", omittingEmptySubsequences: false) {
            if current.isEmpty {
                guard line.contains("static let ") || line.hasPrefix("let ") || line.hasPrefix("public let ") else { continue }
            }
            current.append(line)
            depth += line.reduce(0) { $0 + ("([{".contains($1) ? 1 : ")]}".contains($1) ? -1 : 0) }
            if depth <= 0, line.last(where: { !$0.isWhitespace }) != "=" { found.append(current.joined(separator: "\n")); current = []; depth = 0 }
        }
        return found
    }
}
