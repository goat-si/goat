import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

public struct PenHttpUploadRequest: Sendable, Equatable {
    public let requestID: String
    public let nodeID: String
    public let remoteNoisePubB64: String
    public let localNoiseKeyB64: String
    public let relays: [String]
    public let direct: [String]
    public let service: String
    public let method: String
    public let path: String
    public let headers: [String: String]
    public let sourcePath: String
    public let timeoutMs: UInt64

    public init(
        requestID: String,
        nodeID: String,
        remoteNoisePubB64: String,
        localNoiseKeyB64: String,
        relays: [String],
        direct: [String],
        service: String = "goat2",
        method: String = "POST",
        path: String,
        headers: [String: String],
        sourcePath: String,
        timeoutMs: UInt64 = 120_000
    ) {
        self.requestID = requestID
        self.nodeID = nodeID
        self.remoteNoisePubB64 = remoteNoisePubB64
        self.localNoiseKeyB64 = localNoiseKeyB64
        self.relays = relays
        self.direct = direct
        self.service = service
        self.method = method
        self.path = path
        self.headers = headers
        self.sourcePath = sourcePath
        self.timeoutMs = timeoutMs
    }
}

public struct PenHttpUploadResponse: Sendable, Equatable {
    public let status: Int
    public let contentType: String
    public let body: String

    public init(status: Int, contentType: String = "", body: String = "") {
        self.status = status
        self.contentType = contentType
        self.body = body
    }
}

public struct PenHttpRequest: Sendable, Equatable {
    public let requestID: String
    public let nodeID: String
    public let remoteNoisePubB64: String
    public let localNoiseKeyB64: String
    public let relays: [String]
    public let direct: [String]
    public let service: String
    public let method: String
    public let path: String
    public let headers: [String: String]
    public let bodyText: String?
    public let timeoutMs: UInt64

    public init(
        requestID: String,
        nodeID: String,
        remoteNoisePubB64: String,
        localNoiseKeyB64: String,
        relays: [String],
        direct: [String],
        service: String = "goat2",
        method: String = "GET",
        path: String,
        headers: [String: String] = [:],
        bodyText: String? = nil,
        timeoutMs: UInt64 = 30_000
    ) {
        self.requestID = requestID
        self.nodeID = nodeID
        self.remoteNoisePubB64 = remoteNoisePubB64
        self.localNoiseKeyB64 = localNoiseKeyB64
        self.relays = relays
        self.direct = direct
        self.service = service
        self.method = method
        self.path = path
        self.headers = headers
        self.bodyText = bodyText
        self.timeoutMs = timeoutMs
    }
}

public struct PenHttpBinaryResponse: Sendable, Equatable {
    public let status: Int
    public let contentType: String
    public let data: Data

    public init(status: Int, contentType: String = "", data: Data = Data()) {
        self.status = status
        self.contentType = contentType
        self.data = data
    }
}

/// Pen 2 authenticated HTTP upload bridge backed by UniFFI `PenHttpMedia` (no raw `URLSession`,
/// zero SSRF/redirect exposure; all attachment uploads travel over Noise-authenticated Pen tunnels).
extension UniFFINativeClientBridge {
    #if canImport(GoatClientCore)
    private final class PenUploadCompletionBox: PenHttpCompletion, @unchecked Sendable {
        private let lock = NSLock()
        private var continuation: CheckedContinuation<PenHttpUploadResponse, any Error>?

        init(_ continuation: CheckedContinuation<PenHttpUploadResponse, any Error>) {
            self.continuation = continuation
        }

        func onSuccess(resultJson: String) {
            let cont = lock.withLock { () -> CheckedContinuation<PenHttpUploadResponse, any Error>? in
                defer { continuation = nil }
                return continuation
            }
            guard let cont else { return }
            guard let obj = LiveGoatCoreClientProjections.parseJSONObject(resultJson) else {
                cont.resume(throwing: GoatCoreError.rpcFailure(message: "Malformed Pen HTTP upload response."))
                return
            }
            let status = (obj["status"] as? Int) ?? (obj["status"] as? NSNumber)?.intValue ?? 0
            let contentType = (obj["contentType"] as? String) ?? ""
            let body = (obj["body"] as? String) ?? ""
            cont.resume(returning: PenHttpUploadResponse(status: status, contentType: contentType, body: body))
        }

        func onFailure(failure: PenHttpFailure) {
            let cont = lock.withLock { () -> CheckedContinuation<PenHttpUploadResponse, any Error>? in
                defer { continuation = nil }
                return continuation
            }
            guard let cont else { return }
            if failure.kind == .canceled {
                cont.resume(throwing: CancellationError())
                return
            }
            cont.resume(throwing: GoatCoreError.rpcFailure(message: "Pen HTTP upload failed (\(failure.code)): \(failure.message)"))
        }
    }

    private final class PenUploadProgressAdapter: PenHttpUploadProgress, @unchecked Sendable {
        private let handler: @Sendable (_ bytesSent: UInt64, _ totalBytes: UInt64) -> Void

        init(_ handler: @escaping @Sendable (_ bytesSent: UInt64, _ totalBytes: UInt64) -> Void) {
            self.handler = handler
        }

        func onProgress(bytesSent: UInt64, totalBytes: UInt64) {
            handler(bytesSent, totalBytes)
        }
    }

