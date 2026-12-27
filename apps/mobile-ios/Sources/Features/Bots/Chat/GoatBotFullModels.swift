import Foundation

// Native port of the shipping React Native GOAT Bot value types and their pure presentation rules
// (origin/goat2 apps/mobile/src/features/goat-bot/** and the thread components it mounts).
// Every visible string here is copied verbatim from the RN source cited next to it.

// MARK: - Clock

/// Calendar, locale and time zone used for every visible time, so tests and renders are deterministic.
public struct GoatBotClock: Sendable {
    public var calendar: Calendar
    public var locale: Locale

    public init(calendar: Calendar = .current, locale: Locale = .current) {
        self.calendar = calendar
        self.locale = locale
    }

    /// RN goatBotTime (GoatBotMessageParts.tsx:23-29): hour and minute in the device's format.
    public func time(_ date: Date) -> String {
        var style = Date.FormatStyle(date: .omitted, time: .shortened)
        style.calendar = calendar
        style.timeZone = calendar.timeZone
        style.locale = locale
        return date.formatted(style)
    }

    /// RN goatBotDayLabel (client-runtime goatBot/labels.ts): localized "Today"/"Yesterday" ("오늘"/"어제"),
    /// a weekday within the week, else the localized date.
    public func dayLabel(_ date: Date, now: Date) -> String {
        GoatDateFormatters.dayLabel(date, now: now, calendar: calendar, locale: locale)
    }
}

// MARK: - Artifacts (GoatBotArtifactRow.tsx -> threads/TurnArtifactChip.tsx)

public struct GoatBotArtifactRef: Sendable, Equatable, Hashable {
    public let artifactID: String
    public let title: String
    public let version: Int?
    public let machineLabel: String
    /// The machine the artifact lives on (RN `environmentId`); nil when the host did not say.
    public let machineID: String?
    /// html, markdown and so on; nil when nobody said.
    public let kind: String?
    /// The mesh id of the computer a link names, when it may be another one than the bot's.
    public let host: String?

    public init(
        artifactID: String, title: String, version: Int? = nil, machineLabel: String, machineID: String? = nil, kind: String? = nil, host: String? = nil
    ) {
        self.artifactID = artifactID
        self.title = title
        self.version = version
        self.machineLabel = machineLabel
        self.machineID = machineID
        self.kind = kind
        self.host = host
    }

    /// RN accessibilityLabel "Open {title}" (TurnArtifactChip.tsx:22).
    public var accessibilityLabel: String { BotL10n.openItem(title, GoatL10n.activeLocale) }
}

// MARK: - Chat rows (client-runtime goatBot/rows.ts, GoatBotMessageParts.tsx)

/// RN GOAT_BOT_NOT_ACCEPTED and the rejection copy (GoatBotMessageParts.tsx:228-245).
public enum GoatBotRejection: Sendable, Equatable, Hashable {
    case notAccepted
    case tooLarge
    case attachmentExpired
    case other(String)

    public func text(botName: String, locale: Locale = GoatL10n.activeLocale) -> String {
        switch self {
        case .notAccepted: return BotL10n.chatRejectionNotAccepted(botName, locale)
        case .tooLarge: return BotL10n.chatRejectionTooLarge(locale)
        case .attachmentExpired: return BotL10n.chatRejectionAttachmentExpired(locale)
        case .other(let reason): return reason
        }
    }
}

/// RN delivery.failureReason (GoatBotMessageParts.tsx:271-281).
public enum GoatBotFailureReason: Sendable, Equatable, Hashable {
    case connection
    case preparing
    case provider
    case rejected
    case unknownDelivery

    public var text: String { localizedText(locale: GoatL10n.activeLocale) }

    public func localizedText(locale: Locale) -> String {
        switch self {
        case .connection: return BotL10n.chatFailureConnection(locale)
        case .preparing: return BotL10n.chatFailurePreparing(locale)
        case .provider: return BotL10n.chatFailureProvider(locale)
        case .rejected: return BotL10n.chatFailureRejected(locale)
        case .unknownDelivery: return BotL10n.chatFailureUnknownDelivery(locale)
        }
    }
}

