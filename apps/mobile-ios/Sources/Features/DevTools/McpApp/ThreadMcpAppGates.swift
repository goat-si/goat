import Foundation

struct ThreadMcpAppConfirmation: Identifiable, Equatable {
    let id = UUID()
    let title: String
    let detail: String
    let action: String
}

@MainActor
struct ThreadMcpAppGates {
    let server: String
    let confirm: @MainActor (ThreadMcpAppConfirmation) async -> Bool
    static let maxDownloadBytes = 25 * 1024 * 1024

    private func ask(_ title: String, detail: String, action: String) async throws {
        guard await confirm(ThreadMcpAppConfirmation(title: title, detail: detail, action: action)) else {
            throw ThreadMcpAppHostRefusal(message: "Declined by the user.")
        }
    }

    func authorizeTool(name: String, title: String?, arguments: [String: Any], callable: Bool, readOnly: Bool) async throws {
        guard callable else { throw ThreadMcpAppHostRefusal(message: "This app cannot call that tool.") }
        guard !readOnly else { return }
        let bytes = try JSONSerialization.data(withJSONObject: arguments, options: [.prettyPrinted, .sortedKeys])
        guard let detail = String(data: bytes, encoding: .utf8) else { throw ThreadMcpAppHostRefusal(message: "Invalid arguments.") }
        try await ask(GoatL10n.sourceText("Allow \(server) to run \(title ?? name)?"), detail: detail, action: GoatL10n.sourceText("Allow"))
    }

    func authorizeLink(_ text: String) async throws -> URL? {
        let clean = text == text.trimmingCharacters(in: .whitespacesAndNewlines)
            && !text.unicodeScalars.contains { $0.value <= 31 || $0.value == 127 }
            && text.range(of: "^https?://", options: [.regularExpression, .caseInsensitive]) != nil
        guard clean, let url = URL(string: text), ["http", "https"].contains(url.scheme?.lowercased() ?? ""),
              let host = url.host, !host.isEmpty, url.user == nil, url.password == nil else {
            throw ThreadMcpAppHostRefusal(message: "The link could not be opened.")
        }
        try await ask(GoatL10n.sourceText("Open a link from \(server)?"), detail: text, action: GoatL10n.sourceText("Open"))
        return url
    }

    func authorizeMessage(_ text: String, binding: String, currentBinding: @MainActor () -> String?) async throws {
        try await ask(GoatL10n.sourceText("Send this message from \(server)?"), detail: text, action: GoatL10n.sourceText("Send"))
        guard currentBinding() == binding else { throw ThreadMcpAppHostRefusal(message: "The conversation changed. Try again.") }
    }

    func authorizeDownload(names: [String]) async throws {
        try await ask(GoatL10n.sourceText("Save a file from \(server)?"), detail: names.joined(separator: ", "), action: GoatL10n.sourceText("Save"))
    }

    func checkDownloadSize(_ count: Int, name: String) throws {
        guard count <= Self.maxDownloadBytes else { throw ThreadMcpAppHostRefusal(message: "\(name) is too large to save.") }
    }
}
