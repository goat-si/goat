import Foundation

// MARK: - PR Candidate Pickers, Workflow Runs & Deployments Models (U-P0-4, U-P1-2)

public struct PullRequestAssigneeCandidateItem: Identifiable, Sendable, Equatable, Hashable, Codable {
    public let id: String
    public let login: String
    public let name: String?
    public let avatarUrl: String?
    public let isAssigned: Bool

    public init(
        id: String,
        login: String,
        name: String? = nil,
        avatarUrl: String? = nil,
        isAssigned: Bool = false
    ) {
        self.id = id
        self.login = login
        self.name = name
        self.avatarUrl = avatarUrl
        self.isAssigned = isAssigned
    }
}

public struct PullRequestAssigneeCandidatesResult: Sendable, Equatable {
    public let candidates: [PullRequestAssigneeCandidateItem]
    public let truncated: Bool

    public init(candidates: [PullRequestAssigneeCandidateItem], truncated: Bool = false) {
        self.candidates = candidates
        self.truncated = truncated
    }
}

public struct PullRequestMilestoneCandidateItem: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: Int { number }
    public let number: Int
    public let title: String
    public let description: String?
    public let dueOn: String?
    public let isCurrent: Bool

    public init(
        number: Int,
        title: String,
        description: String? = nil,
        dueOn: String? = nil,
        isCurrent: Bool = false
    ) {
        self.number = number
        self.title = title
        self.description = description
        self.dueOn = dueOn
        self.isCurrent = isCurrent
    }
}

public struct PullRequestMilestoneCandidatesResult: Sendable, Equatable {
    public let candidates: [PullRequestMilestoneCandidateItem]
    public let truncated: Bool

    public init(candidates: [PullRequestMilestoneCandidateItem], truncated: Bool = false) {
        self.candidates = candidates
        self.truncated = truncated
    }
}

public struct PullRequestBaseCandidatesResult: Sendable, Equatable {
    public let branches: [String]
    public let truncated: Bool

    public init(branches: [String], truncated: Bool = false) {
        self.branches = branches
        self.truncated = truncated
    }
}

public struct PullRequestWorkflowRunItem: Identifiable, Sendable, Equatable, Hashable, Codable {
    public let id: UInt64
    public let name: String
    public let runNumber: Int
    public let attempt: Int
    public let status: String
    public let conclusion: String?
    public let event: String
    public let startedAt: String?
    public let updatedAt: String?
    public let url: String?

    public init(
        id: UInt64,
        name: String,
        runNumber: Int,
        attempt: Int = 1,
        status: String,
        conclusion: String? = nil,
        event: String = "pull_request",
        startedAt: String? = nil,
        updatedAt: String? = nil,
        url: String? = nil
    ) {
        self.id = id
        self.name = name
        self.runNumber = runNumber
        self.attempt = attempt
        self.status = status
        self.conclusion = conclusion
        self.event = event
        self.startedAt = startedAt
        self.updatedAt = updatedAt
        self.url = url
    }

    public var isInProgress: Bool {
        let lower = status.lowercased()
        return lower == "in_progress" || lower == "queued" || lower == "waiting" || lower == "pending"
    }
}

public struct PullRequestWorkflowJobItem: Identifiable, Sendable, Equatable, Hashable, Codable {
    public let id: UInt64
    public let name: String
    public let status: String
    public let conclusion: String?
    public let startedAt: String?
    public let completedAt: String?

    public init(
        id: UInt64,
        name: String,
        status: String,
        conclusion: String? = nil,
        startedAt: String? = nil,
        completedAt: String? = nil
    ) {
        self.id = id
        self.name = name
        self.status = status
        self.conclusion = conclusion
        self.startedAt = startedAt
        self.completedAt = completedAt
    }
}

public struct PullRequestDispatchWorkflowInputItem: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { name }
    public let name: String
    public let description: String
    public let kind: String
    public let required: Bool
    public let defaultValue: String?
    public let options: [String]?

    public init(
        name: String,
        description: String,
        kind: String,
        required: Bool,
        defaultValue: String? = nil,
        options: [String]? = nil
    ) {
        self.name = name
        self.description = description
        self.kind = kind
        self.required = required
        self.defaultValue = defaultValue
        self.options = options
    }
}

public struct PullRequestDispatchWorkflowItem: Identifiable, Sendable, Equatable, Hashable, Codable {
    public let id: UInt64
    public let name: String
    public let inputs: [PullRequestDispatchWorkflowInputItem]

    public init(id: UInt64, name: String, inputs: [PullRequestDispatchWorkflowInputItem] = []) {
        self.id = id
        self.name = name
        self.inputs = inputs
    }
}

public struct PullRequestWorkflowRunsResult: Sendable, Equatable {
    public let runs: [PullRequestWorkflowRunItem]
    public let jobs: [PullRequestWorkflowJobItem]
    public let truncated: Bool
    public let workflows: [PullRequestDispatchWorkflowItem]

    public init(
        runs: [PullRequestWorkflowRunItem],
        jobs: [PullRequestWorkflowJobItem] = [],
        truncated: Bool = false,
        workflows: [PullRequestDispatchWorkflowItem] = []
    ) {
        self.runs = runs
        self.jobs = jobs
        self.truncated = truncated
        self.workflows = workflows
    }
}