public enum GoatBotDelivery: Sendable, Equatable, Hashable {
    case queued
    case sending
    case sent
    case delivered
    case read(at: Date)
    /// Held while the computer is offline; it goes by itself once it is back.
    case waitingForConnection
    case failed(rejection: GoatBotRejection?, reason: GoatBotFailureReason?)

    /// Pending native user bubbles drop to alpha 0.6 (FeedCells.swift:259).
    public var isPending: Bool {
        switch self {
        case .queued, .sending, .waitingForConnection: return true
        default: return false
        }
    }
}

public enum GoatBotChatRowKind: Sendable, Equatable, Hashable {
    case bot
    case user
    case artifact(GoatBotArtifactRef)
    case proposal(GoatBotProposal)
    /// A page the bot made with `html.render` (GoatBotHtmlRender.tsx).
    case htmlRender(GoatBotHtmlRenderRef)
    /// Work of the bot that ended, reported by its computer.
    case workResult(GoatBotWorkResult)
    /// The conversation started over here. The row id says who cleared it (SessionClearedDividerRow.tsx).
    case sessionCleared
    case historyGap // Messages are missing here. They are on their way.
    /// What another bot wrote into this chat.
    case peer(GoatBotPeerUpdate)
}

public struct GoatBotChatRow: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let kind: GoatBotChatRowKind
    public var text: String
    public let createdAt: Date
    public var isStreaming: Bool
    /// A run the bot started itself; it shows "{name} · Update · {time}" (GoatBotTimelineRow.tsx:334-341).
    public let isProactive: Bool
    /// Bot reply that reports a failure (danger tone, GoatBotTimelineRow.tsx:164-166).
    public let isFailure: Bool
    public var delivery: GoatBotDelivery
    /// Inline quick-reply choices attached to a bot question row (RN `GoatBotQuestionCard`).
    public let options: [String]
    /// The raw words of the error this row says in a sentence.
    public let failureDetail: String?
    /// Photos, videos and files that came with this message, from the person (GoatBotUserAttachments.tsx) or the bot.
    public var attachments: [ThreadMessageAttachment]
    /// The host wrote this line for work whose report is not known yet.
    let isHostLine: Bool
    var origin = GoatBotRowOrigin()
    /// The host's own ID of this message, read from its log line. A quote names the message by it.
    var hostMessageID: String?
    /// The message the person quoted with this one.
    var quote: GoatQuotedMessage?

    public init(
        id: String,
        kind: GoatBotChatRowKind,
        text: String,
        createdAt: Date,
        isStreaming: Bool = false,
        isProactive: Bool = false,
        isFailure: Bool = false,
        failureDetail: String? = nil,
        delivery: GoatBotDelivery = .sent,
        options: [String] = [],
        attachments: [ThreadMessageAttachment] = [],
        isHostLine: Bool = false
    ) {
        self.isHostLine = isHostLine
        self.id = id
        self.kind = kind
        self.text = text
        self.createdAt = createdAt
        self.isStreaming = isStreaming
        self.isProactive = isProactive
        self.isFailure = isFailure
        self.failureDetail = failureDetail
        self.delivery = delivery
        self.options = options
        self.attachments = attachments
    }

    /// A message of only attachments carries their names as text, for search and copy; the previews replace that text.
    var showsText: Bool {
        attachments.isEmpty || (!text.isEmpty && text != GoatBotPageProjection.attachmentFallbackText(attachments)
            && text != attachments.map(\.name).joined(separator: ", "))
    }

    /// What the bot said counts as unread, a page it made included (rows.ts).
    var countsAsUnread: Bool {
        if case .htmlRender = kind { return true }
        return isBotMessage
    }

    var isPersonSide: Bool { kind == .user }
}

public enum GoatBotFeedItem: Identifiable, Sendable, Equatable {
    case dayStamp(id: String, at: Date)
    case row(GoatBotChatRow, GoatBotGroupPosition)

