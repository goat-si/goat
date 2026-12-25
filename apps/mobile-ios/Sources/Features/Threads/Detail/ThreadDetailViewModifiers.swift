import SwiftUI

/// iOS 26 shows the RN glass header's subtitle line (`useThreadHeaderOptions.tsx:140`); earlier systems show none, as RN does.
struct ThreadNavigationSubtitle: ViewModifier {
    let subtitle: String?

    func body(content: Content) -> some View {
        #if os(iOS)
        if #available(iOS 26.0, *), let subtitle {
            content.navigationSubtitle(subtitle)
        } else {
            content
        }
        #else
        content
        #endif
    }
}

struct ThreadSessionActionsModifier: ViewModifier {
    @Environment(\.locale) private var locale
    let viewModel: ThreadDetailViewModel
    let onOpenForked: ((ThreadSummary) -> Void)?

    func body(content: Content) -> some View {
        content
            .alert(
                viewModel.sessionActionAlert?.title ?? "",
                isPresented: Binding(
                    get: { viewModel.sessionActionAlert != nil },
                    set: { if !$0 { viewModel.dismissSessionActionAlert() } }
                ),
                presenting: viewModel.sessionActionAlert
            ) { _ in
                Button(GoatL10n.sourceText("OK", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), role: .cancel) {}
            } message: { alert in
                Text(alert.message)
            }
            .onChange(of: viewModel.openedForkedThread?.id) { _, forkedID in
                guard forkedID != nil, let forked = viewModel.openedForkedThread else { return }
                onOpenForked?(forked)
                viewModel.consumeOpenedForkedThread()
            }
    }
}
