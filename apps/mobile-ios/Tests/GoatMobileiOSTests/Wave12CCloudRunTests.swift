import XCTest
@testable import GoatMobileiOSCore

final class Wave12CCloudRunTests: XCTestCase {
    func testFormatCloudRunDurationMatchesClientTiming() {
        XCTAssertEqual(formatCloudRunDuration(0), "1ms")
        XCTAssertEqual(formatCloudRunDuration(-5), "0ms")
        XCTAssertEqual(formatCloudRunDuration(999.6), "1000ms")
        XCTAssertEqual(formatCloudRunDuration(1500), "1.5s")
        XCTAssertEqual(formatCloudRunDuration(9950), "10s")
        XCTAssertEqual(formatCloudRunDuration(59_500), "1m 0s")
        XCTAssertEqual(formatCloudRunDuration(3_600_000), "1h")
        XCTAssertEqual(formatCloudRunDuration(3_661_000), "1h 1m 1s")
    }

    func testCloudRunQueuedUsesRequestedStartAndNoRetry() throws {
        let queued = cloudInput(runs: [runRecord("run-q", 1, .queued, requested: 1_000, text: "hello")])
        let card = try XCTUnwrap(presentCloudRunCard(queued))
        XCTAssertEqual(card.phase, .running)
        XCTAssertEqual(card.startedAtMs, 1_000)
        XCTAssertNil(card.message)
        XCTAssertEqual(card.stages.map(\.status), [.running, .pending, .pending, .pending])
        XCTAssertFalse(card.canRetry)
    }

    func testSafeCloudRunURLDropsInsecureTaskLink() throws {
        let running = cloudInput(
            runs: [runRecord("run-r", 1, .running, requested: 1_000, started: 1_200)],
            task: CloudProviderTask(taskId: "t", acceptedAppRunId: "run-r", status: .running, progress: "  40%  ", taskUrl: "http://insecure.example/task")
        )
        let card = try XCTUnwrap(presentCloudRunCard(running))
        XCTAssertEqual(card.phase, .running)
        XCTAssertEqual(card.startedAtMs, 1_000)
        XCTAssertEqual(card.stages.first { $0.id == .run }?.detail, "40%")
        XCTAssertNil(card.taskUrl)
    }

    func testSafeCloudRunURLDropsUserinfoOnSucceededCard() throws {
        let done = cloudInput(
            driver: "claudeCloud",
            runs: [runRecord("run-d", 2, .completed, requested: 2_000, started: 2_100, completed: 5_000, text: "ship")],
            task: CloudProviderTask(taskId: "task", acceptedAppRunId: "run-d", status: .succeeded, taskUrl: "https://user:pw@claude.ai/task", prUrl: "https://github.com/acme/repo/pull/7")
        )
        let card = try XCTUnwrap(presentCloudRunCard(done))
        XCTAssertEqual(card.phase, .succeeded)
        XCTAssertNil(card.message)
        XCTAssertEqual(card.prUrl, "https://github.com/acme/repo/pull/7")
        XCTAssertNil(card.taskUrl)
        XCTAssertEqual(card.stages.first { $0.id == .result }?.label, "Pull request ready")
        XCTAssertTrue(cloudRunTitleLine(card).contains("\u{00B7}"))
        XCTAssertEqual(cloudRunActions(card).map(\.label), ["Open pull request"])
    }

    func testCloudRunFailedWithTextAndPermissionCanRetry() throws {
        let failed = failedInput()
        let card = try XCTUnwrap(presentCloudRunCard(failed))
        XCTAssertEqual(card.phase, .failed)
        XCTAssertEqual(card.message, "runner exited")
        XCTAssertEqual(card.startedAtMs, 6_000)
        XCTAssertEqual(card.endedAtMs, 7_000)
        XCTAssertTrue(card.canRetry)
        XCTAssertEqual(card.title, "Devin Cloud stopped with an error")
    }

    func testCloudRunFailedWithoutProviderPermissionCannotRetry() throws {
        var denied = failedInput()
        denied.id = "thr-denied"
        denied.retryAllowedByProvider = false
        XCTAssertEqual(presentCloudRunCard(denied)?.canRetry, false)
    }

    func testCloudRunBlankUserTextCannotRetry() throws {
        var blank = failedInput()
        blank.runs[0].userText = "   "
        XCTAssertEqual(presentCloudRunCard(blank)?.canRetry, false)
    }

    func testCloudRunOtherActiveRunCannotRetry() throws {
        var blocked = failedInput()
        blocked.runs.append(runRecord("run-live", 1, .running, requested: 1, started: 2, text: "still going"))
        XCTAssertEqual(presentCloudRunCard(blocked)?.canRetry, false)
    }

