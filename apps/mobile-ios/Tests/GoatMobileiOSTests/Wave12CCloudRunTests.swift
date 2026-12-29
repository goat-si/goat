import XCTest
@testable import GoatMobileiOSCore

final class Wave12CCloudRunTests: XCTestCase {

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
