import Foundation

// MARK: - Forge Issues Models (1:1 with `crates/goat2-contracts/src/forge/issues.rs` & `forge_issue_write.rs`)

public enum ForgeIssueState: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable, Codable {
    case open
    case closed

    public var id: String { rawValue }
}

public enum ForgeIssueStateReason: String, Sendable, Equatable, Hashable, Codable {
    case completed
    case notPlanned = "not_planned"
    case reopened
}

public struct ForgeIssueRef: Sendable, Equatable, Hashable, Codable {
    public let host: String
    public let repository: String
    public let number: Int

    public init(host: String = "github.com", repository: String, number: Int) {
        self.host = host.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "github.com" : host
        self.repository = repository
        self.number = max(1, number)
    }

    public var storageKey: String {
        "\(host.lowercased())/\(repository.lowercased())#\(number)"
    }
}

public struct ForgeIssueActor: Sendable, Equatable, Hashable, Codable {
    public let login: String
    public let name: String?
    public let avatarUrl: String?

    public init(login: String, name: String? = nil, avatarUrl: String? = nil) {
        self.login = login
        self.name = name
        self.avatarUrl = avatarUrl
    }
}

public struct ForgeIssueLabel: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { name }
    public let name: String
    public let color: String

    public init(name: String, color: String = "6B7280") {
        self.name = name
        self.color = color
    }
}

public struct ForgeIssueListItem: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { ref.storageKey }
    public let host: String
    public let repository: String
    public let number: Int
    public let url: String
    public let title: String
    public let state: ForgeIssueState
    public let stateReason: String?
    public let commentCount: Int
    public let author: ForgeIssueActor?
    public let labels: [ForgeIssueLabel]
    public let assignees: [ForgeIssueActor]
    public let updatedAt: String

    public var ref: ForgeIssueRef {
        ForgeIssueRef(host: host, repository: repository, number: number)
    }

    public init(
        host: String = "github.com",
        repository: String,
        number: Int,
        url: String,
        title: String,
        state: ForgeIssueState,
        stateReason: String? = nil,
        commentCount: Int = 0,
        author: ForgeIssueActor? = nil,
        labels: [ForgeIssueLabel] = [],
        assignees: [ForgeIssueActor] = [],
        updatedAt: String = ""
    ) {
        self.host = host
        self.repository = repository
        self.number = number
        self.url = url
        self.title = title
        self.state = state
        self.stateReason = stateReason
        self.commentCount = commentCount
        self.author = author
        self.labels = labels
        self.assignees = assignees
        self.updatedAt = updatedAt
    }
}

public struct ForgeIssueDetail: Sendable, Equatable, Hashable, Codable {
    public let host: String
    public let repository: String
    public let number: Int
    public let url: String
    public let title: String
    public let state: ForgeIssueState
    public let stateReason: String?
    public let body: String
    public let commentCount: Int
    public let author: ForgeIssueActor?
    public let labels: [ForgeIssueLabel]
    public let assignees: [ForgeIssueActor]
    public let bodyTruncated: Bool

    public var ref: ForgeIssueRef {
        ForgeIssueRef(host: host, repository: repository, number: number)
    }

    public var safeHttpsURL: URL? {
        guard let parsed = URL(string: url.trimmingCharacters(in: .whitespacesAndNewlines)),
              parsed.scheme?.lowercased() == "https",
              parsed.user == nil,
              parsed.password == nil else {
            return nil
        }
        return parsed
    }

    public init(
        host: String = "github.com",
        repository: String,
        number: Int,
        url: String,
        title: String,
        state: ForgeIssueState,
        stateReason: String? = nil,
        body: String = "",
        commentCount: Int = 0,
        author: ForgeIssueActor? = nil,
        labels: [ForgeIssueLabel] = [],
        assignees: [ForgeIssueActor] = [],
        bodyTruncated: Bool = false
    ) {
        self.host = host
        self.repository = repository
        self.number = number
        self.url = url
        self.title = title
        self.state = state
        self.stateReason = stateReason
        self.body = body
        self.commentCount = commentCount
        self.author = author
        self.labels = labels
        self.assignees = assignees
        self.bodyTruncated = bodyTruncated
    }
}