    public var id: String {
        switch self {
        case .dayStamp(let id, _): return id
        case .row(let row, _): return row.id
        }
    }
}

/// First-class chat feed item matching RN `GoatBotChatItem = GoatBotRow | GoatBotUnreadDivider`
/// (`GoatBotUnreadMarker.tsx:19-24`), keeping `GoatBotFeedItem` source-compatible for exhaustive callers.
public enum GoatBotChatListItem: Identifiable, Sendable, Equatable {
    case dayStamp(id: String, at: Date)
    case unreadDivider(id: String, count: Int)
    case row(GoatBotChatRow, GoatBotGroupPosition)
    /// Results that follow each other, under the id of the first one.
    case workResults([GoatBotChatRow], GoatBotGroupPosition)

    public var id: String {
        switch self {
        case .dayStamp(let id, _): return id
        case .unreadDivider(let id, _): return id
        case .row(let row, _): return row.id
        case .workResults(let rows, _): return rows.first?.id ?? "work-results"
        }
    }
}

public enum GoatBotFeedRules {
    /// RN GOAT_BOT_GROUP_GAP_MS (rows.ts:361).
    public static let groupGap: TimeInterval = 5 * 60
    /// RN GOAT_BOT_STAMP_GAP_MS (rows.ts:368).
    public static let stampGap: TimeInterval = 15 * 60
    /// Stable list identifier for the `"New"` unread divider (RN `GoatBotUnreadMarker.tsx:21`).
    public static let unreadDividerID = "unread-divider"
}

/// RN stamp and group rules (client-runtime goatBot/rows.ts:1039-1066).
public func goatBotFeedItems(_ rows: [GoatBotChatRow], calendar: Calendar) -> [GoatBotFeedItem] {
    var breaks: [(stamp: Bool, first: Bool)] = []
    breaks.reserveCapacity(rows.count)
    for (index, row) in rows.enumerated() {
        guard index > 0 else {
            breaks.append((true, true))
            continue
        }
        let previous = rows[index - 1]
        let newDay = !calendar.isDate(previous.createdAt, inSameDayAs: row.createdAt)
        let gap = row.createdAt.timeIntervalSince(previous.createdAt)
        let stamp = newDay || !(gap < GoatBotFeedRules.stampGap)
        let proactiveStart = row.kind == .bot && row.isProactive && !(previous.kind == .bot && previous.isProactive)
        let first = stamp
            || previous.isPersonSide != row.isPersonSide
            || previous.isDivider || row.isDivider
            || previous.isPeer || row.isPeer
            || !(gap <= GoatBotFeedRules.groupGap)
            || proactiveStart
        breaks.append((stamp, first))
    }
    var items: [GoatBotFeedItem] = []
    items.reserveCapacity(rows.count + 4)
    for (index, row) in rows.enumerated() {
        let (stamp, first) = breaks[index]
        if stamp { items.append(.dayStamp(id: "day:\(row.id)", at: row.createdAt)) }
        let last = index == rows.count - 1 || breaks[index + 1].first
        let position: GoatBotGroupPosition = first ? (last ? .single : .first) : (last ? .last : .middle)
        items.append(.row(row, position))
    }
    return items
}

/// Projects `GoatBotFeedItem` entries with the `"New"` unread divider inserted immediately before
/// `unreadFirstRowID` when present (RN `GoatBotUnreadMarker.tsx:63-72`).
public func goatBotChatListItems(
    _ rows: [GoatBotChatRow],
    calendar: Calendar,
    unreadFirstRowID: String? = nil,
    unreadCount: Int = 0
) -> [GoatBotChatListItem] {
    let folded = goatBotFoldingPeerRows(rows, calendar: calendar, unreadFirstRowID: unreadCount > 0 ? unreadFirstRowID : nil)
    let base = goatBotFeedItems(folded, calendar: calendar)
    var out: [GoatBotChatListItem] = []
    out.reserveCapacity(base.count + (unreadFirstRowID != nil && unreadCount > 0 ? 1 : 0))
    for item in base {
        switch item {
        case .dayStamp(let id, let at):
            out.append(.dayStamp(id: id, at: at))
        case .row(let row, let position):
            if let unreadFirstRowID, unreadCount > 0, row.id == unreadFirstRowID {
                out.append(.unreadDivider(id: GoatBotFeedRules.unreadDividerID, count: unreadCount))
            }
            // Results that follow each other are one line. A day stamp or the New line between them keeps them apart, and one that
            // asks the person something stands alone.
            if row.workResult == nil {
                out.append(.row(row, position))
            } else if case .workResults(let earlier, let first) = out.last, !(earlier + [row]).contains(where: { $0.workResult?.needsAnswer == true }) {
                let isFirst = first == .first || first == .single, isLast = position == .last || position == .single
                out[out.count - 1] = .workResults(earlier + [row], isFirst ? (isLast ? .single : .first) : (isLast ? .last : .middle))
            } else {
                out.append(.workResults([row], position))
            }
        }
    }
    return out
}

