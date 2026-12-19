import Foundation
import XCTest
@testable import GoatMobileiOSCore

// Wave 12E-iOS test support: gated services, id sequence and shared fixtures.

final class Wave12EIDSequence: @unchecked Sendable {
    private let lock = NSLock()
    private var next = 0

    func make() -> String {
        lock.lock()
        defer { lock.unlock() }
        next += 1
        return "draft-\(next)"
    }
}

/// Wraps the preview service and can hold one submit, reply or resolve call open until the test releases it.
actor Wave12EGatedReviewService: PRInlineReviewService {
    enum Operation { case submit, reply, resolve }

    let inner: PreviewPRInlineReviewService
    private let gated: Operation?
    private var started: [Operation: Int] = [:]
    private var waiters: [CheckedContinuation<Bool, Never>] = []
    private var gate: CheckedContinuation<Void, Never>?
    private var released = false

    init(inner: PreviewPRInlineReviewService = PreviewPRInlineReviewService(), gating operation: Operation?) {
        self.inner = inner
        self.gated = operation
    }

    func calls(_ operation: Operation) -> Int { started[operation, default: 0] }

    /// True once the gated call is open; false after a bounded 5 s wait, so wrong code fails instead of hanging.
    func waitUntilGatedCallStarted() async -> Bool {
        if let gated, started[gated, default: 0] > 0 { return true }
        let timeout = Task { [weak self] in
            // discipline-allow: test-fixed-sleep 5 s upper bound only; the wait resumes on the gated call's continuation and this turns a hang into a failure
            try? await Task.sleep(for: .seconds(5))
            await self?.expireWaiters()
        }
        defer { timeout.cancel() }
        return await withCheckedContinuation { waiters.append($0) }
    }

    private func expireWaiters() {
        let pending = waiters
        waiters.removeAll()
        pending.forEach { $0.resume(returning: false) }
    }

    func release() {
        released = true
        gate?.resume()
        gate = nil
    }

    private func enter(_ operation: Operation) async {
        started[operation, default: 0] += 1
        guard operation == gated else { return }
        let pending = waiters
        waiters.removeAll()
        pending.forEach { $0.resume(returning: true) }
        if !released { await withCheckedContinuation { gate = $0 } }
    }

    func loadReviewContext(prID: String) async throws -> PRInlineReviewContext {
        try await inner.loadReviewContext(prID: prID)
    }

    func submitReview(prID: String, submission: PRReviewSubmission) async throws {
        await enter(.submit)
        try await inner.submitReview(prID: prID, submission: submission)
    }

    func replyToThread(prID: String, threadID: String, body: String) async throws -> ReviewThreadComment {
        await enter(.reply)
        return try await inner.replyToThread(prID: prID, threadID: threadID, body: body)
    }

    func setThreadResolved(prID: String, threadID: String, resolved: Bool) async throws -> ReviewThread {
        await enter(.resolve)
        return try await inner.setThreadResolved(prID: prID, threadID: threadID, resolved: resolved)
    }
}

/// Holds the first decision load open so a later load can finish first.
actor Wave12EGatedDecisionService: DecisionHistoryService {
    let inner: PreviewDecisionHistoryService
    private var calls = 0
    private var firstStarted: CheckedContinuation<Bool, Never>?
    private var hasFirstStarted = false
    private var gate: CheckedContinuation<Void, Never>?

    init(inner: PreviewDecisionHistoryService = PreviewDecisionHistoryService()) {
        self.inner = inner
    }

    /// Bounded like the review gate: false after 5 s without the first load.
    func waitUntilFirstLoadStarted() async -> Bool {
        if hasFirstStarted { return true }
        let timeout = Task { [weak self] in
            // discipline-allow: test-fixed-sleep 5 s upper bound only; the wait resumes when the first load starts and this turns a hang into a failure
            try? await Task.sleep(for: .seconds(5))
            await self?.expireFirstStarted()
        }
        defer { timeout.cancel() }
        return await withCheckedContinuation { firstStarted = $0 }
    }

    private func expireFirstStarted() {
        firstStarted?.resume(returning: false)
        firstStarted = nil
    }

    func releaseFirstLoad() {
        gate?.resume()
        gate = nil
    }

    func loadTargets() async -> DecisionHistoryTargets { await inner.loadTargets() }

    func loadDecisions(environmentID: String, includeClosed: Bool, limit: Int) async throws -> DecisionHistoryPage {
        calls += 1
        if calls == 1 {
            hasFirstStarted = true
            firstStarted?.resume(returning: true)
            firstStarted = nil
            await withCheckedContinuation { gate = $0 }
        }
        return try await inner.loadDecisions(environmentID: environmentID, includeClosed: includeClosed, limit: limit)
    }
}

/// Shared fixtures for the Wave 12E test classes.
protocol Wave12EFixtures {}

extension Wave12EFixtures {
    var samplePath: String { "apps/mobile-ios/Sources/Features/Inbox/InboxViewModel.swift" }
    var head: String { PreviewPRInlineReviewService.sampleHeadSHA }

    func line(_ kind: DiffLineKind, _ old: Int?, _ new: Int?, _ content: String) -> DiffLineItem {
        DiffLineItem(kind: kind, oldLine: old, newLine: new, content: content)
    }

    func target(_ lines: [DiffLineItem], _ start: Int, _ end: Int, path: String = "src/a.swift") -> ReviewLineTarget {
        ReviewLineTarget(sectionID: "git:branch-range", sectionTitle: "Changes", filePath: path, lines: lines, startIndex: start, endIndex: end)
    }

    func pending(_ id: String, head: String? = nil, position: ReviewPosition = .added(newLine: 43), body: String = "Nit") -> PendingReviewComment {
        PendingReviewComment(id: id, path: samplePath, position: position, headSHA: head ?? self.head, code: "code", body: body)
    }

    @MainActor
    func loadedReviewModel(
        service: any PRInlineReviewService = PreviewPRInlineReviewService(),
        draft: PendingReviewDraft = PendingReviewDraft()
    ) async -> PRInlineReviewViewModel {
        let ids = Wave12EIDSequence()
        let model = PRInlineReviewViewModel(prID: "pr-6472", service: service, draft: draft, makeID: { ids.make() })
        await model.load()
        return model
    }
}
