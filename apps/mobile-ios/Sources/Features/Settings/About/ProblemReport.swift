import SwiftUI

/// A report about an AI reply, a generated picture or the app (App Review 1.2). AI output is reported on a form that goes to GOAT. The app
/// itself, and a form that cannot be sent, open as a mail the person reads before it goes out.
struct ProblemReport: Equatable, Sendable {
    /// The contact address of trygoat.ai/support.
    static let address = "jun@lidgeai.com"
    static let maxExcerpt = 500

    let subject: String
    let details: [String]
    var provider: String?
    /// Whether an AI made what is reported.
    var isAIOutput = true

    static func reply(_ text: String, provider: String? = nil) -> ProblemReport {
        ProblemReport(subject: "GOAT: AI reply", details: [provider.map { "AI provider: \($0)" }, quote("Reply", text)].compactMap(\.self), provider: provider)
    }

    static func media(_ item: MediaLibraryItem, provider: String) -> ProblemReport {
        ProblemReport(
            subject: item.kind == .video ? "GOAT: AI video" : "GOAT: AI image",
            details: [provider.isEmpty ? nil : "AI provider: \(provider)", "Item: \(item.id)", quote("Prompt", item.prompt)].compactMap(\.self),
            provider: provider
        )
    }

    static let app = ProblemReport(subject: "GOAT: problem", details: [], isAIOutput: false)

    /// A key never goes into a mail by itself.
    private static func quote(_ title: String, _ text: String) -> String? {
        let words = InlineMarkScanner.strip(text).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !words.isEmpty else { return nil }
        let safe = ComposerSecretScanner.replacingSecrets(in: words) { $0.suggestedName }
        return "\(title):\n\(safe.count > maxExcerpt ? String(safe.prefix(maxExcerpt)) + "…" : safe)"
    }

    func body(build: SettingsAboutBuildInfo, note: String = "", locale: Locale) -> String {
        ([note.isEmpty ? AppStoreComplianceL10n.reportPrompt(locale) + "\n\n" : note, "---"] + details + ["GOAT \(build.versionValue)"]).joined(separator: "\n")
    }

    func mail(build: SettingsAboutBuildInfo = .current(), note: String = "", locale: Locale) -> URL? {
        var parts = URLComponents()
        parts.scheme = "mailto"
        parts.path = Self.address
        parts.queryItems = [URLQueryItem(name: "subject", value: subject), URLQueryItem(name: "body", value: body(build: build, note: note, locale: locale))]
        return parts.url
    }
}

/// Opens the form for AI output and the mail for the rest. Without a mail app it offers the text to copy.
@Observable
@MainActor
final class ProblemReporter {
    private(set) var form: ProblemReportForm?
    private(set) var unsent: ProblemReport?
    @ObservationIgnored private let open: @MainActor (URL) async -> Bool
    @ObservationIgnored private let submit: ProblemReportForm.Submit

    init(
        open: @escaping @MainActor (URL) async -> Bool = SettingsSystemLinks.open,
        submit: @escaping ProblemReportForm.Submit = AIOutputReport.send
    ) {
        self.open = open
        self.submit = submit
    }

    func start(_ report: ProblemReport, locale: Locale) async {
        guard report.isAIOutput else { return await mail(report, locale: locale) }
        form = ProblemReportForm(report: report, submit: submit)
    }

    func mail(_ report: ProblemReport, note: String = "", locale: Locale) async {
        guard let url = report.mail(note: note, locale: locale), await open(url) else {
            unsent = report
            return
        }
    }

    func closeForm() { form = nil }
    func close() { unsent = nil }
}

extension EnvironmentValues {
    /// Shows the reports of a chat. One for the whole chat, so a row that scrolls away does not close the form.
    @Entry var problemReporter: ProblemReporter?
}

extension View {
    func problemReports() -> some View { modifier(ProblemReportHost()) }

    func problemReports(_ reporter: ProblemReporter) -> some View { modifier(ProblemReportPresentation(reporter: reporter)) }
}

private struct ProblemReportHost: ViewModifier {
    @State private var reporter = ProblemReporter()

    func body(content: Content) -> some View {
        content.environment(\.problemReporter, reporter).modifier(ProblemReportPresentation(reporter: reporter))
    }
}

private struct ProblemReportPresentation: ViewModifier {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let reporter: ProblemReporter

    func body(content: Content) -> some View {
        content
            .sheet(item: Binding(get: { reporter.form }, set: { if $0 == nil { reporter.closeForm() } })) { form in
                ProblemReportSheet(form: form, reporter: reporter).environment(\.goatPalette, palette)
            }
            .modifier(ProblemReportCopyAlert(reporter: reporter, isActive: reporter.form == nil))
    }
}

/// The form covers the screen below it, so the alert belongs to whichever of the two is in front.
struct ProblemReportCopyAlert: ViewModifier {
    @Environment(\.locale) private var locale
    let reporter: ProblemReporter
    let isActive: Bool
    var note = ""

    func body(content: Content) -> some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        content.alert(
            AppStoreComplianceL10n.reportFailedTitle(language),
            isPresented: Binding(get: { isActive && reporter.unsent != nil }, set: { if !$0 { reporter.close() } }), presenting: reporter.unsent
        ) { report in
            Button(AppStoreComplianceL10n.copyReport(language)) {
                GoatBotPasteboard.copy(
                    [ProblemReport.address, report.subject, report.body(build: .current(), note: note, locale: language)].joined(separator: "\n\n")
                )
            }
            Button(GoatL10n.string(.actionClose, locale: language), role: .cancel) {}
        } message: { _ in
            Text(AppStoreComplianceL10n.reportFailedBody(ProblemReport.address, language))
        }
    }
}