public struct ForgeIssueComment: Identifiable, Sendable, Equatable, Hashable, Codable {
    public let id: UInt64
    public let url: String
    public let body: String
    public let createdAt: String
    public let author: ForgeIssueActor?
    public let truncated: Bool

    public var safeHttpsURL: URL? {
        guard let parsed = URL(string: url.trimmingCharacters(in: .whitespacesAndNewlines)),
              parsed.scheme?.lowercased() == "https",
              parsed.user == nil,
              parsed.password == nil else {
            return nil
        }
        return parsed
    }

    public init(
        id: UInt64,
        url: String = "",
        body: String,
        createdAt: String = "",
        author: ForgeIssueActor? = nil,
        truncated: Bool = false
    ) {
        self.id = id
        self.url = url
        self.body = body
        self.createdAt = createdAt
        self.author = author
        self.truncated = truncated
    }
}

public struct ForgeIssueCommentPage: Sendable, Equatable {
    public let items: [ForgeIssueComment]
    public let hasOlder: Bool
    public let page: Int?

    public init(items: [ForgeIssueComment], hasOlder: Bool = false, page: Int? = nil) {
        self.items = items
        self.hasOlder = hasOlder
        self.page = page
    }
}

public struct ForgeIssueSearchInput: Sendable, Equatable, Hashable {
    public var state: ForgeIssueState
    public var query: String
    public var labels: [String]
    public var assignedToMe: Bool
    public var page: Int
    public var offset: Int?

    public init(
        state: ForgeIssueState = .open,
        query: String = "",
        labels: [String] = [],
        assignedToMe: Bool = false,
        page: Int = 1,
        offset: Int? = nil
    ) {
        self.state = state
        self.query = query
        self.labels = labels
        self.assignedToMe = assignedToMe
        self.page = max(1, min(34, page))
        self.offset = offset.map { max(0, min(29, $0)) }
    }
}

public struct ForgeIssueSearchPage: Sendable, Equatable {
    public let items: [ForgeIssueListItem]
    public let hasMore: Bool
    public let incomplete: Bool
    public let nextPage: Int?
    public let nextOffset: Int?

    public init(
        items: [ForgeIssueListItem],
        hasMore: Bool = false,
        incomplete: Bool = false,
        nextPage: Int? = nil,
        nextOffset: Int? = nil
    ) {
        self.items = items
        self.hasMore = hasMore
        self.incomplete = incomplete
        self.nextPage = nextPage
        self.nextOffset = nextOffset
    }
}

public struct ForgeIssueWriteCapabilities: Sendable, Equatable {
    public let accountId: String
    public let create: Bool
    public let comment: Bool
    public let update: Bool
    public let close: Bool
    public let reopen: Bool
    public let metadata: Bool

    public init(
        accountId: String,
        create: Bool = false,
        comment: Bool = false,
        update: Bool = false,
        close: Bool = false,
        reopen: Bool = false,
        metadata: Bool = false
    ) {
        self.accountId = accountId
        self.create = create
        self.comment = comment
        self.update = update
        self.close = close
        self.reopen = reopen
        self.metadata = metadata
    }
}

public struct ForgeIssueWriteCandidates: Sendable, Equatable {
    public let labels: [String]
    public let assignees: [String]
    public let truncated: Bool

    public init(labels: [String], assignees: [String], truncated: Bool = false) {
        self.labels = labels
        self.assignees = assignees
        self.truncated = truncated
    }
}

public struct ForgeIssueCreatedReceipt: Sendable, Equatable {
    public let number: Int
    public let url: String

