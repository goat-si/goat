import SwiftUI

// MARK: - Workflow Runs Tab Content (`pull_request_workflow_runs`, U-P0-4)

public struct PullRequestWorkflowRunsTabView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL

    public let target: GoatPullRequestTarget
    public let headSha: String
    public let canWrite: Bool
    public let refreshNonce: Int
    public let canDispatch: Bool
    public let client: any PullRequestExtendedOperationsProviding

    @State private var showsDispatch = false
    @State private var result: PullRequestWorkflowRunsResult?
    @State private var jobsByRunID: [UInt64: [PullRequestWorkflowJobItem]] = [:]
    @State private var loadingJobsRunIDs: Set<UInt64> = []
    @State private var jobErrorsByRunID: [UInt64: String] = [:]
    @State private var expandedRunID: UInt64?
    @State private var extendedCaps = PullRequestExtendedCapabilities()
    @State private var isLoading = false
    @State private var isMutating = false
    @State private var errorMessage: String?
    @State private var loadGeneration: UInt64 = 0

    public init(
        target: GoatPullRequestTarget,
        headSha: String,
        canWrite: Bool,
        refreshNonce: Int = 0,
        canDispatch: Bool = false,
        client: any PullRequestExtendedOperationsProviding
    ) {
        self.target = target
        self.headSha = headSha
        self.canDispatch = canDispatch
        self.canWrite = canWrite
        self.refreshNonce = refreshNonce
        self.client = client
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
            if let errorMessage, result != nil {
                Text(errorMessage)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.danger.color)
            }

            if canDispatch, !headSha.isEmpty, let workflows = result?.workflows, !workflows.isEmpty {
                GoatSecondaryButton(
                    ForgeText.runWorkflow.string(effectiveLocale), systemImage: "play", isFullWidth: true, isDisabled: isMutating
                ) {
                    showsDispatch = true
                }
                .sheet(isPresented: $showsDispatch) {
                    PullRequestDispatchWorkflowSheet(workflows: workflows, locale: effectiveLocale) { form in
                        try await client.runPullRequestForgeAction(target: target, action: .dispatchWorkflow(
                            headSha: headSha, workflowID: form.workflow.id, inputs: form.payload
                        ))
                        await load()
                    }
                    .environment(\.goatPalette, palette)
                }
            }

            if isLoading && result == nil {
                GoatLoadingSkeletonView(label: PullRequestExtendedL10n.tabWorkflows(locale: effectiveLocale), rowCount: 4)
            } else if let errorMessage, result == nil {
                GoatErrorStateView(
                    title: PullRequestExtendedL10n.tabWorkflows(locale: effectiveLocale),
                    message: errorMessage,
                    onRetry: { Task { await load() } }
                )
            } else if let result, result.runs.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    Text(PullRequestExtendedL10n.workflowRunsEmpty(locale: effectiveLocale))
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                    GoatSecondaryButton(GoatL10n.string(.actionRefresh, locale: effectiveLocale)) {
                        Task { await load() }
                    }
                }
                .padding(GoatTokens.Layout.cardPadding)
                .frame(maxWidth: .infinity, alignment: .leading)
                .goatCardStyle(palette)
            } else if let result {
                if canWrite && extendedCaps.canRerunFailedChecks && !headSha.isEmpty {
                    GoatSecondaryButton(
                        PullRequestExtendedL10n.rerunFailed(locale: effectiveLocale),
                        systemImage: "arrow.clockwise",
                        isFullWidth: true,
                        isDisabled: isMutating
                    ) {
                        Task { await rerunFailed() }
                    }
                }

                VStack(spacing: 0) {
                    ForEach(Array(result.runs.enumerated()), id: \.element.id) { idx, run in
                        if idx > 0 {
                            Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
                        }
                        workflowRunRow(run)
                    }
                }
                .goatCardStyle(palette)

                if result.truncated {
                    Text(PullRequestExtendedL10n.truncatedHint(locale: effectiveLocale))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
        }
        .task(id: "\(target.storageKey):\(refreshNonce)") {
            await load()
        }
    }

    private func workflowRunRow(_ run: PullRequestWorkflowRunItem) -> some View {
        let isExpanded = expandedRunID == run.id
        let visual = statusVisual(status: run.status, conclusion: run.conclusion)
        return VStack(alignment: .leading, spacing: 8) {
            Button {
                if isExpanded {
                    expandedRunID = nil
                } else {
                    expandedRunID = run.id
                    if jobsByRunID[run.id] == nil {
                        Task { await loadJobs(for: run.id) }
                    }
                }
            } label: {
                HStack(spacing: 10) {
                    Image(systemName: visual.symbol)
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(visual.tint)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(run.name)
                            .font(GoatTokens.Typography.rowTitle)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                        Text(verbatim: "#\(run.runNumber) · \(run.event) · \(PullRequestExtendedL10n.runState(run.conclusion ?? run.status, locale: effectiveLocale))")
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                    }
                    Spacer(minLength: 4)
                    Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if isExpanded {
                if loadingJobsRunIDs.contains(run.id) {
                    ProgressView().controlSize(.small)
                        .padding(.leading, 24)
                } else if let jobErr = jobErrorsByRunID[run.id] {
                    Text(jobErr)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.danger.color)
                        .padding(.leading, 24)
                } else if let jobs = jobsByRunID[run.id], !jobs.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(PullRequestExtendedL10n.jobsSection(locale: effectiveLocale))
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                        ForEach(jobs) { job in
                            let jobVisual = statusVisual(status: job.status, conclusion: job.conclusion)
                            HStack(spacing: 8) {
                                Image(systemName: jobVisual.symbol)
                                    .font(.system(size: 12, weight: .semibold))
                                    .foregroundStyle(jobVisual.tint)
                                Text(job.name)
                                    .font(GoatTokens.Typography.caption)
                                    .foregroundStyle(palette.foreground.color)
                                    .lineLimit(1)
                                Spacer(minLength: 4)
                                Text(PullRequestExtendedL10n.runState(job.conclusion ?? job.status, locale: effectiveLocale))
                                    .font(GoatTokens.Typography.badge)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                    }
                    .padding(.leading, 24)
                }

                HStack(spacing: 8) {
                    if run.isInProgress && canWrite && extendedCaps.canCancelWorkflowRun && !headSha.isEmpty {
                        GoatSecondaryButton(
                            PullRequestExtendedL10n.cancelRun(locale: effectiveLocale),
                            isDestructive: true,
                            isDisabled: isMutating
                        ) {
                            Task { await cancelRun(run.id) }
                        }
                    }
                    if let rawURL = run.url,
                       let url = URL(string: rawURL),
                       url.scheme?.lowercased() == "https",
                       url.user == nil,
                       url.password == nil {
                        GoatSecondaryButton(
                            PullRequestExtendedL10n.openRun(locale: effectiveLocale),
                            systemImage: "arrow.up.right"
                        ) {
                            openURL(url)
                        }
                    }
                }
                .padding(.leading, 24)
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
    }

    private func statusVisual(status: String, conclusion: String?) -> (symbol: String, tint: Color) {
        switch (conclusion ?? status).lowercased() {
        case "success":
            return ("checkmark.circle.fill", palette.statusOnline.color)
        case "failure", "timed_out":
            return ("xmark.circle.fill", palette.danger.color)
        case "in_progress", "queued", "waiting", "pending", "action_required":
            return ("clock.fill", palette.warning.color)
        default:
            return ("minus.circle", palette.iconMuted.color)
        }
    }

    private func load() async {
        loadGeneration &+= 1
        let gen = loadGeneration
        isLoading = true
        errorMessage = nil
        defer {
            if gen == loadGeneration { isLoading = false }
        }
        do {
            async let runsTask = client.loadPullRequestWorkflowRuns(target: target, runID: nil, includeWorkflows: true)
            async let capsTask: PullRequestExtendedCapabilities? = try? await client.loadPullRequestExtendedCapabilities(target: target)
            let loaded = try await runsTask
            guard gen == loadGeneration, !Task.isCancelled else { return }
            result = loaded
            jobsByRunID = [:]
            jobErrorsByRunID = [:]
            if let caps = await capsTask, gen == loadGeneration { extendedCaps = caps }
            if !loaded.jobs.isEmpty, loaded.runs.count == 1, let onlyRun = loaded.runs.first {
                jobsByRunID[onlyRun.id] = loaded.jobs
            }
        } catch {
            guard gen == loadGeneration, !Task.isCancelled else { return }
            errorMessage = PullRequestErrorText.message(error)
        }
    }

    private func loadJobs(for runID: UInt64) async {
        loadingJobsRunIDs.insert(runID)
        jobErrorsByRunID.removeValue(forKey: runID)
        defer { loadingJobsRunIDs.remove(runID) }
        do {
            let loaded = try await client.loadPullRequestWorkflowRuns(target: target, runID: runID, includeWorkflows: false)
            jobsByRunID[runID] = loaded.jobs
        } catch {
            jobErrorsByRunID[runID] = PullRequestErrorText.message(error)
        }
    }

    private func cancelRun(_ runID: UInt64) async {
        guard !isMutating else { return }
        isMutating = true
        errorMessage = nil
        defer { isMutating = false }
        do {
            try await client.cancelPullRequestWorkflowRun(target: target, headSha: headSha, runID: runID)
            await load()
        } catch {
            errorMessage = PullRequestErrorText.message(error)
        }
    }

    private func rerunFailed() async {
        guard !isMutating else { return }
        isMutating = true
        errorMessage = nil
        defer { isMutating = false }
        do {
            try await client.rerunFailedPullRequestChecks(target: target, headSha: headSha)
            await load()
        } catch {
            errorMessage = PullRequestErrorText.message(error)
        }
    }
}

// MARK: - Deployments Tab Content (`pull_request_deployments`, U-P0-4)

public struct PullRequestDeploymentsTabView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL

    public let target: GoatPullRequestTarget
    public let canWrite: Bool
    public let refreshNonce: Int
    public let client: any PullRequestExtendedOperationsProviding

    @State private var result: PullRequestDeploymentsResult?
    @State private var extendedCaps = PullRequestExtendedCapabilities()
    @State private var isLoading = false
    @State private var isMutating = false
    @State private var errorMessage: String?
    @State private var reviewErrorMessage: String?
    @State private var pendingReviewSelection: PendingReviewSelection?
    @State private var reviewComment = ""
    @State private var loadGeneration: UInt64 = 0

    private struct PendingReviewSelection: Identifiable {
        let runId: UInt64
        let environment: PullRequestDeploymentEnvironmentItem
        let approve: Bool
        var id: String { "\(runId):\(environment.id):\(approve)" }
    }

    public init(
        target: GoatPullRequestTarget,
        canWrite: Bool,
        refreshNonce: Int = 0,
        client: any PullRequestExtendedOperationsProviding
    ) {
        self.target = target
        self.canWrite = canWrite
        self.refreshNonce = refreshNonce
        self.client = client
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
            if let errorMessage, result != nil {
                Text(errorMessage)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.danger.color)
            }

            if isLoading && result == nil {
                GoatLoadingSkeletonView(label: PullRequestExtendedL10n.tabDeployments(locale: effectiveLocale), rowCount: 3)
            } else if let errorMessage, result == nil {
                GoatErrorStateView(
                    title: PullRequestExtendedL10n.tabDeployments(locale: effectiveLocale),
                    message: errorMessage,
                    onRetry: { Task { await load() } }
                )
            } else if let result {
                if result.deployments.isEmpty && result.pendingReviews.isEmpty {
                    VStack(alignment: .leading, spacing: 10) {
                        Text(PullRequestExtendedL10n.deploymentsEmpty(locale: effectiveLocale))
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(palette.foregroundMuted.color)
                        GoatSecondaryButton(GoatL10n.string(.actionRefresh, locale: effectiveLocale)) {
                            Task { await load() }
                        }
                    }
                    .padding(GoatTokens.Layout.cardPadding)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .goatCardStyle(palette)
                } else {
                    if !result.deployments.isEmpty {
                        VStack(spacing: 0) {
                            ForEach(Array(result.deployments.enumerated()), id: \.element.id) { idx, dep in
                                if idx > 0 {
                                    Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
                                }
                                deploymentRow(dep)
                            }
                        }
                        .goatCardStyle(palette)
                    }

                    if !result.pendingReviews.isEmpty {
                        let flatReviews: [(id: String, runId: UInt64, env: PullRequestDeploymentEnvironmentItem, canApprove: Bool)] = result.pendingReviews.flatMap { pending in
                            pending.environments.map { env in
                                (id: "\(pending.runId):\(env.id)", runId: pending.runId, env: env, canApprove: pending.canApprove)
                            }
                        }
                        VStack(alignment: .leading, spacing: 8) {
                            Text(PullRequestExtendedL10n.pendingReviewsTitle(locale: effectiveLocale))
                                .font(GoatTokens.Typography.sectionTitle)
                                .foregroundStyle(palette.foreground.color)
                            VStack(spacing: 0) {
                                ForEach(Array(flatReviews.enumerated()), id: \.element.id) { idx, row in
                                    if idx > 0 {
                                        Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
                                    }
                                    pendingReviewRow(runId: row.runId, environment: row.env, canApprove: row.canApprove)
                                }
                            }
                            .goatCardStyle(palette)
                        }
                    }
                }

                if result.truncated {
                    Text(PullRequestExtendedL10n.truncatedHint(locale: effectiveLocale))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
        }
        .sheet(item: $pendingReviewSelection) { selection in
            reviewConfirmationSheet(selection)
        }
        .task(id: "\(target.storageKey):\(refreshNonce)") {
            await load()
        }
    }

    private func deploymentRow(_ deployment: PullRequestDeploymentItem) -> some View {
        let visual = deploymentVisual(for: deployment.state)
        return HStack(spacing: 10) {
            Image(systemName: visual.symbol)
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(visual.tint)
            VStack(alignment: .leading, spacing: 2) {
                Text(deployment.environment)
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(PullRequestExtendedL10n.deploymentStatus(deployment.state, locale: effectiveLocale))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            Spacer(minLength: 4)
            if let url = deployment.safeHttpsURL {
                Button {
                    openURL(url)
                } label: {
                    Image(systemName: "arrow.up.right")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .frame(width: 32, height: 32)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(PullRequestExtendedL10n.openEnvironment(locale: effectiveLocale))
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
    }

    private func pendingReviewRow(
        runId: UInt64,
        environment: PullRequestDeploymentEnvironmentItem,
        canApprove: Bool
    ) -> some View {
        HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(environment.name)
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(GoatL10n.sourceText("Run #\(runId)", locale: effectiveLocale))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
            Spacer(minLength: 4)
            if canApprove && canWrite {
                if extendedCaps.canApproveDeployment {
                    GoatPrimaryButton(PullRequestExtendedL10n.approve(locale: effectiveLocale), isDisabled: isMutating) {
                        reviewComment = ""
                        reviewErrorMessage = nil
                        pendingReviewSelection = PendingReviewSelection(runId: runId, environment: environment, approve: true)
                    }
                }
                if extendedCaps.canRejectDeployment {
                    GoatSecondaryButton(PullRequestExtendedL10n.reject(locale: effectiveLocale), isDestructive: true, isDisabled: isMutating) {
                        reviewComment = ""
                        reviewErrorMessage = nil
                        pendingReviewSelection = PendingReviewSelection(runId: runId, environment: environment, approve: false)
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
    }

    private func reviewConfirmationSheet(_ selection: PendingReviewSelection) -> some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text(selection.environment.name)
                        .font(GoatTokens.Typography.sectionTitle)
                        .foregroundStyle(palette.foreground.color)
                    if let reviewErrorMessage {
                        Text(reviewErrorMessage)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                    }
                    TextField(
                        PullRequestExtendedL10n.reviewCommentPlaceholder(locale: effectiveLocale),
                        text: $reviewComment,
                        axis: .vertical
                    )
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(3...6)
                    .padding(12)
                    .goatCardStyle(palette)
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(
                selection.approve
                    ? PullRequestExtendedL10n.approve(locale: effectiveLocale)
                    : PullRequestExtendedL10n.reject(locale: effectiveLocale)
            )
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionCancel, locale: effectiveLocale)) {
                        pendingReviewSelection = nil
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(
                        selection.approve
                            ? PullRequestExtendedL10n.approve(locale: effectiveLocale)
                            : PullRequestExtendedL10n.reject(locale: effectiveLocale)
                    ) {
                        Task { await submitReview(selection) }
                    }
                    .disabled(isMutating)
                }
            }
        }
        #if os(iOS)
        .presentationDetents([.height(280), .large])
        .presentationDragIndicator(.visible)
        #endif
    }

    private func deploymentVisual(for state: String?) -> (symbol: String, tint: Color) {
        switch state?.lowercased() {
        case "success":
            return ("checkmark.circle.fill", palette.statusOnline.color)
        case "error", "failure":
            return ("xmark.circle.fill", palette.danger.color)
        case "in_progress", "pending", "queued", nil:
            return ("clock.fill", palette.warning.color)
        default:
            return ("minus.circle", palette.iconMuted.color)
        }
    }

    private func load() async {
        loadGeneration &+= 1
        let gen = loadGeneration
        isLoading = true
        errorMessage = nil
        defer {
            if gen == loadGeneration { isLoading = false }
        }
        do {
            async let deploymentsTask = client.loadPullRequestDeployments(target: target)
            async let capsTask: PullRequestExtendedCapabilities? = try? await client.loadPullRequestExtendedCapabilities(target: target)
            let loaded = try await deploymentsTask
            guard gen == loadGeneration, !Task.isCancelled else { return }
            result = loaded
            if let caps = await capsTask, gen == loadGeneration { extendedCaps = caps }
        } catch {
            guard gen == loadGeneration, !Task.isCancelled else { return }
            errorMessage = PullRequestErrorText.message(error)
        }
    }

    private func submitReview(_ selection: PendingReviewSelection) async {
        guard let headSha = result?.headSha, !headSha.isEmpty, !isMutating else { return }
        isMutating = true
        reviewErrorMessage = nil
        defer { isMutating = false }
        do {
            try await client.reviewPullRequestDeployment(
                target: target,
                headSha: headSha,
                runID: selection.runId,
                environmentIDs: [selection.environment.id],
                approve: selection.approve,
                message: reviewComment.isEmpty ? nil : reviewComment
            )
            pendingReviewSelection = nil
            await load()
        } catch {
            reviewErrorMessage = PullRequestErrorText.message(error)
        }
    }
}
