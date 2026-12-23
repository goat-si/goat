import Foundation

// MARK: - Pull Request List, Filters & Saved Views (RN packages/contracts/src/pullRequest.ts)

public enum PullRequestListStateFilter: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable, Codable {
    case open
    case closed
    case merged
    case all

    public var id: String { rawValue }

    public var label: String { label(GoatL10n.activeLocale) }

    func label(_ locale: Locale) -> String {
        switch self {
        case .open: return GoatL10n.string(forKey: "pr_filter_state_open", defaultValue: "Open", locale: locale)
        case .closed: return GoatL10n.sourceText("Closed", locale: locale)
        case .merged: return GoatL10n.sourceText("Merged", locale: locale)
        case .all: return GoatL10n.sourceText("All states", locale: locale)
        }
    }
}

public enum PullRequestInvolvementFilter: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable, Codable {
    case all
    case reviewing
    case authored

    public var id: String { rawValue }

    public var label: String { label(GoatL10n.activeLocale) }

    func label(_ locale: Locale) -> String {
        switch self {
        case .all: return GoatL10n.sourceText("All PRs", locale: locale)
        case .reviewing: return GoatL10n.sourceText("Your review", locale: locale)
        case .authored: return GoatL10n.sourceText("By you", locale: locale)
        }
    }
}

public enum PullRequestSortOrder: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable, Codable {
    case updated
    case created
    case oldest

    public var id: String { rawValue }

    public var label: String { label(GoatL10n.activeLocale) }

    func label(_ locale: Locale) -> String {
        switch self {
        case .updated: return GoatL10n.sourceText("Recently updated", locale: locale)
        case .created: return GoatL10n.sourceText("Newest created", locale: locale)
        case .oldest: return GoatL10n.sourceText("Oldest updated", locale: locale)
        }
    }
}

public enum PullRequestDraftFilter: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable, Codable {
    case only
    case hide

    public var id: String { rawValue }

    public var label: String { label(GoatL10n.activeLocale) }

    func label(_ locale: Locale) -> String {
        switch self {
        case .only: return GoatL10n.sourceText("Drafts only", locale: locale)
        case .hide: return GoatL10n.sourceText("Hide drafts", locale: locale)
        }
    }
}

public enum PullRequestReviewFilter: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable, Codable {
    case approved
    case changesRequested = "changes-requested"
    case reviewRequired = "review-required"
    case none

    public var id: String { rawValue }

    public var label: String { label(GoatL10n.activeLocale) }

    func label(_ locale: Locale) -> String {
        switch self {
        case .approved: return GoatL10n.sourceText("Approved", locale: locale)
        case .changesRequested: return GoatL10n.sourceText("Changes requested", locale: locale)
        case .reviewRequired: return GoatL10n.sourceText("Review required", locale: locale)
        case .none: return GoatL10n.sourceText("No reviews", locale: locale)
        }
    }
}

public enum PullRequestChecksFilter: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable, Codable {
    case passing
    case failing

    public var id: String { rawValue }

    public var label: String { label(GoatL10n.activeLocale) }

    func label(_ locale: Locale) -> String {
        switch self {
        case .passing: return GoatL10n.sourceText("Passing", locale: locale)
        case .failing: return GoatL10n.sourceText("Failing", locale: locale)
        }
    }

    public var menuTitle: String { menuTitle(GoatL10n.activeLocale) }

    func menuTitle(_ locale: Locale) -> String {
        switch self {
        case .passing: return GoatL10n.sourceText("Passing checks", locale: locale)
        case .failing: return GoatL10n.sourceText("Failing checks", locale: locale)
        }
    }
}

/// RN `PullRequestListFilters` (`packages/contracts/src/pullRequest.ts:17-36`).
public struct PullRequestListSubfilters: Sendable, Equatable, Hashable, Codable {
    public var draft: PullRequestDraftFilter?
    public var review: PullRequestReviewFilter?
    public var checks: PullRequestChecksFilter?
    /// RN stores AND-ed label groups (`string[][]`), where menu picks store 1-item groups `[[label]]`.
    public var labels: [[String]]
    public var excludedLabels: [String]
    public var author: String?

    public init(
        draft: PullRequestDraftFilter? = nil,
        review: PullRequestReviewFilter? = nil,
        checks: PullRequestChecksFilter? = nil,
        labels: [[String]] = [],
        excludedLabels: [String] = [],
        author: String? = nil
    ) {
        self.draft = draft
        self.review = review
        self.checks = checks
        self.labels = labels
        self.excludedLabels = excludedLabels
        self.author = author
    }

    public var selectedLabels: [String] {
        labels.flatMap { $0 }
    }
}

