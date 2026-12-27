import Foundation
import Observation

/// What POST /v1/reports takes. It refuses any other field, so a report never carries the reply, the chat or an address.
struct AIOutputReport: Encodable, Equatable, Sendable {
    enum Category: String, Encodable, CaseIterable, Identifiable, Sendable {
        case harmful = "harmful_or_dangerous", hate = "hate_or_harassment", sexual = "sexual_content", illegal = "illegal_or_csam"
        case privacy = "privacy_or_pii", misinformation, other

        var id: String { rawValue }
    }

    static let endpoint = URL(string: "https://auth.trygoat.ai/v1/reports")!
    /// The server refuses a longer note.
    static let maxNote = 1_000

    let category: Category
    let platform = "ios"
    let reason: String
    let appVersion: String
    let locale: String
    let provider: String
    /// The same for a retry, which then does not count twice.
    let clientReportId: String

    init(category: Category, note: String, provider: String?, build: SettingsAboutBuildInfo, locale: Locale, id: UUID) {
        self.category = category
        let words = note.trimmingCharacters(in: .whitespacesAndNewlines)
        let safe = ComposerSecretScanner.replacingSecrets(in: words) { $0.suggestedName }
        // The server counts code points.
        reason = String(String.UnicodeScalarView(safe.unicodeScalars.prefix(Self.maxNote)))
        appVersion = [build.version, build.build.map { "(\($0))" }].compactMap(\.self).joined(separator: " ")
        self.locale = locale.identifier(.bcp47)
        self.provider = provider ?? ""
        clientReportId = id.uuidString.lowercased()
    }

    var request: URLRequest? {
        guard let body = try? JSONEncoder().encode(self) else { return nil }
        var request = URLRequest(url: Self.endpoint, timeoutInterval: 20)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.httpBody = body
        return request
    }

    private struct Receipt: Decodable { let reportId: String }

    /// 201 the first time, 200 for a retry, and a report id both times. A page of a hotel network has none.
    static func isReceived(_ data: Data, _ response: URLResponse) -> Bool {
        guard let status = (response as? HTTPURLResponse)?.statusCode, status == 200 || status == 201 else { return false }
        return (try? JSONDecoder().decode(Receipt.self, from: data))?.reportId.isEmpty == false
    }

    static func send(_ report: AIOutputReport) async -> Bool {
        guard let request = report.request else { return false }
        let session = URLSession(configuration: .ephemeral)
        defer { session.finishTasksAndInvalidate() }
        guard let (data, response) = try? await session.data(for: request) else { return false }
        return isReceived(data, response)
    }
}

/// One report being written. It keeps its words when it cannot be sent.
@Observable
@MainActor
final class ProblemReportForm: Identifiable {
    typealias Submit = @Sendable (AIOutputReport) async -> Bool
    enum Phase: Equatable { case writing, sending, failed, sent }

    nonisolated let id = UUID()
    let report: ProblemReport
    var category: AIOutputReport.Category?
    /// Cut at what the server takes, while the person can still see it.
    var note = "" {
        didSet {
            guard note.unicodeScalars.count > AIOutputReport.maxNote else { return }
            note = String(String.UnicodeScalarView(note.unicodeScalars.prefix(AIOutputReport.maxNote)))
        }
    }
    private(set) var phase = Phase.writing
    @ObservationIgnored private let submit: Submit
    @ObservationIgnored private var attemptID = UUID()
    @ObservationIgnored private var tried: AIOutputReport?

    init(report: ProblemReport, submit: @escaping Submit) {
        self.report = report
        self.submit = submit
    }

    var canSend: Bool { category != nil && (phase == .writing || phase == .failed) }

    func send(build: SettingsAboutBuildInfo = .current(), locale: Locale) async {
        guard canSend, let category else { return }
        func made() -> AIOutputReport {
            AIOutputReport(category: category, note: note, provider: report.provider, build: build, locale: locale, id: attemptID)
        }
        var next = made()
        // The server answers a known id with the first report, so changed words need a new one.
        if let tried, tried != next {
            attemptID = UUID()
            next = made()
        }
        tried = next
        phase = .sending
        phase = await submit(next) ? .sent : .failed
    }
}