    public init(number: Int, url: String) {
        self.number = number
        self.url = url
    }
}

public enum ForgeIssueWriteResult: Sendable, Equatable {
    case capabilities(ForgeIssueWriteCapabilities)
    case candidates(ForgeIssueWriteCandidates)
    case created(ForgeIssueCreatedReceipt)
    case applied
}

public struct ForgeIssueProjectOption: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { "\(environmentId)::\(projectId)" }
    public let environmentId: String
    public let projectId: String
    public let title: String
    public let workspaceRoot: String
    public let host: String
    public let repository: String?

    public init(
        environmentId: String,
        projectId: String,
        title: String,
        workspaceRoot: String,
        host: String = "github.com",
        repository: String? = nil
    ) {
        self.environmentId = environmentId
        self.projectId = projectId
        self.title = title
        self.workspaceRoot = workspaceRoot
        self.host = host
        self.repository = repository
    }
}

// MARK: - Protocol

public protocol ForgeIssuesClientProtocol: Sendable {
    func availableIssueProjects() -> [ForgeIssueProjectOption]

    func searchForgeIssues(
        environmentID: String,
        cwd: String,
        input: ForgeIssueSearchInput,
        threadID: String?
    ) async throws -> ForgeIssueSearchPage

    func loadForgeIssueDetail(
        environmentID: String,
        cwd: String,
        issue: ForgeIssueRef,
        threadID: String?
    ) async throws -> ForgeIssueDetail

    func loadForgeIssueComments(
        environmentID: String,
        cwd: String,
        issue: ForgeIssueRef,
        page: Int,
        threadID: String?
    ) async throws -> ForgeIssueCommentPage

    func loadForgeIssueWriteCapabilities(
        environmentID: String,
        cwd: String,
        issue: ForgeIssueRef,
        threadID: String?
    ) async throws -> ForgeIssueWriteCapabilities

    func loadForgeIssueWriteCandidates(
        environmentID: String,
        cwd: String,
        issue: ForgeIssueRef,
        expectedAccountID: String,
        query: String?,
        threadID: String?
    ) async throws -> ForgeIssueWriteCandidates

    func createForgeIssue(
        environmentID: String,
        cwd: String,
        host: String,
        repository: String,
        expectedAccountID: String,
        title: String,
        body: String,
        labels: [String]?,
        assignees: [String]?,
        threadID: String?
    ) async throws -> ForgeIssueCreatedReceipt

    func commentOnForgeIssue(
        environmentID: String,
        cwd: String,
        issue: ForgeIssueRef,
        expectedAccountID: String,
        body: String,
        threadID: String?
    ) async throws

    func updateForgeIssue(
        environmentID: String,
        cwd: String,
        issue: ForgeIssueRef,
        expectedAccountID: String,
        title: String?,
        body: String?,
        labels: [String]?,
        assignees: [String]?,
        threadID: String?
    ) async throws

    func setForgeIssueState(
        environmentID: String,
        cwd: String,
        issue: ForgeIssueRef,
        expectedAccountID: String,
        state: ForgeIssueState,
        stateReason: ForgeIssueStateReason?,
        threadID: String?
    ) async throws
}

// MARK: - Localization

public enum ForgeIssuesL10n {
    static func error(_ message: String, locale: Locale) -> String {
        switch message {
        case "Issues on a remote peer require an active thread on that machine.":
            return GoatL10n.sourceText("Issues on a remote peer require an active thread on that machine.", locale: locale)
        case "Issue title must not be empty.":
            return GoatL10n.sourceText("Issue title must not be empty.", locale: locale)
        case "Comment body must not be empty.":
            return GoatL10n.sourceText("Comment body must not be empty.", locale: locale)
        default: return GoatCoreErrorText.shown(message, locale: locale)
        }
    }

