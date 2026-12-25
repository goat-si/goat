import XCTest
@testable import GoatMobileiOSCore

/// Build 34: the rules behind the connection strip and the captions of unsent messages.
@MainActor
final class Build34ReconnectUXTests: XCTestCase {
    private static let languages = ["en", "ko", "ja", "zh", "de", "es", "fr", "pt-BR", "ru"]
    private static let en = Locale(identifier: "en")
    private static let offline = GoatCoreError.environmentOffline(environmentID: "mac-studio")
    private let start = Date(timeIntervalSince1970: 1_798_000_000)

    private func copy(_ machine: String? = "Studio", _ language: String = "en") -> ThreadOpenCopy {
        ThreadOpenCopy(machine: machine, locale: Locale(identifier: language))
    }

    // MARK: - When a trouble shows

    private func shown(_ timeline: inout GoatBotChatLinkTimeline, after seconds: TimeInterval) -> GoatBotChatLinkState {
        _ = timeline.advance(to: start.addingTimeInterval(seconds))
        return timeline.shown
    }

    func testAShortInterruptionShowsNothing() {
        var timeline = GoatBotChatLinkTimeline()
        timeline.note(.init(isDown: true), at: start)
        XCTAssertEqual(shown(&timeline, after: 1.9), .quiet)
        timeline.note(.init(), at: start.addingTimeInterval(1.95))
        XCTAssertEqual(shown(&timeline, after: 30), .quiet)
    }

    func testALongOneGoesFromReconnectingToUnreachable() {
        var timeline = GoatBotChatLinkTimeline()
        timeline.note(.init(isDown: true), at: start)
        XCTAssertEqual(timeline.advance(to: start), start.addingTimeInterval(2))
        XCTAssertEqual(shown(&timeline, after: 2), .reconnecting)
        XCTAssertFalse(timeline.isProlonged)
        XCTAssertEqual(shown(&timeline, after: 6), .reconnecting)
        XCTAssertTrue(timeline.isProlonged, "the header names it too")
        XCTAssertEqual(shown(&timeline, after: 15), .unreachable)
    }

    func testThePhoneIsNamedBeforeTheComputer() {
        var timeline = GoatBotChatLinkTimeline()
        timeline.note(.init(isPhoneOffline: true, isDown: true, isUnreachable: true, isSlow: true), at: start)
        XCTAssertEqual(shown(&timeline, after: 20), .phoneOffline)
    }

    func testWhatShowsStaysAMomentAndGoes() {
        var timeline = GoatBotChatLinkTimeline()
        timeline.note(.init(isDown: true), at: start)
        XCTAssertEqual(shown(&timeline, after: 2), .reconnecting)
        timeline.note(.init(), at: start.addingTimeInterval(2.1))
        XCTAssertEqual(shown(&timeline, after: 2.2), .reconnecting, "no flash")
        XCTAssertEqual(shown(&timeline, after: 2.8), .quiet)
    }

    func testTheReturnToTheAppStartsQuietly() {
        var timeline = GoatBotChatLinkTimeline()
        timeline.note(.init(isDown: true), at: start)
        XCTAssertEqual(shown(&timeline, after: 60), .unreachable)
        timeline.noteWake(at: start.addingTimeInterval(60))
        XCTAssertEqual(shown(&timeline, after: 61), .quiet)
        XCTAssertEqual(shown(&timeline, after: 62), .reconnecting)
    }

    func testAskingShowsAtOnce() {
        var timeline = GoatBotChatLinkTimeline()
        timeline.isAsked = true
        XCTAssertEqual(shown(&timeline, after: 0), .reconnecting)
    }

