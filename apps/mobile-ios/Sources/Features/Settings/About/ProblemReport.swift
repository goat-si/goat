import SwiftUI

/// A report about an AI reply, a generated picture or the app (App Review 1.2). It opens as a mail the person reads before it goes out.
struct ProblemReport: Equatable, Sendable {
    /// The contact address of trygoat.ai/legal and of the privacy policy.
    static let address = "pos090001@gmail.com"
    static let maxExcerpt = 500

    let subject: String
    let details: [String]

    static func reply(_ text: String, provider: String? = nil) -> ProblemReport {
        ProblemReport(subject: "GOAT: AI reply", details: [provider.map { "AI provider: \($0)" }, quote("Reply", text)].compactMap(\.self))
    }

    static func media(_ item: MediaLibraryItem, provider: String) -> ProblemReport {
        ProblemReport(
            subject: item.kind == .video ? "GOAT: AI video" : "GOAT: AI image",
            details: [provider.isEmpty ? nil : "AI provider: \(provider)", "Item: \(item.id)", quote("Prompt", item.prompt)].compactMap(\.self)
        )
    }

    static let app = ProblemReport(subject: "GOAT: problem", details: [])

    /// A key never goes into a mail by itself.
    private static func quote(_ title: String, _ text: String) -> String? {
        let words = InlineMarkScanner.strip(text).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !words.isEmpty else { return nil }
        let safe = ComposerSecretScanner.replacingSecrets(in: words) { $0.suggestedName }
        return "\(title):\n\(safe.count > maxExcerpt ? String(safe.prefix(maxExcerpt)) + "…" : safe)"
    }

    func body(build: SettingsAboutBuildInfo, locale: Locale) -> String {
        ([AppStoreComplianceL10n.reportPrompt(locale) + "\n\n", "---"] + details + ["GOAT \(build.versionValue)"]).joined(separator: "\n")
    }

    func mail(build: SettingsAboutBuildInfo = .current(), locale: Locale) -> URL? {
        var parts = URLComponents()
        parts.scheme = "mailto"
        parts.path = Self.address
        parts.queryItems = [URLQueryItem(name: "subject", value: subject), URLQueryItem(name: "body", value: body(build: build, locale: locale))]
        return parts.url
    }
}

/// Opens the mail of a report. Without a mail app it offers the text to copy.
@Observable
@MainActor
final class ProblemReporter {
    private(set) var unsent: ProblemReport?
    @ObservationIgnored private let open: @MainActor (URL) async -> Bool

    init(open: @escaping @MainActor (URL) async -> Bool = SettingsSystemLinks.open) { self.open = open }

    func send(_ report: ProblemReport, locale: Locale) async {
        guard let url = report.mail(locale: locale), await open(url) else {
            unsent = report
            return
        }
    }

    func close() { unsent = nil }
}

extension View {
    func problemReportFallback(_ reporter: ProblemReporter) -> some View { modifier(ProblemReportFallback(reporter: reporter)) }
}

private struct ProblemReportFallback: ViewModifier {
    @Environment(\.locale) private var locale
    let reporter: ProblemReporter

    func body(content: Content) -> some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        content.alert(
            AppStoreComplianceL10n.reportFailedTitle(language),
            isPresented: Binding(get: { reporter.unsent != nil }, set: { if !$0 { reporter.close() } }), presenting: reporter.unsent
        ) { report in
            Button(AppStoreComplianceL10n.copyReport(language)) {
                GoatBotPasteboard.copy([ProblemReport.address, report.subject, report.body(build: .current(), locale: language)].joined(separator: "\n\n"))
            }
            Button(GoatL10n.string(.actionClose, locale: language), role: .cancel) {}
        } message: { _ in
            Text(AppStoreComplianceL10n.reportFailedBody(ProblemReport.address, language))
        }
    }
}