/// RN `PullRequestListControls` (`mobile-preferences.ts:39-48`).
public struct PullRequestListControls: Sendable, Equatable, Hashable, Codable {
    public var state: PullRequestListStateFilter
    public var involvement: PullRequestInvolvementFilter
    public var sort: PullRequestSortOrder
    public var projectId: String?
    public var projectEnvironmentId: String?
    public var includeUpstream: Bool
    public var filters: PullRequestListSubfilters

    public init(
        state: PullRequestListStateFilter = .open,
        involvement: PullRequestInvolvementFilter = .all,
        sort: PullRequestSortOrder = .updated,
        projectId: String? = nil,
        projectEnvironmentId: String? = nil,
        includeUpstream: Bool = false,
        filters: PullRequestListSubfilters = PullRequestListSubfilters()
    ) {
        self.state = state
        self.involvement = involvement
        self.sort = sort
        self.projectId = projectId
        self.projectEnvironmentId = projectEnvironmentId
        self.includeUpstream = includeUpstream
        self.filters = filters
    }

    public static let defaultControls = PullRequestListControls()

    /// RN active filter count (`PullRequestListFilters.tsx:222-231`).
    public var activeFilterCount: Int {
        var count = 0
        if state != .open { count += 1 }
        if involvement != .all { count += 1 }
        if let author = filters.author, !author.isEmpty { count += 1 }
        count += filters.selectedLabels.count
        if filters.draft != nil { count += 1 }
        if filters.review != nil { count += 1 }
        if filters.checks != nil { count += 1 }
        if let projectId, !projectId.isEmpty { count += 1 }
        if includeUpstream { count += 1 }
        return count
    }
}

/// RN `PullRequestSavedView` (`mobile-preferences.ts:50-66`).
public struct PullRequestSavedView: Identifiable, Sendable, Equatable, Hashable, Codable {
    public let id: String
    public var name: String
    public var environmentId: String?
    public var controls: PullRequestListControls
    public var query: String

    public init(
        id: String,
        name: String,
        environmentId: String?,
        controls: PullRequestListControls,
        query: String = ""
    ) {
        self.id = id
        self.name = name
        self.environmentId = environmentId
        self.controls = controls
        self.query = query
    }
}

public enum PullRequestSavedViewsStatus: String, Sendable, Equatable, Hashable {
    case ok
    case overflow
    case unreadable
}

public struct PullRequestActor: Sendable, Equatable, Hashable, Codable {
    public let login: String
    public let name: String?
    public let avatarUrl: String?
    public let isBot: Bool

    public init(login: String, name: String? = nil, avatarUrl: String? = nil, isBot: Bool = false) {
        self.login = login
        self.name = name
        self.avatarUrl = avatarUrl
        self.isBot = isBot
    }
}

public struct PullRequestLabelItem: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { name }
    public let name: String
    public let color: String?
    public let description: String?
    public let isApplied: Bool

    public init(name: String, color: String? = nil, description: String? = nil, isApplied: Bool = true) {
        self.name = name
        self.color = color
        self.description = description
        self.isApplied = isApplied
    }
}

public struct PullRequestStackPosition: Sendable, Equatable, Hashable, Codable {
    public let position: Int
    public let total: Int

    public init(position: Int, total: Int) {
        self.position = position
        self.total = total
    }
}

public enum PullRequestListReviewStatus: String, Sendable, Equatable, Hashable, Codable {
    case approved
    case changesRequested = "changes-requested"
    case reviewRequired = "review-required"
    case none
}

public struct PullRequestReference: Sendable, Equatable, Hashable, Codable {
    public let projectId: String
    public let repository: String
    public let number: Int
    public let host: String?

    public init(projectId: String, repository: String, number: Int, host: String? = nil) {
        self.projectId = projectId
        self.repository = repository
        self.number = number
        self.host = host
    }

    public var key: String {
        "\(host ?? ""):\(repository)#\(number)"
    }
}

public struct PullRequestDiffCounts: Sendable, Equatable, Hashable, Codable {
    public let additions: Int
    public let deletions: Int
    public let changedFiles: Int

    public init(additions: Int, deletions: Int, changedFiles: Int = 0) {
        self.additions = additions
        self.deletions = deletions
        self.changedFiles = changedFiles
    }
}