    /// The time without a network says nothing about the computer.
    func testAPhoneThatIsBackStartsToReconnect() {
        var timeline = GoatBotChatLinkTimeline()
        timeline.note(.init(isPhoneOffline: true, isDown: true), at: start)
        XCTAssertEqual(shown(&timeline, after: 30), .phoneOffline)
        timeline.note(.init(isDown: true), at: start.addingTimeInterval(31))
        XCTAssertEqual(shown(&timeline, after: 32), .reconnecting)
        XCTAssertEqual(shown(&timeline, after: 46), .unreachable)
    }

    // MARK: - What the strip says

    private func presentation(
        _ content: GoatBotChatContentState, _ link: GoatBotChatLinkState, isAsked: Bool = false, isExplained: Bool = false
    ) -> GoatBotChatLinkPresentation {
        .init(content: content, link: link, isAsked: isAsked, hasMessages: true, isExplained: isExplained, copy: copy())
    }

    func testTheStripTellsThreeOutagesApart() {
        XCTAssertNil(presentation(.live, .quiet).strip)
        let phone = presentation(.saved, .phoneOffline).strip
        XCTAssertEqual([phone?.title, phone?.detail, phone?.action], ["This device is offline", "Saved messages are kept", "Try now"])
        let reconnecting = presentation(.live, .reconnecting).strip
        XCTAssertEqual([reconnecting?.title, reconnecting?.action], ["Reconnecting to Studio…", "Try now"])
        XCTAssertEqual(reconnecting?.showsProgress, true)
        XCTAssertNil(presentation(.live, .reconnecting, isAsked: true).strip?.action, "it tries already")
        let away = presentation(.live, .unreachable).strip
        XCTAssertEqual([away?.title, away?.detail, away?.action], ["Studio is asleep or unreachable", "Saved messages are kept", "Try now"])
        XCTAssertNil(presentation(.skeleton, .phoneOffline).strip, "there is nothing above it to keep")
        XCTAssertEqual(presentation(.skeleton, .slow).skeletonCaption, "Slow connection. Still loading.")
    }

    func testANoticeAboutAnotherComputerTakesThePlaceOfTheStrip() {
        XCTAssertNil(presentation(.live, .unreachable, isExplained: true).strip)
        XCTAssertNotNil(presentation(.live, .slow, isExplained: true).strip, "the computer that answers now is slow")
        XCTAssertNil(GoatBotChatLinkPresentation.subtitle(.unreachable, isExplained: true, copy: copy()))
        XCTAssertNotNil(presentation(.live, .phoneOffline, isExplained: true).strip, "that notice is not about the phone")
        func thread(_ link: ThreadLinkState, phone: Bool = false, away: Bool = false, explained: Bool = false) -> MobileLinkStatus? {
            ComposerConnectionNotice.status(
                link: link, isPhoneOffline: phone, isAway: away, isExplained: explained, savedAt: start, now: start.addingTimeInterval(300), copy: copy()
            )
        }
        XCTAssertNil(thread(.quiet))
        XCTAssertNil(thread(.offline, away: true, explained: true))
        XCTAssertNotNil(thread(.offline, phone: true, explained: true))
        XCTAssertNotNil(thread(.signInRequired, explained: true))
        XCTAssertEqual(thread(.offline)?.kind, .reconnecting)
        XCTAssertEqual(thread(.offline, away: true)?.title, "Studio is asleep or unreachable")
        XCTAssertEqual(thread(.offline, phone: true, away: true)?.title, "This device is offline")
        XCTAssertEqual(thread(.stale)?.detail, "Saved 5 min ago")
        XCTAssertNil(thread(.reconnecting)?.action)
    }

    func testAnnouncementsFollowTheStateAndNotTheTries() {
        var announcer = GoatBotLinkAnnouncer()
        func next(_ link: GoatBotChatLinkState, _ title: String?) -> String? { announcer.next(link, title: title, copy: copy()) }
        XCTAssertNil(next(.quiet, nil))
        XCTAssertEqual(next(.unreachable, "Away"), "Away")
        for _ in 0..<5 {
            XCTAssertNil(next(.reconnecting, "Again"))
            XCTAssertNil(next(.unreachable, "Away"))
        }
        XCTAssertEqual(next(.quiet, nil), "Connection restored")
        XCTAssertNil(next(.quiet, nil))
    }