    private func ensurePenHttpMedia() -> PenHttpMedia {
        lock.withLock {
            if let existing = penHttpMediaStorage {
                return existing
            }
            let channel: PenChannel = penChannel == .dev ? .dev : .release
            let created = PenHttpMedia(config: defaultPenHttpMediaConfig(channel: channel))
            penHttpMediaStorage = created
            return created
        }
    }

    public func penHttpUpload(
        request: PenHttpUploadRequest,
        progress: @escaping @Sendable (_ bytesSent: UInt64, _ totalBytes: UInt64) -> Void
    ) async throws -> PenHttpUploadResponse {
        let payload: [String: Any] = [
            "requestId": request.requestID,
            "noiseKey": request.localNoiseKeyB64,
            "nodeId": request.nodeID,
            "noisePub": request.remoteNoisePubB64,
            "relays": request.relays,
            "direct": request.direct,
            "service": request.service,
            "timeoutMs": request.timeoutMs,
            "method": request.method,
            "path": request.path,
            "headers": request.headers,
            "sourcePath": request.sourcePath,
        ]
        let requestJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
        let media = ensurePenHttpMedia()
        let requestID = request.requestID

        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                let completion = PenUploadCompletionBox(continuation)
                let progressAdapter = PenUploadProgressAdapter(progress)
                media.uploadWithProgress(
                    requestJson: requestJSON,
                    progress: progressAdapter,
                    completion: completion
                )
            }
        } onCancel: {
            _ = media.cancel(requestId: requestID)
        }
    }

    private func basePenHttpPayload(for request: PenHttpRequest) -> [String: Any] {
        [
            "requestId": request.requestID,
            "noiseKey": request.localNoiseKeyB64,
            "nodeId": request.nodeID,
            "noisePub": request.remoteNoisePubB64,
            "relays": request.relays,
            "direct": request.direct,
            "service": request.service,
            "timeoutMs": request.timeoutMs,
            "method": request.method,
            "path": request.path,
            "headers": request.headers,
        ]
    }

    public func penHttpRequest(request: PenHttpRequest) async throws -> PenHttpUploadResponse {
        let methodUpper = request.method.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
        if methodUpper == "GET" || methodUpper == "HEAD" {
            let binary = try await penHttpFetchData(request: request, maxBytes: 8 * 1024 * 1024)
            return PenHttpUploadResponse(
                status: binary.status,
                contentType: binary.contentType,
                body: String(decoding: binary.data, as: UTF8.self)
            )
        }
        if let bodyText = request.bodyText, let bodyData = bodyText.data(using: .utf8), bodyData.count > 64 * 1024 {
            return try await penHttpUploadBytes(request: request, body: bodyData)
        }
        var payload = basePenHttpPayload(for: request)
        if let bodyText = request.bodyText {
            payload["bodyText"] = bodyText
        }
        let requestJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
        let media = ensurePenHttpMedia()
        let requestID = request.requestID
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                media.upload(requestJson: requestJSON, completion: PenUploadCompletionBox(continuation))
            }
        } onCancel: {
            _ = media.cancel(requestId: requestID)
        }
    }

    public func penHttpUploadBytes(request: PenHttpRequest, body: Data) async throws -> PenHttpUploadResponse {
        let requestJSON = LiveGoatCoreClientProjections.encodeJSON(basePenHttpPayload(for: request))
        let media = ensurePenHttpMedia()
        let requestID = request.requestID
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                media.uploadBytes(
                    requestJson: requestJSON,
                    body: body,
                    progress: nil,
                    completion: PenUploadCompletionBox(continuation)
                )
            }
        } onCancel: {
            _ = media.cancel(requestId: requestID)
        }
    }

    public func penHttpFetchData(request: PenHttpRequest, maxBytes: UInt64) async throws -> PenHttpBinaryResponse {
        let sinkURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-pen-fetch-\(UUID().uuidString).bin")
        defer { try? FileManager.default.removeItem(at: sinkURL) }

        var payload = basePenHttpPayload(for: request)
        payload["sinkPath"] = sinkURL.path
        payload["maxBytes"] = maxBytes
        let requestJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
        let media = ensurePenHttpMedia()
        let requestID = request.requestID

        let meta = try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                media.fetchToSink(requestJson: requestJSON, completion: PenUploadCompletionBox(continuation))
            }
        } onCancel: {
            _ = media.cancel(requestId: requestID)
        }
        let data = (try? Data(contentsOf: sinkURL)) ?? Data()
        return PenHttpBinaryResponse(status: meta.status, contentType: meta.contentType, data: data)
    }

    public func registerPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        platform: String,
        pushToken: String,
        environment: String,
        entitlement: String,
        timeoutMs: UInt64
    ) throws {
        _ = try pairingService.registerPushDevice(
            noiseKeyB64: noiseKeyB64,
            baseUrl: baseUrl,
            accountId: accountId,
            deviceId: deviceId,
            platform: platform,
            pushToken: pushToken,
            environment: environment,
            entitlement: entitlement,
            timeoutMs: timeoutMs
        )
    }

    public func unregisterPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        entitlement: String,
        timeoutMs: UInt64
    ) throws {
        try pairingService.unregisterPushDevice(
            noiseKeyB64: noiseKeyB64,
            baseUrl: baseUrl,
            accountId: accountId,
            deviceId: deviceId,
            entitlement: entitlement,
            timeoutMs: timeoutMs
        )
    }
    #endif
}