/// RN goatBotReceiptLabel (client-runtime goatBot/labels.ts:25-46) for a sent-side caption.
public func goatBotReceiptText(
    _ delivery: GoatBotDelivery,
    clock: GoatBotClock,
    locale: Locale = GoatL10n.activeLocale
) -> String? {
    switch delivery {
    case .queued: return BotL10n.chatReceiptQueued(locale)
    case .sending: return BotL10n.chatReceiptSending(locale)
    case .sent: return BotL10n.chatReceiptSent(locale)
    case .delivered: return BotL10n.chatReceiptDelivered(locale)
    case .read(let at): return BotL10n.chatReceiptRead(clock.time(at), locale)
    case .waitingForConnection, .failed: return nil
    }
}

// MARK: - Chats (MobileBotChatSwitcher.tsx)

public struct GoatBotChat: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let title: String

    public init(id: String, title: String) {
        self.id = id
        self.title = title
    }
}

public struct GoatBotModelState: Sendable, Equatable, Hashable {
    public let providerID: String?
    public let configuration: ComposerConfiguration
    public let availableModels: [ComposerModelOption]
    public let canChange: Bool
    /// Whether the bot/chat supports editing `runtimeMode` (false for remote Pool Hub relay per `phone_roster.rs`).
    public let canUpdateRuntime: Bool

    public init(
        providerID: String?,
        configuration: ComposerConfiguration,
        availableModels: [ComposerModelOption] = [],
        canChange: Bool = true,
        canUpdateRuntime: Bool = true
    ) {
        self.providerID = providerID
        self.configuration = configuration
        self.availableModels = availableModels
        self.canChange = canChange
        self.canUpdateRuntime = canUpdateRuntime
    }
}

public struct GoatBotFullBot: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let machineName: String
    public internal(set) var isConnected: Bool
    /// Open chats, first is the bot's main chat (it cannot be closed).
    public let chats: [GoatBotChat]
    /// Closed chats, the most recently closed first. Their threads are kept, so each can be reopened.
    public let closedChats: [GoatBotChat]
    /// Host capability goatBotChatTabs.
    public let chatTabsSupported: Bool
    /// The main GOAT Bot (not a member bot); only it shows the proactive briefing.
    public let isMain: Bool
    /// The server takes photos in this chat (RN attach target present).
    public let acceptsAttachments: Bool
    /// The server's file limit; nil means photos only, so Choose Files is hidden (GoatBotComposerMenu.tsx:43-45).
    public let maxUploadBytes: Int?
    /// The chat's machine (RN `environmentId`): the stable identity artifacts open on. Nil when the host did not say.
    public let machineID: String?
    /// Custom face preset, color, emoji, or uploaded avatar image (`BotProfile.face`).
    public let face: BotFaceDescriptor?
    /// Active provider/model/effort configuration and selectable catalog for the bot composer picker.
    public let modelState: GoatBotModelState?
    /// True when this bot is hosted on the active Fleet Hub (#6860).
    public let isHubHosted: Bool

    public init(
        id: String,
        name: String,
        machineName: String,
        machineID: String? = nil,
        isConnected: Bool,
        chats: [GoatBotChat],
        closedChats: [GoatBotChat] = [],
        chatTabsSupported: Bool = true,
        isMain: Bool = false,
        acceptsAttachments: Bool = true,
        maxUploadBytes: Int? = 50_000_000,
        face: BotFaceDescriptor? = nil,
        modelState: GoatBotModelState? = nil,
        isHubHosted: Bool = false
    ) {
        self.id = id
        self.name = name
        self.machineName = machineName
        self.machineID = machineID
        self.isConnected = isConnected
        self.chats = chats
        self.closedChats = closedChats
        self.chatTabsSupported = chatTabsSupported
        self.isMain = isMain
        self.acceptsAttachments = acceptsAttachments
        self.maxUploadBytes = maxUploadBytes
        self.face = face
        self.modelState = modelState
        self.isHubHosted = isHubHosted
    }
}