public struct PullRequestDeploymentItem: Identifiable, Sendable, Equatable, Hashable, Codable {
    public let id: UInt64
    public let environment: String
    public let state: String?
    public let environmentUrl: String?

    public init(
        id: UInt64,
        environment: String,
        state: String? = nil,
        environmentUrl: String? = nil
    ) {
        self.id = id
        self.environment = environment
        self.state = state
        self.environmentUrl = environmentUrl
    }

    public var safeHttpsURL: URL? {
        guard let raw = environmentUrl?.trimmingCharacters(in: .whitespacesAndNewlines),
              let url = URL(string: raw),
              url.scheme?.lowercased() == "https",
              url.user == nil,
              url.password == nil else {
            return nil
        }
        return url
    }
}

public struct PullRequestDeploymentEnvironmentItem: Identifiable, Sendable, Equatable, Hashable, Codable {
    public let id: UInt64
    public let name: String

    public init(id: UInt64, name: String) {
        self.id = id
        self.name = name
    }
}

public struct PullRequestPendingDeploymentReviewItem: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: UInt64 { runId }
    public let runId: UInt64
    public let environments: [PullRequestDeploymentEnvironmentItem]
    public let canApprove: Bool

    public init(
        runId: UInt64,
        environments: [PullRequestDeploymentEnvironmentItem],
        canApprove: Bool
    ) {
        self.runId = runId
        self.environments = environments
        self.canApprove = canApprove
    }
}

public struct PullRequestDeploymentsResult: Sendable, Equatable {
    public let headSha: String
    public let deployments: [PullRequestDeploymentItem]
    public let pendingReviews: [PullRequestPendingDeploymentReviewItem]
    public let truncated: Bool

    public init(
        headSha: String,
        deployments: [PullRequestDeploymentItem],
        pendingReviews: [PullRequestPendingDeploymentReviewItem] = [],
        truncated: Bool = false
    ) {
        self.headSha = headSha
        self.deployments = deployments
        self.pendingReviews = pendingReviews
        self.truncated = truncated
    }
}

public struct PullRequestExtendedCapabilities: Sendable, Equatable {
    public let canEditAssignees: Bool
    public let canEditMilestone: Bool
    public let canEditBaseBranch: Bool
    public let supportsWorkflowRuns: Bool
    public let canCancelWorkflowRun: Bool
    public let canRerunFailedChecks: Bool
    public let canApproveDeployment: Bool
    public let canRejectDeployment: Bool
    public let currentAssignees: [PullRequestActor]
    public let currentMilestone: PullRequestMilestoneCandidateItem?

    public init(
        canEditAssignees: Bool = false,
        canEditMilestone: Bool = false,
        canEditBaseBranch: Bool = false,
        supportsWorkflowRuns: Bool = false,
        canCancelWorkflowRun: Bool = false,
        canRerunFailedChecks: Bool = false,
        canApproveDeployment: Bool = false,
        canRejectDeployment: Bool = false,
        currentAssignees: [PullRequestActor] = [],
        currentMilestone: PullRequestMilestoneCandidateItem? = nil
    ) {
        self.canEditAssignees = canEditAssignees
        self.canEditMilestone = canEditMilestone
        self.canEditBaseBranch = canEditBaseBranch
        self.supportsWorkflowRuns = supportsWorkflowRuns
        self.canCancelWorkflowRun = canCancelWorkflowRun
        self.canRerunFailedChecks = canRerunFailedChecks
        self.canApproveDeployment = canApproveDeployment
        self.canRejectDeployment = canRejectDeployment
        self.currentAssignees = currentAssignees
        self.currentMilestone = currentMilestone
    }
}

// MARK: - Protocol for Extended PR Operations

public protocol PullRequestExtendedOperationsProviding: Sendable {
    func loadPullRequestAssigneeCandidates(
        target: GoatPullRequestTarget,
        query: String?
    ) async throws -> PullRequestAssigneeCandidatesResult

    func setPullRequestAssignees(
        target: GoatPullRequestTarget,
        assignees: [String],
        assigned: Bool
    ) async throws

    func loadPullRequestBaseCandidates(
        target: GoatPullRequestTarget
    ) async throws -> PullRequestBaseCandidatesResult

    func updatePullRequestBaseBranch(
        target: GoatPullRequestTarget,
        baseRefName: String
    ) async throws -> PullRequestDetailRecord

    func loadPullRequestMilestoneCandidates(
        target: GoatPullRequestTarget,
        query: String?
    ) async throws -> PullRequestMilestoneCandidatesResult

    func setPullRequestMilestone(
        target: GoatPullRequestTarget,
        milestoneNumber: Int?
    ) async throws

    func loadPullRequestWorkflowRuns(
        target: GoatPullRequestTarget,
        runID: UInt64?,
        includeWorkflows: Bool
    ) async throws -> PullRequestWorkflowRunsResult

    func loadPullRequestDeployments(
        target: GoatPullRequestTarget
    ) async throws -> PullRequestDeploymentsResult

