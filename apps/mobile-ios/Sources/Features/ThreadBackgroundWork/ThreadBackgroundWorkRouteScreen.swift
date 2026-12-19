import SwiftUI

/// RN ThreadBackgroundWorkSheet.tsx:48–149, 151–201.
public struct ThreadBackgroundWorkRouteScreen: View {
    @State private var model: ThreadBackgroundWorkViewModel
    private let navigator: GoatNavigator
    @Environment(\.goatPalette) private var palette

    public init(ref: GoatThreadRef, client: any GoatCoreClientProtocol, navigator: GoatNavigator) {
        _model = State(initialValue: ThreadBackgroundWorkViewModel(environmentID: ref.environmentId, threadID: ref.threadId, client: client))
        self.navigator = navigator
    }

    public var body: some View {
        content.background(palette.sheet.color)
            .navigationTitle("Background work")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: closePlacement) {
                    Button { navigator.goBack() } label: { Image(systemName: "xmark") }
                        .tint(palette.foreground.color).accessibilityLabel("Close background work")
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
                Text("Could not load background work").font(.headline)
                Text(message).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                Button("Retry") { model.prepareRetry() }
            }.padding(24).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        case .empty:
            Text("Nothing running in the background.").font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top).padding(.top, 24)
        case .loaded:
            ScrollView {
                VStack(spacing: 0) {
                    ForEach(model.work.flatMap(presentThreadBackgroundWork)?.rows ?? []) { row in
                        let route = backgroundWorkChildRoute(environmentID: model.environmentID, childThreadID: row.childThreadID,
                                                             canDraw: navigator.registry.canDraw)
                        if let route {
                            Button { navigator.goBack(); navigator.navigate(route) } label: { rowContent(row, opens: true) }
                                .buttonStyle(.plain).accessibilityLabel("Open subagent \(row.item.label)")
                        } else { rowContent(row, opens: false) }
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
                Text(row.kindLabel).font(.caption).foregroundStyle(palette.foregroundMuted.color)
            }
            Spacer()
            if opens { Image(systemName: "chevron.right").font(.system(size: 12)).foregroundStyle(palette.foregroundMuted.color) }
        }.padding(.vertical, 14).frame(maxWidth: .infinity, alignment: .leading)
    }
}
