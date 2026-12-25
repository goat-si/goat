import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The delays, titles, words and announcements of a thread that is opening.
@MainActor
final class Build25SlowNetPresentationTests: XCTestCase {
    private let start = Date(timeIntervalSince1970: 1_800_000_000)
    private static let en = Locale(identifier: "en"), ko = Locale(identifier: "ko")

    private func at(_ seconds: TimeInterval) -> Date { start.addingTimeInterval(seconds) }

    // MARK: Delays

    func testASlowRequestNamesItselfInSteps() {
        var timeline = ThreadLinkTimeline()
        timeline.requests[UUID()] = .init(startedAt: start, announcesSync: true)
        XCTAssertEqual(timeline.advance(to: at(0)), at(0.8))
        XCTAssertEqual(timeline.shown, .quiet)
        XCTAssertEqual(timeline.advance(to: at(0.8)), at(4))
        XCTAssertEqual(timeline.shown, .syncing)
        // A long wait alone does not make the connection slow. The link says so, and is asked each second.
        XCTAssertEqual(timeline.advance(to: at(4)), at(5))
        XCTAssertEqual(timeline.shown, .syncing)
        timeline.isLinkSlow = true
        _ = timeline.advance(to: at(5))
        XCTAssertEqual(timeline.shown, .slow)
    }

    func testALabelStaysAtLeastSixHundredMilliseconds() {
        var timeline = ThreadLinkTimeline()
        let request = UUID()
        timeline.requests[request] = .init(startedAt: start, announcesSync: true)
        _ = timeline.advance(to: at(0.8))
        timeline.requests[request] = nil
        XCTAssertEqual(timeline.advance(to: at(0.9)), at(1.4))
        XCTAssertEqual(timeline.shown, .syncing)
        XCTAssertNil(timeline.advance(to: at(1.4)))
        XCTAssertEqual(timeline.shown, .quiet)
    }

    func testARefreshAfterALiveEventSaysNothingAndIsStillNoticed() {
        var timeline = ThreadLinkTimeline()
        timeline.isLinkSlow = true
        timeline.requests[UUID()] = .init(startedAt: start, announcesSync: false)
        _ = timeline.advance(to: at(2))
        XCTAssertFalse(timeline.waitsLong(at: at(2)))
        _ = timeline.advance(to: at(4))
        XCTAssertEqual(timeline.shown, .quiet)
        XCTAssertTrue(timeline.waitsLong(at: at(4)), "A dead socket under it is looked for")
    }

    func testANetworkThatComesAndGoesShowsNothing() {
        var timeline = ThreadLinkTimeline()
        for toggle in 0..<20 {
            timeline.socketDownSince = toggle.isMultiple(of: 2) ? at(Double(toggle) * 2) : nil
            timeline.failure = toggle.isMultiple(of: 2) ? .offline : nil
            _ = timeline.advance(to: at(Double(toggle) * 2))
            _ = timeline.advance(to: at(Double(toggle) * 2 + 1.9))
            XCTAssertEqual(timeline.shown, .quiet)
        }
        timeline.socketDownSince = at(40)
        XCTAssertEqual(timeline.advance(to: at(40)), at(45))
        _ = timeline.advance(to: at(45))
        XCTAssertEqual(timeline.shown, .offline)
    }

    func testATimeoutIsStaleAndNeverOffline() {
        var timeline = ThreadLinkTimeline()
        timeline.failure = .slow
        _ = timeline.advance(to: at(60))
        XCTAssertEqual(timeline.shown, .stale)
    }

    // MARK: Title