    func cancelPullRequestWorkflowRun(
        target: GoatPullRequestTarget,
        headSha: String,
        runID: UInt64
    ) async throws

    func rerunFailedPullRequestChecks(
        target: GoatPullRequestTarget,
        headSha: String
    ) async throws

    func runPullRequestForgeAction(target: GoatPullRequestTarget, action: PullRequestForgeAction) async throws

    func reviewPullRequestDeployment(
        target: GoatPullRequestTarget,
        headSha: String,
        runID: UInt64,
        environmentIDs: [UInt64],
        approve: Bool,
        message: String?
    ) async throws

    func loadPullRequestExtendedCapabilities(
        target: GoatPullRequestTarget
    ) async throws -> PullRequestExtendedCapabilities
}

// MARK: - EN / KO Localization

public enum PullRequestExtendedL10n {
    private static func pick(_ en: GoatL10nSourceText, ko: String, locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    public static func tabWorkflows(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Workflows", ko: "워크플로", locale: locale)
    }

    public static func tabDeployments(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Deployments", ko: "배포", locale: locale)
    }

    public static func issuesButton(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Issues", ko: "이슈", locale: locale)
    }

    public static func assigneesTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Assignees", ko: "담당자", locale: locale)
    }

    public static func milestoneTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Milestone", ko: "마일스톤", locale: locale)
    }

    public static func baseBranchTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Base branch", ko: "기준 브랜치", locale: locale)
    }

    public static func noneLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("None", ko: "없음", locale: locale)
    }

    public static func clearMilestone(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Clear milestone", ko: "마일스톤 해제", locale: locale)
    }

    public static func searchPlaceholder(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Search…", ko: "검색…", locale: locale)
    }

    public static func confirmBaseChangeTitle(branch: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Change base branch to \(branch)?", ko: "기준 브랜치를 \(branch)(으)로 변경할까요?", locale: locale)
    }

    public static func confirmBaseChangeAction(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Change base", ko: "브랜치 변경", locale: locale)
    }

    public static func noCandidates(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("No matching candidates.", ko: "일치하는 항목이 없어요.", locale: locale)
    }

    public static func truncatedHint(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Showing partial results. Refine your search.", ko: "일부 결과만 표시해요. 검색어를 입력해 좁혀 보세요.", locale: locale)
    }

    public static func workflowRunsEmpty(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("No workflow runs for this pull request.", ko: "이 PR에 대한 워크플로 실행이 없어요.", locale: locale)
    }

    public static func cancelRun(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Cancel run", ko: "실행 취소", locale: locale)
    }

    public static func rerunFailed(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Re-run failed checks", ko: "실패한 검사 다시 실행", locale: locale)
    }

    public static func jobsSection(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Jobs", ko: "작업", locale: locale)
    }

    public static func deploymentsEmpty(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("No deployments recorded for this head commit.", ko: "이 커밋에 기록된 배포가 없어요.", locale: locale)
    }

    public static func pendingReviewsTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Pending deployment reviews", ko: "대기 중인 배포 승인", locale: locale)
    }

    public static func approve(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Approve", ko: "승인", locale: locale)
    }

    public static func reject(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Reject", ko: "거부", locale: locale)
    }

    public static func reviewCommentPlaceholder(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Optional comment", ko: "선택 댓글", locale: locale)
    }

    public static func openEnvironment(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Open environment", ko: "환경 열기", locale: locale)
    }

    public static func openRun(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Open run", ko: "실행 열기", locale: locale)
    }

    public static func deploymentStatus(_ state: String?, locale: Locale = GoatL10n.activeLocale) -> String {
        switch state?.lowercased() {
        case "success": return pick("Success", ko: "성공", locale: locale)
        case "failure": return pick("Failure", ko: "실패", locale: locale)
        case "error": return pick("Error", ko: "오류", locale: locale)
        case "in_progress": return pick("In progress", ko: "진행 중", locale: locale)
        case "pending": return pick("Pending", ko: "대기 중", locale: locale)
        case "queued": return pick("Queued", ko: "대기열", locale: locale)
        case "inactive": return pick("Inactive", ko: "비활성", locale: locale)
        case nil: return pick("Waiting", ko: "대기 중", locale: locale)
        case let other?: return other
        }
    }

    /// The state of a workflow run or job. English keeps the provider's own word.
    static func runState(_ state: String, locale: Locale) -> String {
        guard GoatSupportedLocale.resolve(from: locale) != .en else { return state }
        switch state.lowercased() {
        case "completed": return GoatL10n.sourceText("Completed", locale: locale)
        case "cancelled": return GoatL10n.sourceText("Cancelled", locale: locale)
        case "skipped": return GoatL10n.sourceText("Skipped", locale: locale)
        case "neutral": return GoatL10n.sourceText("Neutral", locale: locale)
        case "timed_out": return GoatL10n.sourceText("Timed out", locale: locale)
        case "action_required": return GoatL10n.sourceText("Action required", locale: locale)
        case "waiting": return deploymentStatus(nil, locale: locale)
        default: return deploymentStatus(state, locale: locale)
        }
    }
}