    // MARK: - Asking again

    /// Counts what the hook and the service were asked, in order.
    private final class Order { var steps: [String] = [] }

    func testRetryReplacesTheConnectionBeforeItReadsTheChatAgain() async {
        let service = ScriptedGoatBotService()
        let model = await GoatBotFullTestHarness.loaded(service)
        model.recovery.delay = { _ in .seconds(600) }
        defer { model.cancelAllTasks() }
        await service.setError("loadChat", Self.offline)
        await model.loadChat(generation: model.generation)
        let before = await service.count("loadChat"), order = Order()
        model.onRequestTransportReconnect = {
            let reads = await service.count("loadChat")
            order.steps.append("connection after \(reads - before) reads")
            await service.setError("loadChat", nil)
        }
        await model.reconnectNow()
        let reads = await service.count("loadChat")
        XCTAssertEqual(order.steps, ["connection after 0 reads"])
        XCTAssertEqual(reads, before + 1)
        XCTAssertFalse(model.link.isAsked)
        XCTAssertFalse(model.link.isTrouble)
        XCTAssertNil(model.visibleBanner)
    }

    /// The strip takes the place of an outage's words only while there is an outage.
    func testAnErrorAfterAnOutageIsSaid() async {
        let service = ScriptedGoatBotService()
        let model = await GoatBotFullTestHarness.loaded(service)
        model.link.isPhoneOffline = { false }
        model.recovery.delay = { _ in .seconds(600) }
        defer { model.cancelAllTasks() }
        await service.setError("loadChat", Self.offline)
        await model.loadChat(generation: model.generation)
        XCTAssertNotNil(model.banner)
        XCTAssertNil(model.visibleBanner)
        await service.setError("loadChat", GoatBotServiceError.failed("The log is damaged."))
        await model.loadChat(generation: model.generation)
        XCTAssertEqual(model.visibleBanner, "The log is damaged.")
        XCTAssertFalse(model.link.isTrouble)
    }

    /// A chat of a computer that is away reads as gone. The computer's return must not bring those words up.
    func testTheWordsOfAnOutageStayHiddenWhenItEnds() async {
        let service = ScriptedGoatBotService()
        let model = await GoatBotFullTestHarness.loaded(service)
        model.link.isPhoneOffline = { false }
        model.recovery.delay = { _ in .seconds(600) }
        defer { model.cancelAllTasks() }
        var state = model.parity.live
        state.isHomeOffline = true
        model.applyParity(state)
        await service.setError("loadChat", GoatCoreError.rpcFailure(message: "This bot is no longer available on that computer."))
        for _ in 0...GoatBotChatRecovery.quietFailures { await model.loadChat(generation: model.generation) }
        XCTAssertNotNil(model.banner)
        XCTAssertNil(model.visibleBanner)
        state.isHomeOffline = false
        model.applyParity(state)
        model.syncLink()
        XCTAssertFalse(model.link.isTrouble)
        XCTAssertNil(model.visibleBanner)
        await model.loadChat(generation: model.generation)
        XCTAssertNotNil(model.visibleBanner, "the computer is there and still says so")
    }

    /// The home computer counts as offline while the phone still connects to it.
    func testAHomeComputerThatIsAwayReconnectsFirst() async {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        model.link.isPhoneOffline = { false }
        defer { model.cancelAllTasks() }
        var time = start
        model.link.now = { time }
        var away = model.parity.live
        away.isHomeOffline = true
        model.applyParity(away)
        model.syncLink()
        time = start.addingTimeInterval(3)
        model.link.advance()
        XCTAssertEqual(model.link.shown, .reconnecting)
        time = start.addingTimeInterval(16)
        model.link.advance()
        XCTAssertEqual(model.link.shown, .unreachable)
    }