    private func title(
        _ detailTitle: String? = nil, project: String = "", machine: String = "", seed: ThreadTitleSeed? = nil, prompt: String? = nil,
        locale: Locale = en
    ) -> String {
        let detail = detailTitle.map { title in
            ThreadDetailSnapshot(
                summary: ThreadSummary(
                    id: "env-1::thr-1", title: title, projectName: project, machineName: machine, previewText: "", runState: .idle,
                    unreadCount: 0, isPinned: false, isArchived: false, machineID: "env-1", projectID: "", updatedAt: start
                ),
                messages: [], activeModelLabel: "", composerConfig: ComposerConfiguration(), availableModels: [], autocompleteItems: [],
                outboxEntries: [], isStreamingActive: false, isMachineOffline: false
            )
        }
        return ThreadOpenPresentation.title(
            chrome: ThreadChromeSnapshot(threadID: "env-1::thr-1"), detail: detail, seed: seed, threadID: "env-1::thr-1",
            firstPrompt: prompt.map { ThreadUnsentTitle.Prompt(text: $0) }, locale: locale
        )
    }

    func testTheTitleFallsBackStepByStepAndIsNeverThread() {
        let seed = ThreadTitleSeed(title: "Fix login", projectName: "goat", machineName: "Studio")
        XCTAssertEqual(title(seed: seed), "Fix login", "Known before anything loads")
        XCTAssertEqual(title("Older title", seed: seed), "Fix login", "The list has the newest title")
        XCTAssertEqual(title("Own title"), "Own title")
        XCTAssertEqual(title("thr-1", project: "goat", prompt: "Fix the login"), "Fix the login", "An id is not a title")
        XCTAssertEqual(title("env-1::thr-1", project: "goat", machine: "Studio"), "goat")
        XCTAssertEqual(title("", machine: "Studio"), "Studio")
        XCTAssertEqual(title(seed: ThreadTitleSeed(machineName: "Studio")), "Studio")
        XCTAssertEqual(title(), "Untitled thread")
        XCTAssertEqual(title(locale: Self.ko), "제목 없는 스레드")
        for locale in GoatSupportedLocale.allCases {
            XCTAssertNotEqual(title(locale: Locale(identifier: locale.rawValue)), "Thread")
        }
    }