// MARK: - Streaming and service data

/// Feed operations from the host, as the native feed receives them (goatBotNativeRowMapper.ts:538-548).
public enum GoatBotStreamEvent: Sendable, Equatable {
    case snapshot(GoatBotChatSnapshot)
    case insertRow(GoatBotChatRow)
    /// Append text at offset (UTF-16 units already held); applies only at the held end.
    case appendText(rowID: String, offset: Int, text: String)
    case replaceText(rowID: String, text: String)
    case finishRow(rowID: String)
    case removeRow(rowID: String)
    case delivery(rowID: String, GoatBotDelivery)
    case approvals([GoatBotApproval])
    case questions([GoatBotQuestionRequest])
    case proposals([GoatBotProposal])
    case liveStatus(GoatBotLivePhase?)
    case turnRunning(Bool)
}

/// A cross-provider switch deferred by the host until the running turn completes
/// (Host `actor/switch.rs:57-105`, RN `GoatBotDeferredSwitch.tsx:23-89`).
public struct GoatBotDeferredSwitchInfo: Sendable, Equatable, Hashable {
    public let targetProviderID: String
    public let targetProviderLabel: String
    public let targetModelID: String
    public let targetModelLabel: String

    public init(
        targetProviderID: String,
        targetProviderLabel: String,
        targetModelID: String,
        targetModelLabel: String
    ) {
        self.targetProviderID = targetProviderID
        self.targetProviderLabel = targetProviderLabel
        self.targetModelID = targetModelID
        self.targetModelLabel = targetModelLabel
    }
}

public struct GoatBotChatSnapshot: Sendable, Equatable {
    public static let maxCachedRows = 400

    public let botID: String
    public let chatID: String
    public internal(set) var rows: [GoatBotChatRow]
    public let approvals: [GoatBotApproval]
    /// Pending structured question cards projected from `request.opened` (`question`/`decision`) and `user_input_request`.
    public let questions: [GoatBotQuestionRequest]
    /// Open requests only the person can finish: secrets, handoffs and messages held for a resend.
    public let personRequests: [GoatBotPersonRequest]
    /// Pending bot proposals from `list_bot_proposals` (deduplicated against inline `.proposal` rows).
    public let proposals: [GoatBotProposal]
    /// Whether this phone pairing holds `orchestration:operate` to resolve proposals (`P2-3`).
    public let canResolveProposals: Bool
    public internal(set) var liveStatus: GoatBotLivePhase?
    public let turnRunning: Bool
    /// The unread proactive briefing; only the main bot's main chat has one.
    public let briefing: GoatBotBriefing?
    /// Active model/provider state for this specific chat tab, when known by the host.
    public let modelState: GoatBotModelState?
    /// Provider instance currently executing the in-flight run (when different from `modelState`,
    /// the host has deferred a cross-provider switch until the active run completes).
    public let activeTurnProviderInstanceID: String?
    /// Pagination metadata from `HostFrame::Page`.
    public let hasMoreHistory: Bool
    public let oldestSeq: UInt64?
    /// The rows are all there is from "oldestSeq" on, so they replace what is on screen from there.
    var isWindow = false
    /// The last line of a window.
    var newestSeq: UInt64?
    /// Lines are missing between this window and what was read before it, and they are on their way.
    var isGapClosing = false
    /// Grows with every newest page read (`GoatBotReadOrder`). Nil for older pages and saved messages.
    var readOrder: UInt64?
    /// Running background tasks / child worker threads left running by the bot (even when `turnRunning == false`).
    public let activeWork: [GoatBotActiveWorkItem]
    /// Last-visited timestamp known before this visit began (for placing the `"New"` unread divider).
    public let lastVisitedAt: Date?
    /// Whether the host card reported unread replies when this chat was opened.
    public let hasUnreadAtOpen: Bool
    /// Real collapsible tool-step stretches placed above bot replies or trailing at the bottom.
    public let activityPlacement: GoatBotActivityPlacement
    /// The run has given its answer, so the text the agent still writes is not shown.
    public let hidesLiveReply: Bool
    /// What workers reported up to the end of this page.
    public let workReports: [GoatBotWorkReport]
    public let lastRunEnd: GoatBotRunEnd?