    func testLeavingTheChatEndsTheAttempt() async {
        let service = ScriptedGoatBotService()
        let model = await GoatBotFullTestHarness.loaded(service)
        model.recovery.delay = { _ in .seconds(600) }
        await service.setError("loadChat", Self.offline)
        await model.loadChat(generation: model.generation)
        let before = await service.count("loadChat")
        let (asked, ask) = AsyncStream<Void>.makeStream(), (allowed, allow) = AsyncStream<Void>.makeStream()
        model.onRequestTransportReconnect = {
            ask.finish()
            for await _ in allowed {}
        }
        model.reconnect()
        for await _ in asked {}
        XCTAssertTrue(model.link.isAsked)
        let attempt = model.reconnectTask
        model.cancelReconnect()
        model.cancelAllTasks()
        XCTAssertFalse(model.link.isAsked)
        allow.finish()
        await attempt?.value
        let after = await service.count("loadChat")
        XCTAssertEqual(after, before, "the chat is not read off screen")
    }

    /// A new chat or the return to the app ends what was said without a word.
    func testAnotherChatStartsItsOwnWords() async {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        defer { model.cancelAllTasks() }
        let before = model.link.epoch
        model.link.noteWake()
        XCTAssertEqual(model.link.epoch, before + 1)
        model.selectChat("chat-release")
        XCTAssertEqual(model.link.epoch, before + 2)
    }

    func testAHealthyConnectionIsNotReplaced() async {
        let service = ScriptedGoatBotService()
        let model = await GoatBotFullTestHarness.loaded(service)
        model.link.isPhoneOffline = { false }
        defer { model.cancelAllTasks() }
        let order = Order(), before = await service.count("loadChat")
        model.onRequestTransportReconnect = { order.steps.append("connection") }
        model.reconnect()
        await service.arrived("loadChat", times: before + 1)
        XCTAssertEqual(order.steps, [])
    }

    func testTheTransportsOwnSignalDrivesTheState() async {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        model.link.isPhoneOffline = { false }
        defer { model.cancelAllTasks() }
        var time = start
        model.link.now = { time }
        var signal = BotLinkHealthSignal()
        model.linkHealthProvider = { signal }
        func after(_ seconds: TimeInterval) -> GoatBotChatLinkState {
            model.syncLink()
            time = time.addingTimeInterval(seconds)
            model.link.advance()
            return model.link.shown
        }
        XCTAssertEqual(after(10), .quiet)
        signal.showsSlowNotice = true
        XCTAssertEqual(after(2), .slow)
        signal = .init(path: .reconnecting)
        XCTAssertEqual(after(2), .reconnecting)
        signal.isMachineUnreachable = true
        XCTAssertEqual(after(2), .unreachable)
        signal.isPhoneOffline = true
        XCTAssertEqual(after(2), .phoneOffline)
        signal = .init()
        XCTAssertEqual(after(2), .quiet)
        model.isDemo = true
        signal = .init(path: .reconnecting)
        XCTAssertEqual(after(10), .quiet, "a demo has no computer")
    }

    func testAHookThatNeverReturnsDoesNotHoldTheChat() async {
        let stuck = Task { while !Task.isCancelled { await Task.yield() } }
        await GoatBotChatRecovery.wait(for: stuck, atMost: .milliseconds(20))
        XCTAssertFalse(stuck.isCancelled, "the connection goes on by itself")
        stuck.cancel()
    }

    // MARK: - Unsent messages

    private func state(_ facts: MobileOutboxFacts, isQuiet: Bool = false) -> MobileOutboxStatusPresentation.State {
        MobileOutboxStatusPresentation(facts, isQuiet: isQuiet, locale: Self.en).state
    }

