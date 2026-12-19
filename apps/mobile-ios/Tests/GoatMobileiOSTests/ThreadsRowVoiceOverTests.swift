import XCTest
@testable import GoatMobileiOSCore

/// P11O-08: RN's row VoiceOver label is the title, the status word, the time and the queued note
/// (`thread-list-v2-label.ts:6-21`, `thread-list-v2-items.tsx:538-555`), and a row reads as unread only while its
/// status is ready (`thread-list-v2-items.tsx:481-482`).
final class ThreadsRowVoiceOverTests: XCTestCase {
    private func row(status: ThreadListStatus, unread: Int = 0, pinned: Bool = false,
                     lifecycle: ThreadListLifecycle = ThreadListLifecycle(), variant: ThreadListRowVariant = .card,
                     snoozed: Bool = false) -> ThreadListRowModel {
        let thread = ThreadSummary(id: "t", title: "Keychain Cutover Contract", projectName: "p1", machineName: "mac-studio",
                                   previewText: "", runState: .idle, unreadCount: unread, isPinned: pinned,
                                   machineID: "mac-studio", status: status, projectID: "p1",
                                   projectWorkspaceRoot: "/Users/j/dev/goat")
        return ThreadListRowModel(thread: thread, lifecycle: lifecycle, variant: variant, snoozed: snoozed, pinned: pinned,
                                  canMoveUp: false, canMoveDown: false)
    }

    func testTheLabelNamesNeitherTheMachineNorTheProject() {
        XCTAssertEqual(ThreadRowVoiceOver.label(row(status: .ready), timeLabel: "4d"), "Keychain Cutover Contract, 4d")
        XCTAssertEqual(ThreadRowVoiceOver.label(row(status: .ready, pinned: true), timeLabel: "4d"),
                       "Keychain Cutover Contract, 4d", "RN's label carries no Pinned either")
    }

    func testAReadyRowTheLifecycleHoldsWaitingShowsAndSaysWaiting() {
        let waiting = row(status: .ready, lifecycle: ThreadListLifecycle(isWaiting: true))
        XCTAssertEqual(ThreadRowVoiceOver.status(waiting), .waiting)
        XCTAssertEqual(ThreadRowVoiceOver.label(waiting, timeLabel: "3m"), "Keychain Cutover Contract, Waiting")
    }

    func testUnreadIsOnlyAReadyRow() {
        XCTAssertTrue(ThreadRowVoiceOver.isUnread(row(status: .ready, unread: 2)))
        XCTAssertEqual(ThreadRowVoiceOver.label(row(status: .ready, unread: 2), timeLabel: "3m"),
                       "Keychain Cutover Contract, Unread")
        let working = row(status: .working, unread: 2)
        XCTAssertFalse(ThreadRowVoiceOver.isUnread(working), "RN bolds only ready rows")
        XCTAssertEqual(ThreadRowVoiceOver.label(working, timeLabel: "3m"), "Keychain Cutover Contract, Working")
        XCTAssertFalse(ThreadRowVoiceOver.isUnread(row(status: .ready, unread: 1,
                                                       lifecycle: ThreadListLifecycle(isWaiting: true))))
    }

    func testAWokeReadyRowSaysWokeAndAQueuedSendIsNamed() {
        let woke = row(status: .ready, unread: 1, lifecycle: ThreadListLifecycle(isWoke: true, hasQueuedSend: true))
        XCTAssertEqual(ThreadRowVoiceOver.label(woke, timeLabel: "1h"),
                       "Keychain Cutover Contract, Woke, messages queued to send")
        let wokeWorking = row(status: .working, lifecycle: ThreadListLifecycle(isWoke: true))
        XCTAssertEqual(ThreadRowVoiceOver.label(wokeWorking, timeLabel: "1h"), "Keychain Cutover Contract, Working",
                       "RN shows Woke only on a ready row")
    }

    /// P12O2-09: RN's card rows carry a relative time only while ready, read and not woke; slim rows always; a snoozed
    /// row speaks its wake label (`threadListV2ListItems.ts:234-249,302-323`, `thread-list-v2-items.tsx:553`).
    func testACardShowsItsTimeOnlyWhileReadyAndRead() {
        for status in ThreadListStatus.allCases where status != .ready {
            // A failed run the person has seen reads as ready (P14B-09), so the failed card here is unseen.
            let card = row(status: status, unread: status == .failed ? 1 : 0)
            XCTAssertFalse(ThreadRowVoiceOver.showsRelativeTime(card), "\(status)")
            XCTAssertFalse(ThreadRowVoiceOver.label(card, timeLabel: "3m").hasSuffix(", 3m"), "\(status)")
        }
        XCTAssertTrue(ThreadRowVoiceOver.showsRelativeTime(row(status: .ready)))
        XCTAssertFalse(ThreadRowVoiceOver.showsRelativeTime(row(status: .ready, unread: 1)))
        XCTAssertFalse(ThreadRowVoiceOver.showsRelativeTime(row(status: .ready, lifecycle: ThreadListLifecycle(isWoke: true))))
        XCTAssertFalse(ThreadRowVoiceOver.showsRelativeTime(row(status: .ready, lifecycle: ThreadListLifecycle(isWaiting: true))))
    }

    func testASlimRowKeepsItsTimeAndASnoozedRowSpeaksItsWake() {
        let slim = row(status: .working, unread: 1, variant: .slim)
        XCTAssertTrue(ThreadRowVoiceOver.showsRelativeTime(slim))
        XCTAssertEqual(ThreadRowVoiceOver.label(slim, timeLabel: "3m"), "Keychain Cutover Contract, Working, 3m")
        let snoozed = row(status: .ready, variant: .slim, snoozed: true)
        XCTAssertEqual(ThreadRowVoiceOver.label(snoozed, timeLabel: "3m", snoozeWakeLabel: "2h"),
                       "Keychain Cutover Contract, 2h")
        let snoozedAsking = row(status: .input, snoozed: true)
        XCTAssertEqual(ThreadRowVoiceOver.label(snoozedAsking, timeLabel: "3m", snoozeWakeLabel: "2h"),
                       "Keychain Cutover Contract, Input, 2h", "RN speaks the wake label of any snoozed row")
    }

    /// P14B-09: RN `resolveThreadListRowStatus` shows a failed run the person has seen as ready, with its time
    /// (`threadListPriority.ts:86-94`, `thread-list-v2-items.tsx:480,484`).
    func testAReadFailedRowReadsAsReady() {
        let read = row(status: .failed)
        XCTAssertEqual(ThreadRowVoiceOver.status(read), .ready)
        XCTAssertTrue(ThreadRowVoiceOver.showsRelativeTime(read))
        XCTAssertEqual(ThreadRowVoiceOver.label(read, timeLabel: "1h"), "Keychain Cutover Contract, 1h")
        let unseen = row(status: .failed, unread: 1)
        XCTAssertEqual(ThreadRowVoiceOver.status(unseen), .failed)
        XCTAssertEqual(ThreadRowVoiceOver.label(unseen, timeLabel: "1h"), "Keychain Cutover Contract, Failed")
        XCTAssertEqual(ThreadRowVoiceOver.status(row(status: .limited)), .limited, "RN keeps a usage limit")
    }
}