    func testTheWorkspaceGivesAThreadItsTitleBeforeItLoads() async throws {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), deferHotShellHydration: false)
        let snapshot = try await PreviewGoatCoreClient().loadWorkspaceSnapshot()
        let ref = try XCTUnwrap(snapshot.threads.first { !$0.title.isEmpty })
        let vm = workspace.detailViewModel(for: ref.id, machineID: ref.machineID)
        XCTAssertNil(vm.titleSeed?.title)
        await workspace.refresh()
        XCTAssertEqual(vm.titleSeed?.title, ref.title, "A title that arrives after the screen opened shows too")
        XCTAssertEqual(vm.titleSeed?.machineName, ref.machineName)
    }

    // MARK: Words

    private func shown(_ content: ThreadContentState, _ link: ThreadLinkState, _ locale: Locale, savedAgo: TimeInterval? = 300) -> ThreadOpenPresentation {
        ThreadOpenPresentation(
            content: content, link: link, machine: "Studio", savedAt: savedAgo.map { start.addingTimeInterval(-$0) }, now: start, locale: locale
        )
    }

    func testEveryStateReadsAsSpecified() {
        let expected: [(ThreadContentState, ThreadLinkState, String?, String?, String?, String?)] = [
            (.cached, .quiet, nil, nil, nil, nil),
            (.cached, .syncing, "Syncing messages…", nil, "메시지 동기화 중…", nil),
            (.cached, .slow, "Slow connection", "Slow connection · Showing saved messages", "연결 느림", "연결 느림 · 저장된 메시지 표시 중"),
            (.cached, .stale, nil, "Couldn't update · Saved 5 min ago", nil, "업데이트 실패 · 5분 전 저장"),
            (.cached, .offline, "Studio · Offline", "Studio is offline · Saved 5 min ago", "Studio · 오프라인", "Studio 오프라인 · 5분 전 저장"),
            // Messages the machine confirmed are not called saved ones.
            (.live, .stale, nil, "Couldn't update", nil, "업데이트 실패"),
            (.live, .offline, "Studio · Offline", "Studio is offline", "Studio · 오프라인", "Studio 오프라인"),
            (.cached, .reconnecting, "Reconnecting…", "Reconnecting to Studio…", "다시 연결 중…", "Studio에 다시 연결 중…"),
            (.cached, .signInRequired, nil, "Sign in to Studio again.", nil, "Studio에 다시 로그인하세요."),
            (.skeleton, .quiet, "Loading messages…", nil, "메시지 불러오는 중…", nil),
            (.skeleton, .slow, "Slow connection", nil, "연결 느림", nil),
        ]
        for (content, link, subtitle, row, koSubtitle, koRow) in expected {
            let english = shown(content, link, Self.en), korean = shown(content, link, Self.ko)
            XCTAssertEqual(english.subtitle, subtitle, "\(content) \(link)")
            XCTAssertEqual(english.row?.text, row, "\(content) \(link)")
            XCTAssertEqual(korean.subtitle, koSubtitle, "\(content) \(link)")
            XCTAssertEqual(korean.row?.text, koRow, "\(content) \(link)")
            // Build 33: the row of a slow connection can be retried too. Without messages there is no row.
            XCTAssertEqual(english.row?.showsRetry ?? false, row != nil && (link == .stale || link == .slow))
        }
        XCTAssertEqual(shown(.skeleton, .slow, Self.en).body, .skeleton(caption: "Slow connection. Still loading."))
        XCTAssertEqual(shown(.skeleton, .slow, Self.ko).body, .skeleton(caption: "연결이 느립니다. 계속 불러오는 중입니다."))
        XCTAssertEqual(shown(.cached, .stale, Self.en, savedAgo: nil).row?.text, "Couldn't update · Showing saved messages", "No made-up age")
    }

    func testAConnectionChangeNeverTakesTheMessagesAway() {
        for link in [ThreadLinkState.quiet, .syncing, .slow, .stale, .offline, .reconnecting, .signInRequired] {
            XCTAssertEqual(shown(.cached, link, Self.en).body, .messages)
            XCTAssertEqual(shown(.live, link, Self.en).body, .messages)
        }
    }

    func testFailuresReadAsSpecified() {
        let expected: [(ThreadOpenFailure.Kind, String, String)] = [
            (.slow, "The connection is slow or Studio didn't answer.", "연결이 느리거나 Studio에서 응답이 없습니다."),
            (.offline, "No saved messages on this device. They load when Studio is back online.", "이 기기에 저장된 메시지가 없습니다. Studio에 다시 연결되면 불러옵니다."),
            (.unreachable, "No saved messages on this device. They load when Studio is back online.", "이 기기에 저장된 메시지가 없습니다. Studio에 다시 연결되면 불러옵니다."),
            (.signInRequired, "Sign in to Studio again.", "Studio에 다시 로그인하세요."),
            (.deleted, "This thread was deleted or is no longer available.", "이 스레드가 삭제되었거나 더 이상 사용할 수 없습니다."),
            (.hostError, "Studio returned an error.", "Studio에서 오류가 발생했습니다."),
        ]
        for (kind, english, korean) in expected {
            for (locale, message) in [(Self.en, english), (Self.ko, korean)] {
                guard case .failure(let failure) = shown(.coldFailure(.init(kind: kind, details: "raw")), .quiet, locale).body else {
                    XCTFail("\(kind) shows no failure"); continue
                }
                XCTAssertEqual(failure.message, message)
                XCTAssertEqual(failure.needsSignIn, kind == .signInRequired)
            }
        }
        XCTAssertEqual(ThreadOpenCopy(machine: nil, locale: Self.en).failureMessage(.hostError), "The computer returned an error.")
        XCTAssertEqual(ThreadOpenCopy(machine: " ", locale: Self.ko).failureMessage(.slow), "연결이 느리거나 컴퓨터에서 응답이 없습니다.")
    }

    func testErrorsMapToWhatTheyMean() {
        let cases: [(any Error, ThreadOpenFailure.Kind)] = [
            (ThreadOpenError.timedOut(seconds: 30), .slow),
            (GoatCoreError.rpcFailure(message: "Host request timed out after 15000ms."), .slow),
            (GoatCoreError.environmentOffline(environmentID: "env-1"), .offline),
            (LiveStructuredRPCError(reason: "remote_unreachable", message: "Studio is offline"), .unreachable),
            (LiveStructuredRPCError(reason: "store_error", message: "thread thr-1 does not exist"), .deleted),
            (LiveStructuredRPCError(reason: "store_error", message: "disk I/O error"), .hostError),
            (GoatCoreError.authExpired(environmentID: "env-1"), .signInRequired),
        ]
        for (error, kind) in cases { XCTAssertEqual(ThreadOpenFailure(error).kind, kind, "\(error)") }
    }

    func testNineLanguagesEachHaveTheirOwnWords() {
        let locales = GoatSupportedLocale.allCases.map { Locale(identifier: $0.rawValue) }
        let texts: [(String, (ThreadOpenCopy) -> String)] = [
            ("loading", \.loading), ("syncing", \.syncing), ("slow", \.slow), ("slowSkeleton", \.slowSkeleton), ("showingSaved", \.showingSaved),
            ("couldNotUpdate", \.couldNotUpdate), ("isOffline", \.isOffline), ("reconnecting", \.reconnectingToMachine),
            ("checking", \.checkingRequest), ("title", \.failureTitle), ("copy", \.copyDetails), ("retry", \.retryLabel),
            ("untitled", \.untitled), ("updated", \.announceUpdated), ("failure", { $0.failureMessage(.slow) }),
            ("minutes", { $0.age(from: Date(timeIntervalSince1970: 0), to: Date(timeIntervalSince1970: 300)) }),
        ]
        for (name, text) in texts {
            let words = locales.map { text(ThreadOpenCopy(machine: "Studio", locale: $0)) }
            XCTAssertFalse(words.contains { $0.isEmpty }, name)
            XCTAssertGreaterThanOrEqual(Set(words).count, name == "minutes" ? 7 : 9, "\(name): \(words)")
        }
    }

    // MARK: VoiceOver

    func testEachChangeIsSpokenOnce() {
        var announcer = ThreadOpenAnnouncer()
        let copy = ThreadOpenCopy(machine: "Studio", locale: Self.en)
        func next(_ content: ThreadContentState, _ link: ThreadLinkState) -> String? { announcer.next(content: content, link: link, copy: copy) }
        XCTAssertEqual(next(.skeleton, .quiet), "Loading messages")
        XCTAssertNil(next(.skeleton, .quiet))
        XCTAssertNil(next(.live, .quiet), "Nothing went wrong, so nothing recovered")
        XCTAssertNil(next(.live, .syncing))
        XCTAssertEqual(next(.live, .slow), "Slow connection")
        XCTAssertEqual(next(.live, .stale), "Couldn't update", "The machine confirmed what is shown")
        XCTAssertNil(next(.live, .stale))
        var saved = ThreadOpenAnnouncer()
        XCTAssertEqual(saved.next(content: .cached, link: .stale, copy: copy), "Couldn't update. Showing saved messages")
        XCTAssertEqual(next(.live, .quiet), "Messages updated")
        XCTAssertEqual(next(.live, .offline), "Studio is offline")
        let korean = ThreadOpenCopy(machine: "Studio", locale: Self.ko)
        XCTAssertEqual(
            [korean.announceLoading, korean.announceSlow, korean.announceStale, korean.announceOffline, korean.announceUpdated, korean.retryLabel],
            ["메시지 불러오는 중", "연결이 느립니다", "업데이트하지 못했습니다. 저장된 메시지를 표시합니다", "Studio: 오프라인", "메시지를 업데이트했습니다", "메시지 다시 불러오기"]
        )
    }
}
