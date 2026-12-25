import Foundation

// Opening a thread keeps two values apart: what the screen holds (`ThreadContentState`) and how the connection does
// (`ThreadLinkState`). A connection change never takes messages off the screen.

public enum ThreadContentState: Sendable, Equatable {
    /// Nothing to show yet.
    case skeleton
    /// Messages saved on this device that the machine has not confirmed since.
    case cached
    case live
    case coldFailure(ThreadOpenFailure)
}

public enum ThreadLinkState: Sendable, Equatable {
    case quiet
    case syncing
    case slow
    /// The last refresh failed; what is shown may be old.
    case stale
    case offline
    /// The person asked to connect again.
    case reconnecting
    case signInRequired
}

/// Why messages did not arrive. `details` is for logs and Copy details only.
public struct ThreadOpenFailure: Sendable, Equatable {
    public enum Kind: Sendable, Equatable {
        case slow
        case offline
        /// The hub answered that the thread's own machine is not reachable.
        case unreachable
        case signInRequired
        case deleted
        /// The thread's machine runs a GOAT 2 that cannot show its threads elsewhere.
        case outdated
        case hostError
    }

    public let kind: Kind
    public let details: String

    public init(kind: Kind, details: String) {
        self.kind = kind
        self.details = details
    }

    public init(_ error: any Error) {
        let refusal = error as? LiveStructuredRPCError
        details = refusal.map { "\($0.reason): \($0.message)" } ?? error.englishDescription
        switch error {
        case ThreadOpenError.timedOut: kind = .slow
        case ThreadOpenError.signInRequired, GoatCoreError.authExpired: kind = .signInRequired
        case GoatCoreError.environmentOffline: kind = .offline
        default:
            let text = details.lowercased()
            if refusal?.reason == "remote_unreachable" {
                kind = .unreachable
            } else if refusal?.reason == "remote_outdated" {
                kind = .outdated
            } else if text.contains("thread"), text.contains("does not exist") {
                // `StoreError::ThreadMissing` (crates/goat2-thread-store/src/error.rs) has no code of its own on the wire.
                kind = .deleted
            } else {
                kind = text.contains("timed out") ? .slow : .hostError
            }
        }
    }
}

enum ThreadOpenFacts {
    static func hasOpenRequest(in messages: [ThreadMessageItem]) -> Bool {
        !ThreadPendingRequests.approvals(in: messages).isEmpty || !ThreadPendingRequests.questions(in: messages).isEmpty
            || !ThreadPendingRequests.secretRequests(in: messages).isEmpty || !ThreadPendingRequests.humanHandoffs(in: messages).isEmpty
    }

    /// Whether a thread has anything to show: messages, work, or messages waiting in the outbox.
    static func hasContent(_ detail: ThreadDetailSnapshot) -> Bool {
        if !detail.messages.isEmpty || !detail.outboxEntries.isEmpty { return true }
        let source = ThreadFeedSourceResolver.resolve(
            feed: detail.feed, messages: detail.messages, isStreamingActive: detail.isStreamingActive
        ).source
        return !source.entries.isEmpty || source.activeWorkStartedAt != nil
    }
}

// MARK: - When the connection shows

/// Turns what is known about the connection into the state the screen names. Each state waits before it shows and then stays
/// a moment, so a healthy connection shows nothing and a flapping one does not flash.
struct ThreadLinkTimeline: Equatable {
    static let syncingDelay: TimeInterval = 0.8
    static let slowDelay: TimeInterval = 4
    /// Whether the connection became slow shows only when it is looked at.
    static let slowRecheck: TimeInterval = 1
    static let offlineDelay: TimeInterval = 5
    static let minimumDisplay: TimeInterval = 0.6
    /// Dates are not exact to the last digit, so a moment counts as reached a little early.
    private static let tolerance: TimeInterval = 0.001

    struct Request: Equatable {
        let startedAt: Date
        /// A refresh the person waits for names itself. One that follows a live event never does: what is on screen is confirmed.
        let announcesSync: Bool
    }

    var requests: [UUID: Request] = [:]
    var failure: ThreadOpenFailure.Kind?
    var socketDownSince: Date?
    var isReconnecting = false
    /// The connection itself is slow (`NativeLinkHealth.showSlowNotice`). A long wait alone does not say so.
    var isLinkSlow = false
    private(set) var shown: ThreadLinkState = .quiet
    private(set) var shownAt: Date?