    /// The computer can have a message whose answer was lost, and Edit sends it under a new name.
    func testAMessageThatLostItsConnectionIsNotCalledFailed() async {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        defer { model.cancelAllTasks() }
        func standing(_ error: any Error) -> MobileOutboxFacts.Standing? {
            let (rejection, reason) = GoatBotFullViewModel.classifySendFailure(error)
            return model.outboxFacts(for: GoatBotChatRow(
                id: "local-1", kind: .user, text: "Ship it", createdAt: start, delivery: .failed(rejection: rejection, reason: reason)
            ))?.standing
        }
        XCTAssertEqual(standing(Self.offline), .unconfirmed)
        XCTAssertEqual(standing(GoatCoreError.rpcFailure(message: "Host request timed out after 15000ms.")), .unconfirmed)
        XCTAssertEqual(standing(GoatBotServiceError.failed("The provider refused it.")), .failed)
    }

    func testCaptionsTellWhatAMessageWaitsFor() {
        XCTAssertEqual(state(.init(standing: .waiting), isQuiet: true), .quiet)
        XCTAssertEqual(state(.init(standing: .inFlight), isQuiet: true), .quiet)
        XCTAssertEqual(state(.init(standing: .failed), isQuiet: true), .failed, "a failure is said at once")
        XCTAssertEqual(state(.init(standing: .waiting)), .queued)
        XCTAssertEqual(state(.init(standing: .waiting, isMachineOffline: true)), .waitingForMachine)
        XCTAssertEqual(state(.init(standing: .waiting, isMachineOffline: true, isBehindEarlier: true)), .waitingForEarlier)
        XCTAssertEqual(state(.init(standing: .waiting, isOnPhone: false, isMachineOffline: true)), .queued, "the host has it already")
        XCTAssertEqual(state(.init(standing: .unconfirmed)), .unconfirmed)
    }

    func testOnlyAWaitingMessageIsDimmed() {
        func opacity(_ standing: MobileOutboxFacts.Standing, isQuiet: Bool = false) -> Double {
            MobileOutboxStatusPresentation(.init(standing: standing), isQuiet: isQuiet, locale: Self.en).opacity
        }
        XCTAssertEqual(opacity(.waiting), 0.62)
        XCTAssertEqual(opacity(.waiting, isQuiet: true), 1)
        XCTAssertEqual(opacity(.failed), 1)
        XCTAssertEqual(opacity(.unconfirmed), 1)
    }

    func testTheQuietWindowIsNeverLongerThanItIs() {
        XCTAssertEqual(MobileOutboxStatusPresentation.quietTimeLeft(since: start, now: start), 1.2, accuracy: 0.001)
        XCTAssertEqual(MobileOutboxStatusPresentation.quietTimeLeft(since: start, now: start.addingTimeInterval(1)), 0.2, accuracy: 0.001)
        XCTAssertEqual(MobileOutboxStatusPresentation.quietTimeLeft(since: start, now: start.addingTimeInterval(9)), 0)
        XCTAssertEqual(MobileOutboxStatusPresentation.quietTimeLeft(since: start.addingTimeInterval(3_600), now: start), 1.2, accuracy: 0.001)
    }

    private func entry(_ id: String, _ status: OutboxEntryStatus = .queued, _ reason: OutboxMessageWaitReason? = nil) -> OutboxMessageEntry {
        OutboxMessageEntry(id: id, threadID: "t", text: id, waitReason: reason, status: status)
    }

    /// A thread's outbox is strictly in order, so whatever stands behind a stuck message waits for it.
    func testInAThreadAStuckMessageHoldsTheOnesBehindIt() {
        let failed = ThreadOutboxLine(entries: [entry("outbox-1"), entry("outbox-2", .failed("no")), entry("outbox-3"), entry("host-4")])
        XCTAssertEqual(failed.behindEarlier, ["outbox-3"])
        XCTAssertEqual(ThreadOutboxLine(entries: [entry("outbox-1", .queued, .deliveryUncertain), entry("outbox-2")]).behindEarlier, ["outbox-2"])
        XCTAssertEqual(ThreadOutboxLine(entries: [entry("outbox-1", .sending), entry("outbox-2")]).behindEarlier, [])
        XCTAssertEqual(entry("outbox-1", .failed("x"), .deliveryUncertain).standing, .unconfirmed, "nobody knows whether it arrived")
    }

