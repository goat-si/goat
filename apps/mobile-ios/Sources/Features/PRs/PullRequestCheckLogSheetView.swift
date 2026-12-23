import SwiftUI

struct PullRequestCheckLogSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss

    let target: GoatPullRequestTarget
    let check: PrCheckRunItem
    let providerName: String
    let loader: any PullRequestCheckLogLoading
    let onOpenExternal: (URL) -> Void

    @State private var isLoading = false
    @State private var result: PullRequestCheckLogResult?
    @State private var errorMessage: String?

    var body: some View {
        NavigationStack {
            Group {
                if isLoading && result == nil {
                    GoatLoadingSkeletonView(label: "Loading check log…", rowCount: 4)
                } else if let errorMessage, result == nil {
                    GoatErrorStateView(
                        title: "Couldn't load check log",
                        message: errorMessage,
                        onRetry: { Task { await load() } }
                    )
                } else {
                    ScrollView {
                        VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                            if let detail = result?.detail, !detail.isEmpty {
                                Text(detail)
                                    .font(GoatTokens.Typography.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                            if let log = result?.log, !log.isEmpty {
                                Text(log)
                                    .font(GoatTokens.Typography.mono)
                                    .foregroundStyle(palette.foreground.color)
                                    .textSelection(.enabled)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .padding(GoatTokens.Layout.cardPadding)
                                    .background(palette.groupedCard.color)
                                    .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
                            } else {
                                Text("No log output returned for this check run.")
                                    .font(GoatTokens.Typography.body)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                            if let raw = check.detailsURL, let url = URL(string: raw) {
                                GoatSecondaryButton("Open on \(providerName)", systemImage: "arrow.up.right", isFullWidth: true) {
                                    onOpenExternal(url)
                                }
                            }
                        }
                        .padding(GoatTokens.Layout.screenHorizontalPadding)
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(check.name)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                        .foregroundStyle(palette.foreground.color)
                }
            }
        }
        .presentationBackground(palette.sheet.color)
        #if os(iOS)
        .presentationDetents([.fraction(0.75), .large])
        .presentationDragIndicator(.visible)
        #endif
        .task(id: check.id) { await load() }
    }

    private func load() async {
        guard let url = check.detailsURL, !url.isEmpty else {
            errorMessage = "This check run does not provide a log URL."
            return
        }
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            result = try await loader.loadPullRequestCheckLog(target: target, checkURL: url)
        } catch {
            let raw = ((error as? any LocalizedError)?.errorDescription ?? error.localizedDescription)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            errorMessage = raw.isEmpty ? "Couldn't load the check log." : raw
        }
    }
}
