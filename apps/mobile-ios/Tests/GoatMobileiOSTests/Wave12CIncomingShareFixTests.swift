import Foundation
import XCTest
@testable import GoatMobileiOSCore

actor ReservationGateStore: IncomingShareStore {
    var drafts = [IncomingShareDraft(id: "share", createdAtMs: 1, text: "text")]
    var writes = 0
    var gate: CheckedContinuation<Void, Never>?
    var entered: CheckedContinuation<Void, Never>?
    func load() async throws -> [IncomingShareDraft] { drafts }
    func write(_ draft: IncomingShareDraft) async throws {
        writes += 1
        if writes == 1 {
            await withCheckedContinuation { continuation in
                gate = continuation
                entered?.resume()
                entered = nil
            }
        }
        drafts = [draft]
    }
    func remove(id: String) async throws { drafts.removeAll { $0.id == id } }
    func waitForWrite() async {
        if gate != nil { return }
        await withCheckedContinuation { entered = $0 }
    }
    func resumeWrite() { gate?.resume(); gate = nil }
}

final class Wave12CIncomingShareFixTests: XCTestCase {
    @MainActor func testPayloadReferencesPersist() async throws {
        let store = GateShareStore()
        let native = RecNative([
            IncomingSharePayload(shareType: .image, value: "file:///shared/image.png", sizeBytes: 4),
            IncomingSharePayload(shareType: .file, value: "file:///shared/file.txt", sizeBytes: 5),
        ])
        let reader = ShareReaderFake()
        await reader.setBase64("file:///shared/image.png", "QUJD")
        let vm = IncomingShareInboxViewModel(store: store, nativeSource: native, fileReader: reader)
        await vm.refresh(ingestNative: true)
        let drafts = try await store.load()
        // RN incoming-share-model.ts:369-376, :435-445: the file keeps its URI (no copy step here), the image its bytes.
        let attachments = drafts.first?.attachments ?? []
        XCTAssertEqual(attachments.first { $0.type == "image" }?.dataURL, "data:image/png;base64,QUJD")
        XCTAssertEqual(attachments.first { $0.type == "file" }?.fileURI, "file:///shared/file.txt")
        let cleared = await native.clearCount
        XCTAssertEqual(cleared, 1)
    }

    @MainActor func testConcurrentReservations() async throws {
        let store = ReservationGateStore()
        let vm = IncomingShareInboxViewModel(store: store, nativeSource: RecNative(), fileReader: ShareReaderFake())
        await vm.refresh(ingestNative: false)
        let a = IncomingShareDestination(environmentId: "env", projectId: "a")
        let b = IncomingShareDestination(environmentId: "env", projectId: "b")
        let first = Task { @MainActor in try await vm.reserve(id: "share", destination: a) }
        await store.waitForWrite()
        var second: Task<Void, any Error>?
        await withCheckedContinuation { (started: CheckedContinuation<Void, Never>) in
            second = Task { @MainActor in
                started.resume()
                try await vm.reserve(id: "share", destination: b)
            }
        }
        await store.resumeWrite()
        try await first.value
        do {
            guard let second else { return XCTFail("second reservation did not start") }
            try await second.value
            XCTFail("second reservation succeeded")
        } catch {
            XCTAssertEqual(error.localizedDescription, "The shared content is already reserved for another project draft.")
        }
        let writes = await store.writes
        XCTAssertEqual(writes, 1)
    }
}