    func testCloudRunCancelledBeforeSend() {
        XCTAssertEqual(presentCloudRunCard(cloudInput(runs: [runRecord("run-c", 1, .cancelled, requested: 9, text: "stop")]))?.message, "Stopped before it was sent.")
    }

    func testCloudRunFailedWithoutStartCannotDescribeLaunch() {
        XCTAssertEqual(presentCloudRunCard(cloudInput(runs: [runRecord("run-u", 1, .failed, requested: 9)]))?.message, "The cloud run could not start.")
    }

    func testCloudRunRootErrorBeatsGenericStartFailure() {
        XCTAssertEqual(presentCloudRunCard(cloudInput(runs: [runRecord("run-root", 1, .failed, requested: 9)], root: "disk full"))?.message, "disk full")
    }

    func testCloudRunUnknownTaskOutcome() {
        let unknown = cloudInput(
            runs: [runRecord("run-k", 1, .running, requested: 1, started: 2)],
            task: CloudProviderTask(taskId: "t", acceptedAppRunId: "run-k", status: .unknown)
        )
        XCTAssertEqual(presentCloudRunCard(unknown)?.phase, .unknown)
        XCTAssertEqual(presentCloudRunCard(unknown)?.message, "Cloud submission outcome is unknown. Open the task before continuing.")
    }

    func testCloudRunNilWithoutProviderThread() {
        XCTAssertNil(presentCloudRunCard(cloudInput(provider: nil, runs: [runRecord("run", 1, .running, requested: 1)])))
    }

    func testCloudRunNilForUnknownDriverWithoutTask() {
        XCTAssertNil(presentCloudRunCard(cloudInput(driver: "local", runs: [runRecord("run", 1, .running, requested: 1)])))
    }

    func testCloudRunRegisteredTaskHasSingleStageAndNoRetry() throws {
        let registered = cloudInput(driver: "mystery", runs: [], task: CloudProviderTask(taskId: "ext", status: .succeeded, summary: "done", prUrl: "https://github.com/acme/repo/pull/9"))
        let card = try XCTUnwrap(presentCloudRunCard(registered))
        XCTAssertEqual(card.provider, "Cloud agent")
        XCTAssertEqual(card.stages.map(\.label), ["Run in the cloud"])
        XCTAssertFalse(card.canRetry)
        XCTAssertNil(card.startedAtMs)
    }

    @MainActor
    func testCloudRunRetrySkippedWhenProviderDenies() async throws {
        var denied = failedInput()
        denied.id = "thr-denied"
        denied.retryAllowedByProvider = false
        let runs = RecRuns([denied])
        let vm = CloudWorkspacesViewModel(accountClient: PreviewCloudAccountClient(), runClient: runs, now: { 0 })
        await vm.refresh()
        await vm.retry(threadID: "thr-denied")
        let retries = await runs.retries.count
        XCTAssertEqual(retries, 0)
    }

    @MainActor
    func testCloudRunRetryCallsClientWhenAllowed() async throws {
        let runs = RecRuns([failedInput()])
        let vm = CloudWorkspacesViewModel(accountClient: PreviewCloudAccountClient(), runClient: runs, now: { 0 })
        await vm.refresh()
        await vm.retry(threadID: "thr-failed")
        let retries = await runs.retries.count
        XCTAssertEqual(retries, 1)
    }

    @MainActor
    func testCloudRunOpenFailureShowsBrowserAlert() async {
        let runs = RecRuns([])
        await runs.setOpen(false)
        let vm = CloudWorkspacesViewModel(accountClient: PreviewCloudAccountClient(), runClient: runs, now: { 0 })
        await vm.openCloudLink("https://github.com/acme/repo/pull/7")
        XCTAssertEqual(vm.linkAlert?.title, "Could not open link")
        XCTAssertEqual(vm.linkAlert?.message, "Try opening the task from your browser.")
    }

    private func failedInput() -> CloudRunProjectionInput {
        cloudInput(
            id: "thr-failed",
            driver: "devinCloud",
            runs: [
                runRecord("run-f", 3, .failed, requested: 6_000, started: 6_200, completed: 7_000, text: "retry the migration"),
                runRecord("run-old", 1, .completed, requested: 1, started: 2, completed: 3, text: "old"),
            ],
            task: CloudProviderTask(taskId: "task-f", acceptedAppRunId: "run-f", status: .failed, error: "runner exited")
        )
    }
}
