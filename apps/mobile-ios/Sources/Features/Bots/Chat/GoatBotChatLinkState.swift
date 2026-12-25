import Foundation
import Observation

/// What the transport says about the connection to a bot's computer.
public struct BotLinkHealthSignal: Sendable, Equatable {
    public enum Path: Sendable, Equatable { case up, reconnecting }

    public var path: Path
    /// The transport's own slow notice.
    public var showsSlowNotice: Bool
    /// The transport reached the network and the computer still does not answer, such as one that sleeps behind a hub.
    public var isMachineUnreachable: Bool
    /// Nil leaves the question to the phone's network monitor.
    public var isPhoneOffline: Bool?

    public init(path: Path = .up, showsSlowNotice: Bool = false, isMachineUnreachable: Bool = false, isPhoneOffline: Bool? = nil) {
        self.path = path
        self.showsSlowNotice = showsSlowNotice
        self.isMachineUnreachable = isMachineUnreachable
        self.isPhoneOffline = isPhoneOffline
    }
}

/// What a bot chat holds. A change of the connection never takes messages off the screen.
enum GoatBotChatContentState: Equatable, Sendable {
    case skeleton
    /// The phone's own copy. The computer has not answered yet.
    case saved
    case live
    case coldFailure(ThreadOpenFailure)
}

/// How the connection does, once it is worth a word.
enum GoatBotChatLinkState: Equatable, Sendable {
    case quiet
    case slow
    case reconnecting
    case phoneOffline
    case unreachable
}

struct GoatBotChatLinkFacts: Equatable, Sendable {
    var isPhoneOffline = false
    /// The connection is gone and comes back by itself.
    var isDown = false
    /// The computer itself is known to be away.
    var isUnreachable = false
    var isSlow = false

    var isTrouble: Bool { isPhoneOffline || isDown || isUnreachable || isSlow }
}

/// Turns the facts into the state on screen. A short interruption shows nothing, and what shows stays a moment, so a connection
/// that comes and goes does not flash.
struct GoatBotChatLinkTimeline: Equatable {
    static let quietDelay: TimeInterval = 2
    static let prolongedDelay: TimeInterval = 6
    static let minimumDisplay: TimeInterval = 0.8
    /// Dates are not exact to the last digit, so a moment counts as reached a little early.
    private static let tolerance: TimeInterval = 0.001

    private(set) var facts = GoatBotChatLinkFacts()
    private(set) var troubleSince: Date?
    /// Since when the phone has a network and still no connection. A phone without one cannot tell how long the computer is away.
    private(set) var downSince: Date?
    /// The person asked to connect again.
    var isAsked = false
    private(set) var shown: GoatBotChatLinkState = .quiet
    private(set) var shownAt: Date?
    private(set) var isProlonged = false

    mutating func note(_ next: GoatBotChatLinkFacts, at now: Date) {
        facts = next
        troubleSince = next.isTrouble ? troubleSince ?? now : nil
        downSince = next.isDown && !next.isPhoneOffline ? downSince ?? now : nil
    }

    /// The app came back. Its connections were closed with it, so the quiet time starts again.
    mutating func noteWake(at now: Date) {
        if troubleSince != nil { troubleSince = now }
        if downSince != nil { downSince = now }
        shown = .quiet
        shownAt = nil
    }

    func target(at now: Date) -> GoatBotChatLinkState {
        if isAsked { return .reconnecting }
        guard passed(Self.quietDelay, since: troubleSince, at: now) else { return .quiet }
        if facts.isPhoneOffline { return .phoneOffline }
        if facts.isUnreachable { return .unreachable }
        if facts.isDown { return passed(MobileLinkRules.unreachableAfter, since: downSince, at: now) ? .unreachable : .reconnecting }
        return .slow
    }

    private func passed(_ delay: TimeInterval, since start: Date?, at now: Date) -> Bool {
        start.map { now.timeIntervalSince($0) >= delay - Self.tolerance } ?? false
    }

    /// Moves to `now` and returns when to look again, or nil when only a new fact can change the state.
    mutating func advance(to now: Date) -> Date? {
        let next = target(at: now)
        if next != shown {
            if shown != .quiet, !isAsked, let shownAt, now.timeIntervalSince(shownAt) < Self.minimumDisplay - Self.tolerance {
                return shownAt.addingTimeInterval(Self.minimumDisplay)
            }
            shown = next
            shownAt = now
        }
        isProlonged = shown != .quiet && passed(Self.prolongedDelay, since: troubleSince, at: now)
        return [
            troubleSince?.addingTimeInterval(Self.quietDelay), troubleSince?.addingTimeInterval(Self.prolongedDelay),
            downSince?.addingTimeInterval(MobileLinkRules.unreachableAfter),
        ].compactMap { $0 }.filter { $0 > now }.min()
    }
}

/// The connection of the open bot chat, as its screen names it.
@Observable
@MainActor
final class GoatBotChatLink {
    private(set) var shown: GoatBotChatLinkState = .quiet
    /// The trouble lasts, so the header names it too.
    private(set) var isProlonged = false
    /// The words of a lost connection. The strip says the same, so the banner with them does not show.
    private(set) var outageBanner: String?
    private(set) var coldFailure: ThreadOpenFailure?
    private(set) var isAsked = false
    /// Something is wrong, also before the screen says so. Asking the same connection again would not help then.
    private(set) var isTrouble = false
    /// Another chat, or the return to the app. What was said before is over without a word.
    private(set) var epoch = 0