    func target(at now: Date) -> ThreadLinkState {
        if failure == .signInRequired { return .signInRequired }
        if isReconnecting { return .reconnecting }
        if failure == .unreachable { return .offline }
        if Self.passed(Self.offlineDelay, since: socketDownSince, at: now) { return .offline }
        if isLinkSlow, Self.passed(Self.slowDelay, since: syncStart, at: now) { return .slow }
        if Self.passed(Self.syncingDelay, since: syncStart, at: now) { return .syncing }
        // A socket that just dropped shows nothing yet, nor does the refresh it took along.
        return failure == nil || (failure == .offline && socketDownSince != nil) ? .quiet : .stale
    }

    /// Something waits longer than a working connection needs, also what shows nothing. Reason to ask the socket for a sign of life.
    func waitsLong(at now: Date) -> Bool { Self.passed(Self.slowDelay, since: requests.values.map(\.startedAt).min(), at: now) }

    private static func passed(_ delay: TimeInterval, since start: Date?, at now: Date) -> Bool {
        start.map { now.timeIntervalSince($0) >= delay - tolerance } ?? false
    }

    private var syncStart: Date? { requests.values.filter(\.announcesSync).map(\.startedAt).min() }

    /// Moves to `now` and returns when to look again, or nil when only a new fact can change the state.
    mutating func advance(to now: Date) -> Date? {
        let next = target(at: now)
        if next != shown {
            if shown != .quiet, let shownAt, now.timeIntervalSince(shownAt) < Self.minimumDisplay - Self.tolerance {
                return shownAt.addingTimeInterval(Self.minimumDisplay)
            }
            shown = next
            shownAt = now
        }
        var changes = requests.values.map { $0.startedAt.addingTimeInterval(Self.slowDelay) }
        if let syncStart { changes.append(syncStart.addingTimeInterval(Self.syncingDelay)) }
        if let socketDownSince { changes.append(socketDownSince.addingTimeInterval(Self.offlineDelay)) }
        if Self.passed(Self.slowDelay, since: syncStart, at: now) { changes.append(now.addingTimeInterval(Self.slowRecheck)) }
        return changes.filter { $0 > now }.min()
    }
}

// MARK: - Title

/// What the thread list knows about a thread before the thread itself is loaded.
public struct ThreadTitleSeed: Sendable, Equatable {
    public var title: String?
    public var projectName: String?
    public var machineName: String?

    public init(title: String? = nil, projectName: String? = nil, machineName: String? = nil) {
        self.title = title
        self.projectName = projectName
        self.machineName = machineName
    }
}

// MARK: - What the screen shows

struct ThreadOpenPresentation: Equatable {
    struct Failure: Equatable {
        let symbolName: String
        let title: String
        let message: String
        let needsSignIn: Bool
        let details: String
    }

    enum Body: Equatable {
        case skeleton(caption: String?)
        case failure(Failure)
        case messages
    }

    /// The row above the composer.
    struct Row: Equatable {
        let text: String
        let symbolName: String?
        let showsSpinner: Bool
        let showsRetry: Bool
        let needsSignIn: Bool
    }

    let body: Body
    /// Takes the place of "project · machine" under the title.
    let subtitle: String?
    let row: Row?

    init(content: ThreadContentState, link: ThreadLinkState, machine: String?, savedAt: Date?, now: Date, locale: Locale) {
        let copy = ThreadOpenCopy(machine: machine, locale: locale)
        switch content {
        case .cached, .live:
            body = .messages
            row = Self.row(link, isConfirmed: content == .live, savedAt: savedAt, now: now, copy: copy)
            subtitle = switch link {
            case .syncing: copy.syncing
            case .slow: copy.slow
            case .offline: copy.offlineSubtitle
            case .reconnecting: copy.reconnecting
            case .quiet, .stale, .signInRequired: nil
            }
        case .skeleton:
            row = nil
            switch link {
            case .offline:
                body = .failure(Self.failure(.offline, details: "", copy: copy))
                subtitle = copy.offlineSubtitle
            case .signInRequired:
                body = .failure(Self.failure(.signInRequired, details: "", copy: copy))
                subtitle = nil
            case .slow:
                body = .skeleton(caption: copy.slowSkeleton)
                subtitle = copy.slow
            case .reconnecting:
                body = .skeleton(caption: nil)
                subtitle = copy.reconnecting
            case .quiet, .syncing, .stale:
                body = .skeleton(caption: nil)
                subtitle = copy.loading
            }
        case .coldFailure(let failure):
            row = nil
            let isOffline = link == .offline || failure.kind == .offline || failure.kind == .unreachable
            body = .failure(Self.failure(isOffline && failure.kind != .deleted ? .offline : failure.kind, details: failure.details, copy: copy))
            subtitle = isOffline ? copy.offlineSubtitle : nil
        }
    }

