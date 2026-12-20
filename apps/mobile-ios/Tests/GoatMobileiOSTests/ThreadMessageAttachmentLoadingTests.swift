import Foundation
import XCTest
@testable import GoatMobileiOSCore

private actor ControlledAttachmentLoader: SentAttachmentLoading {
    private var continuation: CheckedContinuation<Data, any Error>?
    private var started: CheckedContinuation<Void, Never>?
    private var count = 0

    func loadSentAttachment(thread: GoatThreadRef, attachment: ThreadMessageAttachment) async throws -> Data {
        count += 1
        started?.resume()
        started = nil
        return try await withCheckedThrowingContinuation { continuation = $0 }
    }

    func waitForStart(_ expected: Int) async {
        if count >= expected { return }
        await withCheckedContinuation { started = $0 }
    }

    func finish(_ result: Result<Data, any Error>) {
        continuation?.resume(with: result)
        continuation = nil
    }
}

@MainActor
final class ThreadMessageAttachmentLoadingTests: XCTestCase {
    private let thread = GoatThreadRef(environmentId: "test", threadId: "thread")
    private let attachment = ThreadMessageAttachment(id: "image", kind: .image, name: "image.png", mimeType: "image/png", sizeBytes: 4)

    func testLoadingFailureAndRetrySuccess() async {
        let loader = ControlledAttachmentLoader()
        let model = SentAttachmentImageModel()
        let first = Task { await model.load(loader: loader, thread: thread, attachment: attachment) }
        await loader.waitForStart(1)
        XCTAssertEqual(model.state, .loading)
        await loader.finish(.failure(URLError(.cannotConnectToHost)))
        await first.value
        XCTAssertEqual(model.state, .failed)
        let retry = Task { await model.load(loader: loader, thread: thread, attachment: attachment) }
        await loader.waitForStart(2)
        XCTAssertEqual(model.state, .loading)
        let data = Data([1, 2, 3])
        await loader.finish(.success(data))
        await retry.value
        XCTAssertEqual(model.state, .loaded(data))
    }

    func testCancellationDoesNotPublishLateResult() async {
        let loader = ControlledAttachmentLoader()
        let model = SentAttachmentImageModel()
        let task = Task { await model.load(loader: loader, thread: thread, attachment: attachment) }
        await loader.waitForStart(1)
        task.cancel()
        await loader.finish(.success(Data([1])))
        await task.value
        XCTAssertEqual(model.state, .idle)
    }
}