    @ObservationIgnored var now: @MainActor () -> Date = { Date() }
    @ObservationIgnored var isPhoneOffline: @MainActor () -> Bool = { PairingNetworkMonitor.shared.isOffline() }
    /// Why the last load or the live stream ended, until the chat loads again.
    @ObservationIgnored private(set) var failure: ThreadOpenFailure.Kind?
    @ObservationIgnored private var timeline = GoatBotChatLinkTimeline()
    @ObservationIgnored private var wake: Task<Void, Never>?
    @ObservationIgnored private var attempt = 0

    func note(_ facts: GoatBotChatLinkFacts) {
        guard facts != timeline.facts else { return }
        timeline.note(facts, at: now())
        if isTrouble != facts.isTrouble { isTrouble = facts.isTrouble }
        advance()
    }

    func noteFailure(_ failure: ThreadOpenFailure, isCold: Bool) {
        self.failure = failure.kind
        if isCold { coldFailure = failure }
    }

    func noteOutageBanner(_ words: String?) {
        if outageBanner != words { outageBanner = words }
    }

    func noteLoaded() {
        failure = nil
        noteOutageBanner(nil)
        if coldFailure != nil { coldFailure = nil }
    }

    func noteWake() {
        timeline.noteWake(at: now())
        epoch += 1
        advance()
    }

    /// Returns what ends this attempt.
    func beginAsking() -> Int {
        attempt += 1
        setAsked(true)
        return attempt
    }

    /// An attempt that was replaced ends without a trace.
    func endAsking(_ ended: Int) {
        if ended == attempt { setAsked(false) }
    }

    func stopAsking() {
        attempt += 1
        setAsked(false)
    }

    private func setAsked(_ asked: Bool) {
        guard isAsked != asked else { return }
        isAsked = asked
        timeline.isAsked = asked
        advance()
    }

    func reset() {
        noteLoaded()
        attempt += 1
        isAsked = false
        isTrouble = false
        epoch += 1
        timeline = GoatBotChatLinkTimeline()
        advance()
    }

    func advance() {
        wake?.cancel()
        wake = nil
        let next = timeline.advance(to: now())
        if shown != timeline.shown { shown = timeline.shown }
        if isProlonged != timeline.isProlonged { isProlonged = timeline.isProlonged }
        guard let next else { return }
        let delay = max(0, next.timeIntervalSince(now())) + 0.01
        wake = Task { [weak self] in
            try? await Task.sleep(for: .seconds(delay))
            if !Task.isCancelled { self?.advance() }
        }
    }
}

// MARK: - What the screen shows

struct GoatBotChatLinkPresentation: Equatable {
    let strip: MobileLinkStatus?
    /// Under the shapes of a chat that still loads.
    let skeletonCaption: String?

    /// `isExplained`: a notice about another computer taking over is on screen. It says more than a lost connection does, but
    /// nothing about a phone without a network or about the computer that answers now.
    init(
        content: GoatBotChatContentState, link: GoatBotChatLinkState, isAsked: Bool, hasMessages: Bool, isExplained: Bool, copy: ThreadOpenCopy
    ) {
        let status: MobileLinkStatus? = switch link {
        case .quiet: nil
        case .slow: .init(
            kind: .slow, title: copy.slow, detail: content == .saved ? copy.showingSaved : nil, action: copy.tryNow, actionLabel: copy.tryNowLabel
        )
        case .reconnecting: MobileLinkRules.reconnecting(copy, detail: content == .saved ? copy.showingSaved : nil, isAsked: isAsked)
        case .phoneOffline: MobileLinkRules.phoneOffline(copy, detail: hasMessages ? copy.savedKept : nil)
        case .unreachable: MobileLinkRules.unreachable(copy, detail: hasMessages ? copy.savedKept : nil)
        }
        switch content {
        case .saved, .live:
            strip = isExplained && [.reconnecting, .unreachable].contains(link) ? nil : status
            skeletonCaption = nil
        case .skeleton:
            strip = nil
            skeletonCaption = link == .slow ? copy.slowSkeleton : status?.title
        case .coldFailure:
            strip = nil
            skeletonCaption = nil
        }
    }

    /// Under the bot's name while the trouble lasts.
    static func subtitle(_ link: GoatBotChatLinkState, isExplained: Bool, copy: ThreadOpenCopy) -> String? {
        if isExplained, link != .phoneOffline { return nil }
        return switch link {
        case .quiet, .slow: nil
        case .reconnecting: copy.reconnecting
        case .phoneOffline: copy.offline
        case .unreachable: copy.offlineSubtitle
        }
    }
}

/// Says a change of the connection once. A new try is not a change.
struct GoatBotLinkAnnouncer: Equatable {
    private var last: GoatBotChatLinkState = .quiet

    mutating func next(_ link: GoatBotChatLinkState, title: String?, copy: ThreadOpenCopy) -> String? {
        guard link != last else { return nil }
        // Between two outages the phone only tries again.
        if link == .reconnecting, last != .quiet { return nil }
        guard link != .quiet else {
            last = .quiet
            return copy.announceReconnected
        }
        guard let title else { return nil }
        last = link
        return title
    }
}

/// The person's messages the chat has seen. Only one it has not seen brings the chat to its end: a message that waits becomes the
/// last row again whenever a reconnect sorts the rows.
@MainActor
final class GoatBotSeenSends {
    private var seen: Set<String> = []

    func takeNew(_ rows: [GoatBotChatRow]) -> Bool {
        let last = rows.last?.id
        var isNew = false
        for row in rows where row.kind == .user && row.id.hasPrefix("local-") && seen.insert(row.id).inserted && row.id == last { isNew = true }
        return isNew
    }
}
