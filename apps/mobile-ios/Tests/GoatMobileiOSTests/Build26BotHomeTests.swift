import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class Build26BotHomeTests: XCTestCase {
    // D2-NEW-11
    func testWorkRowUsesThreadKindAndOmitsMissingKind() {
        let coding = Self.thread(kind: "coding")
        let chore = Self.thread(kind: "general")
        let ordinary = Self.thread(kind: nil)

        XCTAssertEqual(GoatBotHomeWorkRowPresentation(coding).kindLabel, "Coding")
        XCTAssertEqual(GoatBotHomeWorkRowPresentation(chore).kindLabel, "Chore")
        XCTAssertNil(GoatBotHomeWorkRowPresentation(ordinary).kindLabel)
    }

    // D2-NEW-16
    func testWorkRowPresentsStatusTimeAndReadableFailure() {
        let failed = Self.thread(status: .failed, updatedAt: Date(timeIntervalSince1970: 1_735_689_600))
        let presentation = GoatBotHomeWorkRowPresentation(failed)

        XCTAssertEqual(presentation.statusLabel, "Failed")
        XCTAssertFalse(presentation.timeLabel.isEmpty)
        XCTAssertTrue(presentation.isFailed)
        XCTAssertTrue(presentation.accessibilityLabel.contains("Failed"))
    }

    // D2-NEW-17
    func testBotsRosterFollowsSharedMachinePickAndKeepsUnknownMachine() {
        let bots = [
            Self.bot(id: "goat-a", machineID: "machine-a"),
            Self.bot(id: "goat-b", machineID: "machine-b"),
            Self.bot(id: "goat-unknown", machineID: "machine-unknown"),
        ]

        XCTAssertEqual(BotsRosterScope.filtered(bots, selectedMachineID: nil).map(\.id), bots.map(\.id))
        XCTAssertEqual(BotsRosterScope.filtered(bots, selectedMachineID: "machine-b").map(\.id), ["goat-b"])
        XCTAssertEqual(BotsRosterScope.filtered(bots, selectedMachineID: "machine-unknown").map(\.id), ["goat-unknown"])
        let status = BotStatusLine.resolve(
            bots[1], isMain: true, now: Date(), machineNamesByID: ["machine-b": "Second computer"], includeMachineName: true
        )
        XCTAssertTrue(status.subtitle.contains("Second computer"))
    }

    // BO-16
    func testChatTabRenameUsesTrimmedTitleAndHostLength() {
        XCTAssertEqual(GoatBotChatTabRename.normalizedTitle("  Release review  "), "Release review")
        XCTAssertEqual(GoatBotChatTabRename.maxTitleCharacters, 200)
        XCTAssertEqual(GoatBotChatRenameValidation(for: String(repeating: "x", count: 201)), .tooLong)
        XCTAssertEqual(GoatBotChatRenameValidation(for: "   "), .empty)
        XCTAssertEqual(
            GoatBotChatTabRename.rpcParameters(threadID: "chat-1", title: " Release review "),
            ["threadId": "chat-1", "title": "Release review"]
        )
    }

    // D2-NEW-07
    func testBotAttachmentAdmissionUsesImageResizeLimitAndFileLimit() {
        XCTAssertEqual(
            GoatBotAttachmentAdmission.validate(byteCount: 11 * 1024 * 1024, mimeType: "image/jpeg", maxUploadBytes: 50 * 1024 * 1024),
            .imageRequiresResize
        )
        XCTAssertEqual(
            GoatBotAttachmentAdmission.validate(byteCount: 51 * 1024 * 1024, mimeType: "application/pdf", maxUploadBytes: 50 * 1024 * 1024),
            .fileTooLarge
        )
        XCTAssertEqual(
            GoatBotAttachmentAdmission.validate(byteCount: 1024, mimeType: "image/png", maxUploadBytes: 50 * 1024 * 1024),
            .allowed
        )
    }

    private static func thread(
        kind: String? = "coding",
        status: ThreadListStatus = .ready,
        updatedAt: Date? = Date(timeIntervalSince1970: 1_735_689_600)
    ) -> ThreadSummary {
        ThreadSummary(
            id: UUID().uuidString,
            title: "Work",
            projectName: "Project",
            machineName: "Studio",
            previewText: "Preview",
            runState: status.runState,
            unreadCount: 0,
            isPinned: false,
            machineID: "machine-a",
            status: status,
            updatedAt: updatedAt,
            botWorkKind: kind
        )
    }

    private static func bot(id: String, machineID: String) -> BotRosterItem {
        BotRosterItem(
            id: id,
            name: id,
            roleSummary: "",
            machineID: machineID,
            activityState: .idle,
            needsYou: false,
            unreadCount: 0,
            activeThreadID: nil
        )
    }
}

private func GoatBotChatRenameValidation(for title: String) -> GoatBotChatTabRenameValidation {
    GoatBotChatTabRename.validation(for: title)
}