    /// A bot's outbox skips a failed message, so the next one must not claim to wait for it.
    func testInABotChatAFailedMessageHoldsNothing() async {
        let service = ScriptedGoatBotService()
        let model = await GoatBotFullTestHarness.loaded(service)
        defer { model.cancelAllTasks() }
        model.link.isPhoneOffline = { false }
        await service.setError("send", GoatBotServiceError.failed("The provider refused it."))
        model.enqueueMessage("one", attachments: [])
        await service.arrived("send")
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        func rows() -> [GoatBotChatRow] { model.rows.filter { $0.id.hasPrefix("local-") } }
        func standing(_ index: Int) -> MobileOutboxFacts? { rows().indices.contains(index) ? model.outboxFacts(for: rows()[index]) : nil }
        while standing(0)?.standing != .failed, ContinuousClock.now < deadline { await Task.yield() }
        XCTAssertEqual(standing(0)?.standing, .failed)

        await service.setError("send", nil)
        await service.hold("send")
        model.enqueueMessage("two", attachments: [])
        await service.arrived("send", times: 2)
        while standing(1)?.standing != .inFlight, ContinuousClock.now < deadline { await Task.yield() }
        XCTAssertEqual(standing(1)?.standing, .inFlight, "it did not wait for the failed one")
        model.enqueueMessage("three", attachments: [])
        XCTAssertEqual(standing(2)?.standing, .waiting)
        XCTAssertEqual(standing(2)?.isBehindEarlier, true, "one message goes at a time")
        await service.release("send")
    }

    func testOnlyAMessageTheChatHasNotSeenBringsItToTheEnd() {
        func row(_ id: String, _ kind: GoatBotChatRowKind = .user) -> GoatBotChatRow { .init(id: id, kind: kind, text: id, createdAt: start) }
        let seen = GoatBotSeenSends()
        XCTAssertTrue(seen.takeNew([row("a", .bot), row("local-1")]))
        XCTAssertFalse(seen.takeNew([row("local-1"), row("b", .bot)]))
        XCTAssertFalse(seen.takeNew([row("b", .bot), row("local-1")]), "it was sent before")
        XCTAssertTrue(seen.takeNew([row("b", .bot), row("local-1"), row("local-2")]))
    }

    // MARK: - Languages

    func testEveryLineIsInEveryLanguageAndNamesTheComputer() {
        func words(_ language: String) -> [String] {
            let open = copy("Studio", language), outbox = MobileOutboxCopy(locale: Locale(identifier: language))
            return [
                open.phoneOffline, open.unreachable, open.savedKept, open.tryNow, open.tryNowLabel, open.reconnectingToMachine,
                outbox.sendsWhenBack("Studio"), outbox.sendsWhenBack(" "), outbox.waitingForEarlier, outbox.queued, outbox.notDelivered,
                outbox.notConfirmed, outbox.reviewBeforeResending,
                open.announceReconnected,
            ]
        }
        let english = words("en")
        XCTAssertEqual(english[7], "Will send when back online")
        for language in Self.languages {
            XCTAssertTrue(words(language)[6].contains("Studio"), language)
            XCTAssertTrue(words(language)[1].contains("Studio"), language)
            XCTAssertFalse(copy(nil, language).unreachable.isEmpty)
            guard language != "en" else { continue }
            for (index, word) in words(language).enumerated() { XCTAssertNotEqual(word, english[index], "\(language)") }
        }
        XCTAssertEqual(copy("Studio", "ko").offline, "오프라인")
    }
}