    public init(
        botID: String,
        chatID: String,
        rows: [GoatBotChatRow],
        approvals: [GoatBotApproval] = [],
        questions: [GoatBotQuestionRequest] = [],
        proposals: [GoatBotProposal] = [],
        canResolveProposals: Bool = true,
        liveStatus: GoatBotLivePhase? = nil,
        turnRunning: Bool = false,
        briefing: GoatBotBriefing? = nil,
        modelState: GoatBotModelState? = nil,
        activeTurnProviderInstanceID: String? = nil,
        hasMoreHistory: Bool = false,
        oldestSeq: UInt64? = nil,
        activeWork: [GoatBotActiveWorkItem] = [],
        lastVisitedAt: Date? = nil,
        hasUnreadAtOpen: Bool = false,
        activityPlacement: GoatBotActivityPlacement = .empty,
        personRequests: [GoatBotPersonRequest] = [],
        hidesLiveReply: Bool = false,
        workReports: [GoatBotWorkReport] = [],
        lastRunEnd: GoatBotRunEnd? = nil
    ) {
        self.workReports = workReports
        self.lastRunEnd = lastRunEnd
        self.hidesLiveReply = hidesLiveReply
        self.botID = botID
        self.chatID = chatID
        self.personRequests = personRequests
        self.rows = rows
        self.approvals = approvals
        self.questions = questions
        self.proposals = proposals
        self.canResolveProposals = canResolveProposals
        self.liveStatus = liveStatus
        self.turnRunning = turnRunning
        self.briefing = briefing
        self.modelState = modelState
        self.activeTurnProviderInstanceID = activeTurnProviderInstanceID
        self.hasMoreHistory = hasMoreHistory
        self.oldestSeq = oldestSeq
        self.activeWork = activeWork
        self.lastVisitedAt = lastVisitedAt
        self.hasUnreadAtOpen = hasUnreadAtOpen
        self.activityPlacement = activityPlacement
    }
}

public struct GoatBotHomeSnapshot: Sendable, Equatable {
    public let botID: String
    public let machineLabel: String
    public let routines: [GoatBotRoutine]
    public let channels: GoatBotChannelsState
    /// Whether this phone may create, edit and delete the bot's routines. It stays read-only unless the host says so.
    public let routineAccess: GoatBotRoutineAccess

    public init(
        botID: String,
        machineLabel: String,
        routines: [GoatBotRoutine],
        channels: GoatBotChannelsState,
        routineAccess: GoatBotRoutineAccess = .readOnly
    ) {
        self.botID = botID
        self.machineLabel = machineLabel
        self.routines = routines
        self.channels = channels
        self.routineAccess = routineAccess
    }
}

public enum GoatBotServiceError: Error, Sendable, Equatable {
    /// Another device or the agent settled the request first (RN isApprovalRequestNoLongerOpen).
    case requestNoLongerOpen
    case failed(String)

    public var message: String {
        switch self {
        case .requestNoLongerOpen: return GoatBotApprovalCopy.closedTitle
        case .failed(let message): return message
        }
    }
}
