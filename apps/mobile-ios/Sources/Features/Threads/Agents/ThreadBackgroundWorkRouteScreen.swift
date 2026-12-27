import SwiftUI

/// RN ThreadBackgroundWorkSheet.tsx:48–149, 151–201.
public struct ThreadBackgroundWorkRouteScreen: View {
    @State private var model: ThreadBackgroundWorkViewModel
    private let navigator: GoatNavigator
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    public init(ref: GoatThreadRef, client: any GoatCoreClientProtocol, navigator: GoatNavigator) {
        _model = State(initialValue: ThreadBackgroundWorkViewModel(environmentID: ref.environmentId, threadID: ref.threadId, client: client))
        self.navigator = navigator
    }

    public var body: some View {
        content.background(palette.sheet.color)
            .navigationTitle(GoatL10n.sourceText("Background work", locale: effectiveLocale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: closePlacement) {
                    Button { navigator.goBack() } label: { Image(systemName: "xmark") }
                        .tint(palette.foreground.color).accessibilityLabel(GoatL10n.sourceText("Close background work", locale: effectiveLocale))
                }
            }
            .task(id: model.retryID) { await model.listen() }
    }

    private var closePlacement: ToolbarItemPlacement {
        #if os(iOS)
        .topBarTrailing
        #else
        .confirmationAction
        #endif
    }

    @ViewBuilder private var content: some View {
        switch model.state {
        // RN reads a synchronous atom; native's asynchronous stream needs explicit loading and retry states.
        case .loading: ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
        case .failed(let message):
            VStack(spacing: 12) {
                Text(GoatL10n.sourceText("Could not load background work", locale: effectiveLocale)).font(.headline)
                Text(message).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                Button(GoatL10n.sourceText("Retry", locale: effectiveLocale)) { model.prepareRetry() }
            }.padding(24).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        case .empty:
            Text(GoatL10n.sourceText("Nothing running in the background.", locale: effectiveLocale)).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top).padding(.top, 24)
        case .loaded:
            ScrollView {
                VStack(spacing: 0) {
                    ForEach(model.work.flatMap(presentThreadBackgroundWork)?.rows ?? []) { row in
                        // Checked by name: drawing a thread route here would build a thread screen per row on
                        // every render (P12I-04).
                        let route = backgroundWorkChildRoute(environmentID: model.environmentID, childThreadID: row.childThreadID,
                                                             canDraw: { _ in navigator.canOpen(.thread) })
                        if let route {
                            Button {
                                // The exact route is checked only on tap (P14C-03); render checks the name.
                                guard navigator.registry.canDraw(route) else { return }
                                // RN plays a selection haptic and replaces the leaf sheet with the thread
                                // (ThreadBackgroundWorkSheet.tsx:65-71).
                                GoatHaptics.shared.trigger(.selectionTick)
                                navigator.goBack()
                                navigator.navigate(route)
                            } label: { rowContent(row, opens: true) }
                                .buttonStyle(.plain).accessibilityLabel(GoatL10n.sourceText("Open subagent \(row.item.label)", locale: effectiveLocale))
                        } else {
                            // RN `<View accessible>`: one VoiceOver stop for the row's label and kind (:194-195).
                            rowContent(row, opens: false).accessibilityElement(children: .combine)
                        }
                        Rectangle().fill(palette.hairlineColor).frame(height: 0.5)
                    }
                }.padding(.horizontal, 20)
            }
        }
    }

    private func rowContent(_ row: BackgroundWorkRow, opens: Bool) -> some View {
        HStack(spacing: 12) {
            Image(systemName: row.symbol).font(.system(size: 15)).foregroundStyle(palette.foregroundMuted.color)
            VStack(alignment: .leading) {
                Text(row.item.label).font(.subheadline.weight(.medium)).foregroundStyle(palette.foreground.color)
                Text(row.localizedKindLabel(locale: effectiveLocale)).font(.caption).foregroundStyle(palette.foregroundMuted.color)
            }
            Spacer()
            if opens { Image(systemName: "chevron.right").font(.system(size: 12)).foregroundStyle(palette.foregroundMuted.color) }
        }.padding(.vertical, 14).frame(maxWidth: .infinity, alignment: .leading)
    }
}