/// RN `PullRequestListEntry` (`PullRequestListRow.tsx`).
public struct PullRequestListEntry: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { "\(environmentId)|\(host ?? "")|\(repository)#\(number)" }
    public let environmentId: String
    public let environmentLabel: String
    public let projectId: String
    public let projectName: String?
    public let repository: String
    public let number: Int
    public let host: String?
    public let providerName: String
    public let changeRequestSingular: String
    public let changeRequestPlural: String
    public let shortLabel: String
    public let title: String
    public let url: String
    public let state: PrState
    public let isDraft: Bool
    public let mergeability: PrMergeableState
    public let author: PullRequestActor?
    public let headBranch: String
    public let baseBranch: String
    public let headSha: String
    public let labels: [PullRequestLabelItem]
    public let checksState: PrCheckRollupState
    public let reviewDecision: PullRequestListReviewStatus
    public let viewerReviewRequested: Bool
    public let viewerIsAuthor: Bool
    public let additions: Int
    public let deletions: Int
    public let changedFiles: Int
    public let stack: PullRequestStackPosition?
    public let createdAtMs: UInt64
    public let updatedAtMs: UInt64
    public let canWrite: Bool

    public init(
        environmentId: String,
        environmentLabel: String = "",
        projectId: String,
        projectName: String? = nil,
        repository: String,
        number: Int,
        host: String? = nil,
        providerName: String = "GitHub",
        changeRequestSingular: String = "pull request",
        changeRequestPlural: String = "pull requests",
        shortLabel: String = "PR",
        title: String,
        url: String,
        state: PrState,
        isDraft: Bool = false,
        mergeability: PrMergeableState = .mergeable,
        author: PullRequestActor? = nil,
        headBranch: String,
        baseBranch: String,
        headSha: String,
        labels: [PullRequestLabelItem] = [],
        checksState: PrCheckRollupState = .empty,
        reviewDecision: PullRequestListReviewStatus = .none,
        viewerReviewRequested: Bool = false,
        viewerIsAuthor: Bool = false,
        additions: Int = 0,
        deletions: Int = 0,
        changedFiles: Int = 0,
        stack: PullRequestStackPosition? = nil,
        createdAtMs: UInt64 = 0,
        updatedAtMs: UInt64 = 0,
        canWrite: Bool = true
    ) {
        self.environmentId = environmentId
        self.environmentLabel = environmentLabel
        self.projectId = projectId
        self.projectName = projectName
        self.repository = repository
        self.number = number
        self.host = host
        self.providerName = providerName
        self.changeRequestSingular = changeRequestSingular
        self.changeRequestPlural = changeRequestPlural
        self.shortLabel = shortLabel
        self.title = title
        self.url = url
        self.state = state
        self.isDraft = isDraft
        self.mergeability = mergeability
        self.author = author
        self.headBranch = headBranch
        self.baseBranch = baseBranch
        self.headSha = headSha
        self.labels = labels
        self.checksState = checksState
        self.reviewDecision = reviewDecision
        self.viewerReviewRequested = viewerReviewRequested
        self.viewerIsAuthor = viewerIsAuthor
        self.additions = additions
        self.deletions = deletions
        self.changedFiles = changedFiles
        self.stack = stack
        self.createdAtMs = createdAtMs
        self.updatedAtMs = updatedAtMs
        self.canWrite = canWrite
    }

    public var target: GoatPullRequestTarget {
        GoatPullRequestTarget(
            environmentId: environmentId,
            projectId: projectId,
            repository: repository,
            number: number,
            host: host
        )
    }

    public var dedupeKey: String {
        "\(host ?? ""):\(repository):\(number)".lowercased()
    }

    public func updating(
        environmentId: String? = nil,
        projectId: String? = nil,
        projectName: String? = nil,
        host: String? = nil,
        checksState: PrCheckRollupState? = nil,
        additions: Int? = nil,
        deletions: Int? = nil,
        changedFiles: Int? = nil
    ) -> PullRequestListEntry {
        PullRequestListEntry(
            environmentId: environmentId ?? self.environmentId, environmentLabel: environmentLabel,
            projectId: projectId ?? self.projectId, projectName: projectName ?? self.projectName,
            repository: repository, number: number, host: host ?? self.host, providerName: providerName,
            changeRequestSingular: changeRequestSingular, changeRequestPlural: changeRequestPlural,
            shortLabel: shortLabel, title: title, url: url, state: state, isDraft: isDraft,
            mergeability: mergeability, author: author, headBranch: headBranch, baseBranch: baseBranch,
            headSha: headSha, labels: labels, checksState: checksState ?? self.checksState,
            reviewDecision: reviewDecision, viewerReviewRequested: viewerReviewRequested,
            viewerIsAuthor: viewerIsAuthor, additions: additions ?? self.additions,
            deletions: deletions ?? self.deletions, changedFiles: changedFiles ?? self.changedFiles,
            stack: stack, createdAtMs: createdAtMs, updatedAtMs: updatedAtMs, canWrite: canWrite
        )
    }
}

