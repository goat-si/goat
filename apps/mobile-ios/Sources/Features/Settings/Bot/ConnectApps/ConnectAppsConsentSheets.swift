import SwiftUI

/// Asked before Google data can reach an AI. Only a tap on Agree counts, and every way of closing it is a no.
struct ConnectAppsGoogleConsentSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL
    @Bindable var model: SettingsBotConnectorsModel
    let connectorID: String
    let transfer: SettingsGoogleAITransfer
    let signsIn: Bool
    /// Opens the page where the bot's AI is chosen. Nil where that page cannot be opened.
    var onChangeAI: (() -> Void)?
    /// Pictures only. The app always starts without the tick.
    var startsTicked = false
    @State private var isTicked = false
    @State private var showsPrivacyPolicy = false
    /// A second tap meant for the question before must not answer this one.
    @State private var takesAnswer = false

    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func t(_ text: ConnectAppsText) -> String { text.string(language) }

    var body: some View {
        let words = ConnectAppsConsentWords(transfer, connectorID: connectorID, locale: language)
        ConnectAppsSheetFrame(brandID: connectorID, title: words.title, onClose: close) {
            switch transfer.policy {
            case .blocked: blocked
            case .personalPlan:
                paragraph(words.sends + " " + t(.consentTraining))
                box(.consentCheckbox)
            case .commercial, .localOnly:
                paragraph(words.sends)
                if transfer.paidKeyAttested { ConnectAppsBodyText(text: t(.paidKeyUnverified)) }
            }
            if let error = model.signIn.guideError {
                Text(error).goatScaledFont(size: 14).foregroundStyle(palette.danger.color).fixedSize(horizontal: false, vertical: true)
            }
        } footer: {
            buttons
            Button { showsPrivacyPolicy = true } label: {
                Text(t(.consentPrivacy))
                    .goatScaledFont(size: 14, weight: .medium)
                    .underline()
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            }
            .buttonStyle(.plain)
        }
        .sheet(isPresented: $showsPrivacyPolicy) { LegalDocumentSheet(document: .privacy) }
        .onAppear { if startsTicked { isTicked = true } }
        .task {
            try? await Task.sleep(for: .milliseconds(600))
            takesAnswer = true
        }
    }

    @ViewBuilder
    private var blocked: some View {
        paragraph(ConnectAppsConsentWords.blocked(transfer, locale: language))
        if transfer.offersPaidKey {
            box(.paidKeyCheckbox)
            ConnectAppsBodyText(text: t(.paidKeyUnverified) + " " + t(.paidKeyFreeUse))
        }
    }

    @ViewBuilder
    private var buttons: some View {
        switch transfer.policy {
        case .blocked:
            if transfer.offersPaidKey {
                ConnectAppsPrimaryButton(title: t(.paidKeyConfirm), isEnabled: isTicked && !model.busy, isWorking: model.busy) {
                    guard isTicked else { return }
                    Task { await model.attestPaidGeminiKey(connectorID) }
                }
                HStack(spacing: 8) {
                    if let onChangeAI { Button(action: onChangeAI) { ConnectAppsPill(title: t(.changeAI)) }.buttonStyle(.plain) }
                    cancel
                }
            } else if let onChangeAI {
                ConnectAppsPrimaryButton(title: t(.changeAI), action: onChangeAI)
                cancel
            } else {
                ConnectAppsPrimaryButton(title: GoatL10n.string(.actionClose, locale: language), action: close)
            }
        case .personalPlan:
            agree(isEnabled: isTicked)
            HStack(spacing: 8) { help; cancel }
        case .commercial, .localOnly:
            agree(isEnabled: true)
            cancel
        }
    }

    private func agree(isEnabled: Bool) -> some View {
        ConnectAppsPrimaryButton(title: t(signsIn ? .consentAgree : .consentAgreeOnly), isEnabled: isEnabled && !model.busy, isWorking: model.busy) {
            guard isEnabled, takesAnswer else { return }
            Task { await model.agreeToGoogleConsent(connectorID, to: transfer) }
        }
    }

    /// The page of the AI that answers. When the computer names none, the person picks theirs.
    @ViewBuilder
    private var help: some View {
        if let provider = ConnectAppsAIProvider(providerID: transfer.providerID) {
            Button { openURL(provider.trainingHelp) } label: { ConnectAppsPill(title: t(.consentHelp)) }.buttonStyle(.plain)
        } else {
            Menu {
                ForEach(ConnectAppsAIProvider.allCases, id: \.self) { provider in Button(provider.name) { openURL(provider.trainingHelp) } }
            } label: { ConnectAppsPill(title: t(.consentHelp)) }
        }
    }

    private var cancel: some View {
        Button(action: close) { ConnectAppsPill(title: GoatL10n.string(.actionCancel, locale: language)) }.buttonStyle(.plain)
    }

    private func close() { Task { await model.closeSignInSheet() } }

    private func paragraph(_ text: String) -> some View {
        Text(text).goatScaledFont(size: 16).foregroundStyle(palette.foreground.color).fixedSize(horizontal: false, vertical: true)
    }

    private func box(_ text: ConnectAppsText) -> some View {
        Toggle(isOn: $isTicked) {
            Text(t(text))
                .goatScaledFont(size: 15, weight: .medium)
                .foregroundStyle(palette.foreground.color)
                .fixedSize(horizontal: false, vertical: true)
        }
        .toggleStyle(ConnectAppsCheckboxStyle())
    }
}

/// Right after a first sign-in: the app works once the person allows what it can do.
struct ConnectAppsAllowToolsSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsBotConnectorsModel
    let connectorID: String
    let name: String

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let tools = model.toolsToAllow(connectorID)
        ConnectAppsSheetFrame(brandID: connectorID, title: ConnectAppsText.allowTitle.format(language, name), onClose: close) {
            ConnectAppsBodyText(text: ConnectAppsText.allowBody.format(language, name))
            if !tools.isEmpty { ConnectAppsToolList(tools: tools) }
            if let error = model.error {
                Text(error).goatScaledFont(size: 14).foregroundStyle(palette.danger.color).fixedSize(horizontal: false, vertical: true)
            }
        } footer: {
            ConnectAppsPrimaryButton(title: ConnectAppsText.allowButton.string(language), isEnabled: !model.busy, isWorking: model.busy) {
                Task { await model.allowTools(connectorID) }
            }
        }
    }

    private func close() { Task { await model.closeSignInSheet() } }
}

/// What an app may do, in the provider's own tool names.
struct ConnectAppsToolList: View {
    @Environment(\.goatPalette) private var palette
    let tools: [String]
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(tools, id: \.self) { tool in
                Text(tool).goatScaledFont(size: 14, weight: .medium).foregroundStyle(palette.foreground.color).fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette, radius: GoatTokens.Radius.expandedCard)
    }
}
