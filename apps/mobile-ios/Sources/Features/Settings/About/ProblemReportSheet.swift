import SwiftUI

/// Reports an AI reply or picture to GOAT: what is wrong with it, and a note if the person wants to add one.
struct ProblemReportSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @Bindable var form: ProblemReportForm
    let reporter: ProblemReporter

    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        NavigationStack {
            Group {
                if form.phase == .sent { sent } else { fields }
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle(AppStoreComplianceL10n.report(language))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(form.phase == .sent ? .actionClose : .actionCancel, locale: language)) { dismiss() }
                }
            }
        }
        .tint(palette.foreground.color)
        .interactiveDismissDisabled(form.phase == .sending)
        .modifier(ProblemReportCopyAlert(reporter: reporter, isActive: true, note: form.note))
    }

    private var fields: some View {
        Form {
            Section(AppStoreComplianceL10n.reportPrompt(language)) {
                ForEach(AIOutputReport.Category.allCases) { category in
                    Button { form.category = category } label: {
                        HStack {
                            Text(AppStoreComplianceL10n.reportCategory(category, language)).foregroundStyle(palette.foreground.color)
                            Spacer(minLength: 8)
                            if form.category == category {
                                Image(systemName: "checkmark").foregroundStyle(palette.foreground.color).accessibilityHidden(true)
                            }
                        }
                        .contentShape(Rectangle())
                    }
                    .accessibilityAddTraits(form.category == category ? .isSelected : [])
                }
            }
            Section {
                TextField(AppStoreComplianceL10n.reportNote(language), text: $form.note, axis: .vertical).lineLimit(3...8)
            } footer: {
                Text(AppStoreComplianceL10n.reportContents(language)).foregroundStyle(palette.foregroundMuted.color)
            }
            Section {
                Button { Task { await form.send(locale: language) } } label: {
                    HStack {
                        Text(AppStoreComplianceL10n.sendReport(language))
                        if form.phase == .sending {
                            Spacer()
                            ProgressView()
                        }
                    }
                }
                .disabled(!form.canSend)
                if form.phase == .failed {
                    Text(AppStoreComplianceL10n.reportNotSent(language)).font(.footnote).foregroundStyle(palette.danger.color)
                    Button(AppStoreComplianceL10n.reportByMail(language)) {
                        Task { await reporter.mail(form.report, note: form.note, locale: language) }
                    }
                    Text(AppStoreComplianceL10n.reportMailContents(language)).font(.footnote).foregroundStyle(palette.foregroundMuted.color)
                }
            }
        }
        .scrollContentBackground(.hidden)
        .disabled(form.phase == .sending)
    }

    private var sent: some View {
        Text(AppStoreComplianceL10n.reportSent(language))
            .font(.body)
            .foregroundStyle(palette.foreground.color)
            .multilineTextAlignment(.center)
            .padding(24)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
