import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import UniformTypeIdentifiers
import XCTest
@testable import GoatMobileiOSCore

/// A machine that takes a photo and a message only when the test lets it, and whose log the test writes.
@MainActor
final class HeldSendHost {
    /// Opens once; every waiter goes on.
    final class Gate: @unchecked Sendable {
        private let semaphore = DispatchSemaphore(value: 0)
        func open() { semaphore.signal() }
        func wait() {
            _ = semaphore.wait(timeout: .now() + 20)
            semaphore.signal()
        }
    }

    let host: SlowNetHost
    let log: PagedLog
    let upload = Gate(), answer = Gate()
    let vm: ThreadDetailViewModel

    init(_ lines: [[String: Any]] = [SlowNetHost.message(1, user: true), SlowNetHost.message(2)]) async throws {
        host = try await SlowNetHost()
        log = PagedLog(lines)
        let log = log, upload = upload, answer = answer
        host.bridge.inner.rpcStructuredResponder = { method, params in
            if method == "create_attachment_upload_url" {
                return (true, #"{"attachmentUpload":{"attachmentId":"up-1","relativeUrl":"/api/attachments/upload/tok_1"}}"#, nil, nil)
            }
            guard method == "send_input" else { return log.answer(method, params) }
            answer.wait()
            return (true, #"{"type":"accepted","inputId":"in-1"}"#, nil, nil)
        }
        host.bridge.inner.penHttpUploadHandler = { request in
            upload.wait()
            let name = URL(fileURLWithPath: request.sourcePath).lastPathComponent
            let image = (request.headers["Content-Type"] ?? "").hasPrefix("image/")
            return PenHttpUploadResponse(status: 200, body: LiveGoatCoreClientProjections.encodeJSON([
                "type": image ? "image" : "file", "id": "att-\(name)", "name": name, "mimeType": request.headers["Content-Type"] ?? "", "sizeBytes": 10,
            ]))
        }
        vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
    }

    /// The request ID the message left the phone with.
    var requestID: String? { host.bridge.inner.recordedRPCs.last { $0.method == "send_input" }?.clientRequestID }

    /// The machine's own copy of the message, in its log.
    func echo(_ text: String, attachments: [[String: Any]] = [], at: String = "2026-12-22T02:00:00Z", seq: Int = 50) {
        var line: [String: Any] = [
            "v": 1, "seq": seq, "type": "input.accepted", "at": at, "inputId": "in-1", "text": text, "mode": "auto",
            "clientRequestId": requestID ?? "",
        ]
        if !attachments.isEmpty { line["attachments"] = attachments }
        log.append([line])
    }

    func refresh() async {
        await vm.refreshFromPull()
        await vm.waitForLiveRefreshIdle()
    }

    var rows: [ThreadFeedRow] {
        guard let detail = vm.feedDetail else { return [] }
        return vm.feedState.rows(for: vm.feedState.resolved(for: detail, steerOrder: vm.turnControl.steerOrder))
    }

    /// The bubbles of this person below the two old messages.
    var sentRows: [ThreadFeedMessageRow] {
        rows.compactMap { row in
            guard case .message(let message) = row, message.message.item.role == .user, message.message.id != "m1" else { return nil }
            return message
        }
    }
}

/// Build 27: a message looks the same from the tap on Send until the machine's copy is on screen.
@MainActor
final class Build27SendTests: XCTestCase {
    private var directory = URL(fileURLWithPath: "/")

    override func setUp() async throws {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent("b27-send-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let made = directory
        addTeardownBlock { try? FileManager.default.removeItem(at: made) }
    }

    private func image(_ width: Int, _ height: Int, type: UTType = .png) throws -> Data {
        let context = try XCTUnwrap(CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
        ))
        context.setFillColor(CGColor(red: 0.2, green: 0.5, blue: 0.4, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let data = NSMutableData()
        let target = try XCTUnwrap(CGImageDestinationCreateWithData(data, type.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(target, try XCTUnwrap(context.makeImage()), nil)
        XCTAssertTrue(CGImageDestinationFinalize(target))
        return data as Data
    }

    private func item(_ name: String, _ mime: String, _ data: Data) throws -> ComposerAttachmentItem {
        let url = directory.appendingPathComponent(name)
        try data.write(to: url)
        return ComposerAttachmentItem(id: "local-\(name)", fileName: name, mimeType: mime, sizeLabel: "\(data.count) B", localURI: url.absoluteString)
    }

    private func photo(_ name: String = "0F1E2D3C.png") throws -> ComposerAttachmentItem { try item(name, "image/png", image(1_600, 1_200)) }

    private func send(_ text: String, _ files: [ComposerAttachmentItem], on held: HeldSendHost) -> Task<Bool, Never> {
        held.vm.draftText = text
        held.vm.stagedAttachments = files
        return Task {
            let sent = await held.vm.sendDraft()
            if !sent { XCTFail("not sent: \(held.vm.sendErrorMessage ?? "no reason")") }
            return sent
        }
    }

    // MARK: No file names

    func testAPhotoBeingSentShowsThePictureAndNoFileName() async throws {
        let held = try await HeldSendHost()
        let sending = send("Look at this", [try photo()], on: held)
        await eventually("the bubble shows") { !held.sentRows.isEmpty }
        let message = try XCTUnwrap(held.sentRows.first?.message.item)
        XCTAssertEqual(message.body, "Look at this")
        XCTAssertEqual(message.attachments.map(\.kind), [.image])
        let bytes = try XCTUnwrap(message.attachments.first?.localPreviewData, "the picture is there from the first frame")
        let source = try XCTUnwrap(CGImageSourceCreateWithData(bytes as CFData, nil))
        let picture = try XCTUnwrap(CGImageSourceCreateImageAtIndex(source, 0, nil))
        XCTAssertEqual(max(picture.width, picture.height), ThreadMessageAttachmentsView.attachmentMaxPixelDimension, "a small copy")
        XCTAssertEqual(Double(picture.width) / Double(picture.height), 4.0 / 3, accuracy: 0.01)
        held.upload.open()
        held.answer.open()
        _ = await sending.value
    }

    func testAQueuedPhotoShowsThePictureAndNoFileName() throws {
        let entry = OutboxMessageEntry(id: "outbox-1", threadID: "t", text: "Look at this", attachments: [try photo()], waitReason: .offline)
        let message = try XCTUnwrap(ThreadQueuedMessages.messages(for: [entry]).first)
        XCTAssertEqual(message.body, "Look at this")
        XCTAssertEqual(message.attachments.map(\.kind), [.image])
        XCTAssertEqual(message.attachments.map(\.id), entry.attachments.map(\.id))
    }

    func testAQueuedPhotoWithoutTextHasNoText() throws {
        let entry = OutboxMessageEntry(id: "outbox-1", threadID: "t", text: "", attachments: [try photo()], waitReason: .offline)
        XCTAssertEqual(ThreadQueuedMessages.messages(for: [entry]).first?.body, "")
    }

    func testTheDemoAlsoSendsThePictureWithoutItsName() async throws {
        let client = PreviewGoatCoreClient()
        let sent = try await client.sendMessage(threadID: "thr-ios-scaffold", text: "Look", attachments: [try photo()], configuration: nil)
        XCTAssertEqual(sent.body, "Look")
        XCTAssertEqual(sent.attachments.map(\.kind), [.image])
    }

    func testEveryPayloadKeepsItsBodyFromSendToEcho() async throws {
        let long = String(repeating: "A long line of text. ", count: 200).trimmingCharacters(in: .whitespaces)
        let pdf = Data("%PDF-1.4".utf8), film = Data(repeating: 1, count: 64)
        let payloads: [(String, String, [ComposerAttachmentItem])] = [
            ("photo", "Look", [try photo("a.png")]),
            ("two photos", "Look", [try photo("a.png"), try photo("b.png")]),
            ("PDF", "Read", [try item("c.pdf", "application/pdf", pdf)]),
            ("video", "Watch", [try item("d.mp4", "video/mp4", film)]),
            ("HEIC", "Look", [try item("e.heic", "image/heic", image(400, 300, type: .heic))]),
            ("photo without text", "", [try photo("a.png")]),
            ("mention", "Ask @src/main.swift about it", []),
            ("long text", long, []),
        ]
        for (name, text, files) in payloads {
            let held = try await HeldSendHost()
            let sending = send(text, files, on: held)
            await eventually("\(name): the bubble shows") { !held.sentRows.isEmpty }
            let first = try XCTUnwrap(held.sentRows.first?.message.item)
            XCTAssertEqual(first.body, text, name)
            XCTAssertEqual(first.attachments.count, files.count, name)
            held.upload.open()
            held.answer.open()
            _ = await sending.value
            XCTAssertEqual(held.sentRows.map(\.message.item.body), [first.body], "\(name), confirmed")
            XCTAssertEqual(held.sentRows.first?.message.item.attachments.map(\.kind), first.attachments.map(\.kind), name)
        }
    }

    // MARK: One bubble, in one place

    func testTheHostsEchoBeforeTheAnswerShowsOneBubble() async throws {
        let held = try await HeldSendHost()
        let sending = send("Look at this", [try photo("a.png")], on: held)
        await eventually("the bubble shows") { !held.sentRows.isEmpty }
        held.upload.open()
        await eventually("the message left") { held.requestID != nil }
        // The host renamed the photo and gave it another size, as it does with HEIC.
        held.echo("Look at this", attachments: [["type": "image", "id": "att-host", "name": "a.jpg", "mimeType": "image/jpeg", "sizeBytes": 999]])
        await held.refresh()
        XCTAssertEqual(held.sentRows.count, 1, "the echo takes the place of the bubble")
        XCTAssertEqual(held.sentRows.first?.message.id, "in-1")
        XCTAssertNotNil(held.sentRows.first?.message.item.attachments.first?.localPreviewData, "with the picture it had")
        held.answer.open()
        _ = await sending.value
        XCTAssertEqual(held.sentRows.count, 1, "the answer adds none")
        XCTAssertEqual(held.sentRows.first?.message.item.attachments.first?.id, "att-host")
        await held.refresh()
        XCTAssertEqual(held.sentRows.count, 1)
    }

    func testAPhoneClockFiveMinutesBehindDoesNotMoveTheSentBubble() async throws {
        let ahead = ISO8601DateFormatter().string(from: Date().addingTimeInterval(300))
        var newest = SlowNetHost.message(2)
        newest["at"] = ahead
        let held = try await HeldSendHost([SlowNetHost.message(1, user: true), newest])
        held.answer.open()
        let sent = await send("And then?", [], on: held).value
        XCTAssertTrue(sent)
        let messages = held.rows.compactMap { row -> String? in if case .message(let message) = row { message.message.item.body } else { nil } }
        XCTAssertEqual(messages.last, "And then?", "the confirmed copy stays at the end until the machine's copy comes")
    }

    func testTheRowIDStaysTheSameFromSendToEcho() async throws {
        let held = try await HeldSendHost()
        let sending = send("Hello", [], on: held)
        await eventually("the bubble shows") { !held.sentRows.isEmpty }
        let first = try XCTUnwrap(held.sentRows.first?.id)
        await eventually("the message left") { held.requestID != nil }
        held.answer.open()
        _ = await sending.value
        XCTAssertEqual(held.sentRows.map(\.id), [first], "confirmed")
        held.echo("Hello")
        await held.refresh()
        XCTAssertEqual(held.sentRows.map(\.id), [first], "the machine's copy")
        XCTAssertEqual(held.sentRows.first?.message.id, "in-1", "edit and rewind still name the machine's message")
    }

    /// Without its file, a photo whose echo has not come yet could not be opened or read again.
    func testTheLocalCopyStaysUntilTheEcho() async throws {
        let held = try await HeldSendHost()
        let file = try photo("a.png"), url = try XCTUnwrap(URL(string: file.localURI))
        held.vm.ownedStagedFileURLsByID[file.id] = url
        held.upload.open()
        held.answer.open()
        _ = await send("Look", [file], on: held).value
        await held.vm.waitForPendingAttachmentCleanup()
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path), "the answer alone does not remove it")
        held.echo("Look", attachments: [["type": "image", "id": "att-a.png", "name": "a.png", "mimeType": "image/png", "sizeBytes": 10]])
        await held.refresh()
        await held.vm.waitForPendingAttachmentCleanup()
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path), "the echo does")
    }

    // MARK: Messages that wait

    func testAMessageWhoseAnswerGotLostKeepsItsRowUntilItIsSentAgain() async throws {
        let held = try await HeldSendHost(), file = try photo("a.png"), url = try XCTUnwrap(URL(string: file.localURI))
        held.vm.ownedStagedFileURLsByID[file.id] = url
        let answer = held.host.bridge.inner.rpcStructuredResponder, lost = SendableBox(true)
        held.host.bridge.inner.rpcStructuredResponder = { method, params in
            if method == "send_input", lost.value { return (false, nil, nil, "RPC 'send_input' timed out after 10 s") }
            return answer?(method, params) ?? (true, "{}", nil, nil)
        }
        let sending = send("Look", [file], on: held)
        await eventually("the bubble shows") { !held.sentRows.isEmpty }
        let row = try XCTUnwrap(held.sentRows.first?.id)
        held.upload.open()
        held.answer.open()
        _ = await sending.value
        let entry = try XCTUnwrap(held.vm.outboxEntries.first, "it waits")
        XCTAssertEqual(held.sentRows.map(\.id), [row], "waiting")
        lost.value = false
        await held.vm.retryOutboxEntry(id: entry.id)
        XCTAssertNil(held.vm.sendErrorMessage)
        XCTAssertEqual(held.sentRows.map(\.id), [row], "sent again")
        await held.vm.waitForPendingAttachmentCleanup()
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path), "the bubble still reads it")
        held.echo("Look", attachments: [["type": "image", "id": "att-a.png", "name": "a.png", "mimeType": "image/png", "sizeBytes": 10]])
        await held.refresh()
        XCTAssertEqual(held.sentRows.map(\.id), [row], "the machine's copy")
        await held.vm.waitForPendingAttachmentCleanup()
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
    }