    private static func row(_ link: ThreadLinkState, isConfirmed: Bool, savedAt: Date?, now: Date, copy: ThreadOpenCopy) -> Row? {
        // A page saved before its time was recorded names no age.
        let saved = savedAt.map { copy.saved(age: copy.age(from: $0, to: now)) } ?? copy.showingSaved
        // Messages the machine confirmed are not called saved ones.
        func text(_ state: String, _ saved: String) -> String { isConfirmed ? state : "\(state) · \(saved)" }
        return switch link {
        case .quiet, .syncing: nil
        case .slow: Row(text: text(copy.slow, copy.showingSaved), symbolName: nil, showsSpinner: false, showsRetry: true, needsSignIn: false)
        case .stale: Row(text: text(copy.couldNotUpdate, saved), symbolName: nil, showsSpinner: false, showsRetry: true, needsSignIn: false)
        case .offline: Row(text: text(copy.isOffline, saved), symbolName: "wifi.slash", showsSpinner: false, showsRetry: false, needsSignIn: false)
        case .reconnecting: Row(text: copy.reconnectingToMachine, symbolName: nil, showsSpinner: true, showsRetry: false, needsSignIn: false)
        case .signInRequired: Row(text: copy.signInNeeded, symbolName: nil, showsSpinner: false, showsRetry: false, needsSignIn: true)
        }
    }

    private static func failure(_ kind: ThreadOpenFailure.Kind, details: String, copy: ThreadOpenCopy) -> Failure {
        let symbolName = switch kind {
        case .slow: "wifi.exclamationmark"
        case .offline, .unreachable: "wifi.slash"
        case .signInRequired: "person.crop.circle.badge.exclamationmark"
        case .deleted: "text.bubble"
        case .outdated: "arrow.down.circle"
        case .hostError: "exclamationmark.triangle"
        }
        return Failure(
            symbolName: symbolName, title: copy.failureTitle, message: copy.failureMessage(kind),
            needsSignIn: kind == .signInRequired, details: details
        )
    }

    // MARK: Title

    /// The list's title, then the thread's own, its first prompt, its project, its machine, and last "Untitled thread".
    static func title(
        chrome: ThreadChromeSnapshot, detail: ThreadDetailSnapshot?, seed: ThreadTitleSeed?, threadID: String,
        firstPrompt: ThreadUnsentTitle.Prompt?, locale: Locale
    ) -> String {
        if case .sideChat = chrome.sideChat { return ThreadHeaderLogic.title(snapshot: chrome, threadTitle: "", locale: locale) }
        // The live client reports the thread's id while the host has no title for it.
        let ids: Set<String> = [threadID, HostScopedThreadID.rawThreadID(from: threadID)]
        func named(_ value: String?) -> String? {
            guard let value, !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, !ids.contains(value) else { return nil }
            return value
        }
        return named(seed?.title) ?? named(detail?.summary.title) ?? firstPrompt.map(ThreadUnsentTitle.derive)
            ?? named(detail?.summary.projectLabel) ?? named(seed?.projectName)
            ?? named(detail?.summary.machineName) ?? named(seed?.machineName) ?? ThreadOpenCopy(machine: nil, locale: locale).untitled
    }
}

// MARK: - VoiceOver

/// Says each change of the connection once, and that messages are current again only after it said they were not.
struct ThreadOpenAnnouncer: Equatable {
    private enum Event: Equatable { case loading, slow, stale, offline, failed, current }
    private var last: Event?
    private var hadTrouble = false

    mutating func next(content: ThreadContentState, link: ThreadLinkState, copy: ThreadOpenCopy) -> String? {
        let event: Event? = if case .coldFailure = content {
            .failed
        } else {
            switch link {
            case .slow: .slow
            case .stale: .stale
            case .offline: .offline
            case .quiet: content == .skeleton ? .loading : (content == .live ? .current : nil)
            case .syncing, .reconnecting, .signInRequired: nil
            }
        }
        guard let event, event != last else { return nil }
        last = event
        switch event {
        case .loading: return copy.announceLoading
        case .slow: hadTrouble = true; return copy.announceSlow
        case .stale: hadTrouble = true; return content == .live ? copy.couldNotUpdate : copy.announceStale
        case .offline: hadTrouble = true; return copy.announceOffline
        case .failed: hadTrouble = true; return nil  // Focus moves to the failure, which reads itself.
        case .current: defer { hadTrouble = false }; return hadTrouble ? copy.announceUpdated : nil
        }
    }
}