public struct PullRequestProjectOption: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { "\(environmentId)|\(projectId)" }
    public let environmentId: String
    public let projectId: String
    public let name: String
    /// Canonical `host/owner/repo` key from the host's `repositoryIdentity` (RN `pullRequestEnvironmentFallback.ts:39-46`).
    public let repositoryCanonicalKey: String?

    public init(
        environmentId: String,
        projectId: String,
        name: String,
        repositoryCanonicalKey: String? = nil
    ) {
        self.environmentId = environmentId
        self.projectId = projectId
        self.name = name
        self.repositoryCanonicalKey = repositoryCanonicalKey
    }
}

public struct PullRequestEnvironmentOption: Identifiable, Sendable, Equatable, Hashable, Codable {
    public let id: String
    public let label: String
    public let isConnected: Bool

    public init(id: String, label: String, isConnected: Bool = true) {
        self.id = id
        self.label = label
        self.isConnected = isConnected
    }
}

public struct PullRequestListRequest: Sendable, Equatable, Hashable {
    public let environmentId: String?
    public let controls: PullRequestListControls
    public let query: String
    public let cursor: String?
    public let limit: Int
    public let refresh: Bool

    public init(
        environmentId: String?,
        controls: PullRequestListControls,
        query: String = "",
        cursor: String? = nil,
        limit: Int = 30,
        refresh: Bool = false
    ) {
        self.environmentId = environmentId
        self.controls = controls
        self.query = query
        self.cursor = cursor
        self.limit = limit
        self.refresh = refresh
    }
}

public struct PullRequestListPage: Sendable, Equatable {
    public let items: [PullRequestListEntry]
    public let nextCursor: String?
    public let environments: [PullRequestEnvironmentOption]
    public let projects: [PullRequestProjectOption]
    public let labelFacets: [PullRequestLabelItem]
    public let authorFacets: [String]
    public let errors: [String]
    public let hasProviders: Bool

    public init(
        items: [PullRequestListEntry],
        nextCursor: String? = nil,
        environments: [PullRequestEnvironmentOption] = [],
        projects: [PullRequestProjectOption] = [],
        labelFacets: [PullRequestLabelItem] = [],
        authorFacets: [String] = [],
        errors: [String] = [],
        hasProviders: Bool = true
    ) {
        self.items = items
        self.nextCursor = nextCursor
        self.environments = environments
        self.projects = projects
        self.labelFacets = labelFacets
        self.authorFacets = authorFacets
        self.errors = errors
        self.hasProviders = hasProviders
    }
}

public struct PullRequestFilterOptionsRequest: Sendable, Equatable, Hashable {
    public let kind: GoatPullRequestFilterSearchParams.Kind
    public let environmentIds: [String]
    public let projectId: String?
    public let includeUpstream: Bool
    public let query: String
    public let sigil: String?

    public init(
        kind: GoatPullRequestFilterSearchParams.Kind,
        environmentIds: [String],
        projectId: String? = nil,
        includeUpstream: Bool = false,
        query: String,
        sigil: String? = nil
    ) {
        self.kind = kind
        self.environmentIds = environmentIds
        self.projectId = projectId
        self.includeUpstream = includeUpstream
        self.query = query
        self.sigil = sigil
    }
}

public struct PullRequestFilterOptionItem: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { value }
    public let value: String
    public let label: String
    public let subtitle: String?
    public let color: String?
    public let avatarUrl: String?
    public let stateBadge: String?

    public init(
        value: String,
        label: String,
        subtitle: String? = nil,
        color: String? = nil,
        avatarUrl: String? = nil,
        stateBadge: String? = nil
    ) {
        self.value = value
        self.label = label
        self.subtitle = subtitle
        self.color = color
        self.avatarUrl = avatarUrl
        self.stateBadge = stateBadge
    }
}

public struct PullRequestFilterOptionsResult: Sendable, Equatable {
    public let items: [PullRequestFilterOptionItem]
    public let incomplete: Bool

    public init(items: [PullRequestFilterOptionItem], incomplete: Bool = false) {
        self.items = items
        self.incomplete = incomplete
    }
}

/// Wire result of `ClientFrame::PullRequestCheckLog` (`crates/goat2-contracts/src/subscribe/command_types.rs:255-259`).
public struct PullRequestCheckLogResult: Sendable, Equatable, Hashable, Codable {
    public let log: String?
    public let detail: String?

    public init(log: String? = nil, detail: String? = nil) {
        self.log = log
        self.detail = detail
    }
}

/// Optional capability protocol for clients that support fetching live CI check logs via `pull_request_check_log`.
public protocol PullRequestCheckLogLoading: Sendable {
    func loadPullRequestCheckLog(
        target: GoatPullRequestTarget,
        checkURL: String
    ) async throws -> PullRequestCheckLogResult
}