    /// Making small copies of large photos takes a moment. If the app ends then, the draft still holds the message.
    func testTheSavedDraftStaysWhileThePicturesAreMade() async throws {
        let store = ComposerDraftStore(fileURL: directory.appendingPathComponent("drafts/drafts.json"), scheduler: ManualDraftScheduler().schedule)
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: TestGoatCoreClient(), draftStore: store)
        await vm.load()
        vm.stagedAttachments = [try item("large.png", "image/png", image(6_000, 4_000))]
        vm.draftText = "Look at this"
        let sending = Task { await vm.sendDraft() }
        await eventually("Send was tapped") { vm.draftText.isEmpty }
        XCTAssertFalse(vm.messages.contains { $0.body == "Look at this" }, "the pictures are still being made")
        XCTAssertEqual(store.draft(for: vm.draftKey)?.text, "Look at this")
        let sent = await sending.value
        XCTAssertTrue(sent)
        XCTAssertNil(store.draft(for: vm.draftKey), "the message is out")
        XCTAssertTrue(vm.messages.contains { $0.body == "Look at this" })
    }

    // MARK: Height

    func testASendingPhotoIsAsTallAsTheSentPhoto() async throws {
        let held = try await HeldSendHost()
        let sending = send("Look", [try item("tall.png", "image/png", image(900, 1_600))], on: held)
        await eventually("the bubble shows") { !held.sentRows.isEmpty }
        let before = try XCTUnwrap(held.sentRows.first?.message.item.attachments)
        held.upload.open()
        held.answer.open()
        _ = await sending.value
        let after = try XCTUnwrap(held.sentRows.first?.message.item.attachments)
        for scheme in [ColorScheme.light, .dark] {
            func height(_ attachments: [ThreadMessageAttachment]) throws -> Int {
                let view = ThreadMessageAttachmentsView(attachments: attachments).frame(width: 393)
                    .environment(\.goatPalette, scheme == .dark ? .dark : .light).environment(\.colorScheme, scheme)
                return try XCTUnwrap(ImageRenderer(content: view).cgImage).height
            }
            let sendingHeight = try height(before)
            XCTAssertGreaterThan(sendingHeight, 100)
            XCTAssertEqual(sendingHeight, try height(after))
        }
    }
}
