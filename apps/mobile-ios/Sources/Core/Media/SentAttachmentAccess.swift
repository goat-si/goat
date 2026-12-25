import Foundation
import CoreGraphics
import CoreText
import ImageIO
import UniformTypeIdentifiers

/// Resolve capability without starting a deferred client. All actual reads still cross the cutover gate.
enum SentAttachmentAccess {
    static func loader(_ client: any GoatCoreClientProtocol, for thread: GoatThreadRef) -> (any SentAttachmentLoading)? {
        guard !thread.environmentId.isEmpty, !thread.threadId.isEmpty else { return nil }
        if let gate = client as? CutoverGatedGoatCoreClient {
            return loader(gate.underlying, for: thread) == nil ? nil : gate
        }
        if let deferred = client as? DeferredLiveGoatCoreClient {
            guard let ready = deferred.resolvedClientIfReady() else { return nil }
            return loader(ready, for: thread) == nil ? nil : deferred
        }
        if let live = client as? LiveGoatCoreClient, !live.canReadSentAttachments(thread) { return nil }
        return client as? any SentAttachmentLoading
    }

    /// The computer is paired but not connected now, so its files can be asked for again later.
    static func isOffline(_ client: any GoatCoreClientProtocol, for thread: GoatThreadRef) -> Bool {
        if let gate = client as? CutoverGatedGoatCoreClient { return isOffline(gate.underlying, for: thread) }
        if let deferred = client as? DeferredLiveGoatCoreClient {
            return deferred.resolvedClientIfReady().map { isOffline($0, for: thread) } ?? false
        }
        return (client as? LiveGoatCoreClient)?.isSentAttachmentHostOffline(thread) ?? false
    }
}

extension LiveGoatCoreClient {
    func isSentAttachmentHostOffline(_ thread: GoatThreadRef) -> Bool {
        guard let env = (try? resolveSentMediaTarget(thread: thread))?.transportEnvironmentID else { return false }
        return lock.withLock { pairedMachines[env] != nil && socketIDByEnv[env] == nil && !revokedEnvIDs.contains(env) }
    }

    func canReadSentAttachments(_ thread: GoatThreadRef) -> Bool {
        guard let target = try? resolveSentMediaTarget(thread: thread) else { return false }
        let env = target.transportEnvironmentID
        return lock.withLock { pairedMachines[env] != nil && socketIDByEnv[env] != nil && !revokedEnvIDs.contains(env) }
            && frames.botSettings.snapshot(for: env).canOperate(connected: true)
    }
}

extension CutoverGatedGoatCoreClient: SentAttachmentLoading {
    public func loadSentAttachment(thread: GoatThreadRef, attachment: ThreadMessageAttachment) async throws -> Data {
        try await gated("loadSentAttachment") { client in
            guard let loader = SentAttachmentAccess.loader(client, for: thread) else {
                throw GoatCoreError.coreBindingNotAttached(operation: "loadSentAttachment")
            }
            return try await loader.loadSentAttachment(thread: thread, attachment: attachment)
        }
    }
}

extension PreviewGoatCoreClient: SentAttachmentLoading {
    public func loadSentAttachment(thread: GoatThreadRef, attachment: ThreadMessageAttachment) async throws -> Data {
        let detail = try await loadThreadDetail(threadID: thread.threadId, machineID: thread.environmentId)
        guard detail.messages.contains(where: { $0.attachments.contains(attachment) }) else {
            throw GoatCoreError.rpcFailure(message: "Attachment not found.")
        }
        if let local = attachment.localPreviewData { return local }
        switch attachment.id {
        case "att-ci-img-1": return try NightlyAttachment.render(pdf: false)
        case "att-ci-file-1": return try NightlyAttachment.render(pdf: true)
        default: throw GoatCoreError.rpcFailure(message: "Attachment not found.")
        }
    }
}

/// Self-contained Preview documents for the Nightly test run.
private enum NightlyAttachment {
    static func render(pdf: Bool) throws -> Data {
        var rect = CGRect(x: 0, y: 0, width: 720, height: 480)
        let bytes = NSMutableData()
        let unavailable = GoatCoreError.rpcFailure(message: "Could not render the build report.")
        let ctx: CGContext
        if pdf {
            guard let sink = CGDataConsumer(data: bytes), let page = CGContext(consumer: sink, mediaBox: &rect, nil) else { throw unavailable }
            page.beginPDFPage(nil)
            ctx = page
        } else {
            guard let bitmap = CGContext(data: nil, width: 720, height: 480, bitsPerComponent: 8, bytesPerRow: 0,
                                         space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
            else { throw unavailable }
            ctx = bitmap
        }
        ctx.setFillColor(gray: 0.12, alpha: 1)
        ctx.fill(rect)
        let lines = ["Nightly   /   iOS Simulator", "Build report", "Build succeeded", "Screenshot comparison failed", "Review before retrying"]
        for (index, text) in lines.enumerated() {
            let attributes: [NSAttributedString.Key: Any] = [
                NSAttributedString.Key(kCTFontAttributeName as String): CTFontCreateWithName("Helvetica" as CFString, index == 1 ? 44 : 24, nil),
                NSAttributedString.Key(kCTForegroundColorAttributeName as String): CGColor(gray: 1, alpha: 1)
            ]
            let line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: attributes))
            ctx.textPosition = CGPoint(x: 44, y: 400 - index * 80)
            CTLineDraw(line, ctx)
        }
        if pdf {
            ctx.endPDFPage()
            ctx.closePDF()
        } else {
            guard let image = ctx.makeImage(), let dest = CGImageDestinationCreateWithData(bytes, UTType.png.identifier as CFString, 1, nil)
            else { throw unavailable }
            CGImageDestinationAddImage(dest, image, nil)
            guard CGImageDestinationFinalize(dest) else { throw unavailable }
        }
        return bytes as Data
    }
}