    private static func pick(_ en: GoatL10nSourceText, ko: String, locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    public static func title(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Issues", ko: "이슈", locale: locale)
    }

    public static func newIssue(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("New issue", ko: "새 이슈", locale: locale)
    }

    public static func searchPlaceholder(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Search issues", ko: "이슈 검색", locale: locale)
    }

    public static func stateLabel(_ state: ForgeIssueState, locale: Locale = GoatL10n.activeLocale) -> String {
        switch state {
        case .open: return GoatL10n.sourceTextInContext("state", "Open", locale: locale)
        case .closed: return pick("Closed", ko: "닫힘", locale: locale)
        }
    }

    public static func assignedToMe(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Assigned to me", ko: "내게 할당됨", locale: locale)
    }

    public static func repositoryLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Repository", ko: "저장소", locale: locale)
    }

    public static func labelsPlaceholder(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Labels (comma-separated)", ko: "라벨 (쉼표 구분)", locale: locale)
    }

    public static func labelsHeading(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Labels", ko: "라벨", locale: locale)
    }

    public static func emptyTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("No issues found", ko: "이슈가 없어요", locale: locale)
    }

    public static func emptyDetail(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Try adjusting your search or state filter.", ko: "검색어나 상태 필터를 조정해 보세요.", locale: locale)
    }

    public static func noProjectsTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("No repository workspace", ko: "연결된 저장소가 없어요", locale: locale)
    }

    public static func noProjectsDetail(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Connect a hub with a Git repository to browse issues.", ko: "이슈를 보려면 Git 저장소가 있는 허브를 연결하세요.", locale: locale)
    }

    public static func incompleteNotice(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Search results may be incomplete.", ko: "검색 결과가 일부만 표시되었을 수 있어요.", locale: locale)
    }

    public static func loadMore(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Load more", ko: "더 보기", locale: locale)
    }

    public static func descriptionSection(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Description", ko: "설명", locale: locale)
    }

    public static func noDescription(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("No description provided.", ko: "설명이 없어요.", locale: locale)
    }

    public static func commentsSection(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Comments", ko: "댓글", locale: locale)
    }

    public static func noComments(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("No comments yet.", ko: "아직 댓글이 없어요.", locale: locale)
    }

    public static func olderComments(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Load older comments", ko: "이전 댓글 불러오기", locale: locale)
    }

    public static func newerComments(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Load newer comments", ko: "최신 댓글 불러오기", locale: locale)
    }

    public static func commentPlaceholder(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Write a comment…", ko: "댓글을 입력하세요…", locale: locale)
    }

    public static func postComment(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Post comment", ko: "댓글 작성", locale: locale)
    }

    public static func closeIssue(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Close issue", ko: "이슈 닫기", locale: locale)
    }

    public static func reopenIssue(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Reopen issue", ko: "이슈 다시 열기", locale: locale)
    }

    public static func closeCompleted(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Close as completed", ko: "완료로 닫기", locale: locale)
    }

    public static func closeNotPlanned(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Close as not planned", ko: "계획 없음으로 닫기", locale: locale)
    }

    public static func createTitlePlaceholder(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Issue title", ko: "이슈 제목", locale: locale)
    }

    public static func createBodyPlaceholder(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Describe the issue in Markdown…", ko: "마크다운으로 이슈 내용을 입력하세요…", locale: locale)
    }

    public static func createAction(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Create", ko: "생성", locale: locale)
    }

    public static func createdNotice(number: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Created issue #\(number).", ko: "이슈 #\(number)을(를) 생성했어요.", locale: locale)
    }

    public static func truncatedBodyNotice(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Text was truncated. Open on forge for full content.", ko: "본문이 일부 생략되었어요. 전체 내용은 원본에서 확인하세요.", locale: locale)
    }

    public static func openExternal(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Open on forge", ko: "원본 열기", locale: locale)
    }

    public static func searchCandidatesPlaceholder(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Filter labels or assignees…", ko: "라벨·담당자 검색…", locale: locale)
    }
}
