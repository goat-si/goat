import Foundation

/// How a quoted reply goes to the host.
enum GoatQuotedSendForm: String, Codable, Sendable {
    /// The host knows the field.
    case field
    /// An older host refuses a frame with the field, so the quote is written above the text.
    case text
}

/// The form each quoted message was first sent in, on disk. Every try of one message has the same form, also after a restart or an
/// update of the host, because the host compares a repeated request with the first one.
final class GoatQuotedSendForms: @unchecked Sendable {
    static let shared = GoatQuotedSendForms(file: defaultFile)
    static let limit = 512

    private struct Entry: Codable {
        let requestID: String
        let form: GoatQuotedSendForm
    }

    private let file: URL
    private let lock = NSLock()
    /// Oldest first.
    private var entries: [Entry]?

    init(file: URL) { self.file = file }

    private static var defaultFile: URL {
        // Tests share the app's storage, and a form of one run must not count in the next.
        if NSClassFromString("XCTestCase") != nil {
            return FileManager.default.temporaryDirectory.appendingPathComponent("goat-quoted-send-forms-\(UUID().uuidString).json")
        }
        let folder = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first ?? FileManager.default.temporaryDirectory
        return folder.appendingPathComponent("goat-quoted-send-forms.json")
    }

    func form(of requestID: String) -> GoatQuotedSendForm? {
        lock.withLock { read().last { $0.requestID == requestID }?.form }
    }

    /// Keeps the form, or returns the one another try of the message has already kept.
    func keep(_ form: GoatQuotedSendForm, for requestID: String) -> GoatQuotedSendForm {
        lock.withLock {
            var next = read()
            if let first = next.last(where: { $0.requestID == requestID }) { return first.form }
            next.append(Entry(requestID: requestID, form: form))
            entries = Array(next.suffix(Self.limit))
            write()
            return form
        }
    }

    /// Changes a message to the text form, after a host refused to read the field.
    func changeToText(_ requestID: String) {
        lock.withLock {
            entries = Array((read().filter { $0.requestID != requestID } + [Entry(requestID: requestID, form: .text)]).suffix(Self.limit))
            write()
        }
    }

    private func read() -> [Entry] {
        if let entries { return entries }
        guard FileManager.default.fileExists(atPath: file.path) else {
            entries = []
            return []
        }
        do {
            let read = try JSONDecoder().decode([Entry].self, from: Data(contentsOf: file))
            entries = read
            return read
        } catch {
            // Before the first unlock the file cannot be read yet, so it is tried again.
            GoatCoreLog.warning("The forms of quoted messages could not be read: \(error)")
            return []
        }
    }

    private func write() {
        do {
            try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
            var options: Data.WritingOptions = [.atomic]
            #if os(iOS)
            options.insert(.completeFileProtectionUntilFirstUserAuthentication)
            #endif
            try JSONEncoder().encode(entries ?? []).write(to: file, options: options)
        } catch {
            // The form still counts while the app runs, and the host also recognises a repeat in the text form.
            GoatCoreLog.warning("The form of a quoted message could not be saved: \(error)")
        }
    }
}

extension LiveGoatCoreClient {
    /// How long a send waits for a new connection to say what its host knows.
    static let quotedReplyWait: Duration = .seconds(4)

    /// Whether the paired host takes `quotedMessage` and `editedInputId`. Nil until it has said what it knows. For a thread on
    /// another machine the paired host writes the quote into the text itself when that machine is older.
    func supportsQuotedReply(environmentID: String) -> Bool? {
        let host = frames.botSettings.snapshot(for: environmentID)
        if host.supportsQuotedReply { return true }
        return host.phoneHelloReceived || host.hostStatusReceived ? false : nil
    }

    /// The form of this request, decided at its first send and kept. A host that says nothing in time gets the form that every
    /// host takes.
    func quotedSendForm(
        requestID: String, environmentID: String, forms: GoatQuotedSendForms = .shared, wait: Duration = LiveGoatCoreClient.quotedReplyWait
    ) async -> GoatQuotedSendForm {
        if let kept = forms.form(of: requestID) { return kept }
        let clock = ContinuousClock(), end = clock.now + wait
        var isSupported = supportsQuotedReply(environmentID: environmentID)
        while isSupported == nil, clock.now < end, !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(50))
            isSupported = supportsQuotedReply(environmentID: environmentID)
        }
        return forms.keep(isSupported == true ? .field : .text, for: requestID)
    }

    /// Sends a `send_input`, with its quote in the form this message has.
    func sendInput(_ paramsJSON: String, requestID: String, environmentID: String) async throws -> String? {
        let params = await quotedSendParams(paramsJSON, requestID: requestID, environmentID: environmentID)
        if GoatQuotedSendForms.shared.form(of: requestID) == .field {
            do {
                return try await performCanonicalRPCWithStructuredError(
                    environmentID: environmentID, method: "send_input", paramsJSON: params, clientRequestID: requestID
                )
            } catch let refusal as LiveStructuredRPCError {
                guard refusal.reason == "bad_frame" else { throw GoatCoreError.rpcFailure(message: refusal.message) }
                // The host could not read the frame, so it wrote nothing. The message changes to the text form once.
                GoatQuotedSendForms.shared.changeToText(requestID)
            }
        }
        return try await performCanonicalRPC(
            environmentID: environmentID, method: "send_input",
            paramsJSON: await quotedSendParams(paramsJSON, requestID: requestID, environmentID: environmentID), clientRequestID: requestID
        )
    }

    /// `send_input` parameters as the host takes them. The outbox keeps the quote as a field, so that the message still shows it and
    /// Edit can put it back.
    func quotedSendParams(_ paramsJSON: String, requestID: String, environmentID: String) async -> String {
        guard paramsJSON.contains("\"quotedMessage\""),
              var params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON), let raw = params["quotedMessage"] else { return paramsJSON }
        let text = params["text"] as? String ?? ""
        guard let quote = GoatQuotedMessage(wire: raw), !GoatQuoteCore.isCommand(text) else {
            params["quotedMessage"] = nil
            return LiveGoatCoreClientProjections.encodeJSON(params)
        }
        guard await quotedSendForm(requestID: requestID, environmentID: environmentID) == .text else { return paramsJSON }
        params["quotedMessage"] = nil
        params["text"] = quote.fallbackText(text)
        return LiveGoatCoreClientProjections.encodeJSON(params)
    }
}
