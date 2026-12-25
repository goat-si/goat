import SwiftUI

/// Draws one route through the registry. The navigator only opens drawable routes, so a missing screen here
/// means a registration was removed while the route was on screen.
public struct GoatRouteView: View {
    @Environment(GoatNavigator.self) private var navigator
    public let route: GoatRoute

    public init(route: GoatRoute) {
        self.route = route
    }

    public var body: some View {
        if let view = navigator.registry.view(for: route) {
            view
        } else {
            Color.clear.onAppear {
                navigator.onUnregisteredRoute(route)
            }
        }
    }
}

extension View {
    /// Registers `GoatRoute` card destinations on the enclosing `NavigationStack`. Each screen is keyed by its route
    /// (`screenIdentity`), so a route replaced in place (a second file picked over a focused `ThreadFile`) draws a
    /// fresh screen instead of keeping the first route's state.
    public func goatRouteDestinations() -> some View {
        navigationDestination(for: GoatRoute.self) { route in
            GoatRouteView(route: route).id(route.screenIdentity)
        }
    }

    /// Presents the navigator's sheet and full-screen layers, starting at `level` (0 at the app root).
    public func goatPresentations(_ navigator: GoatNavigator, level: Int = 0) -> some View {
        modifier(GoatPresentationModifier(navigator: navigator, level: level))
    }
}

struct GoatPresentationModifier: ViewModifier {
    let navigator: GoatNavigator
    let level: Int

    private func layer(where isMatch: @escaping (GoatRoutePresentation) -> Bool) -> Binding<GoatPresentedLayer?> {
        Binding(
            get: {
                guard navigator.presentations.indices.contains(level) else { return nil }
                let layer = navigator.presentations[level]
                return isMatch(layer.root.presentation) ? layer : nil
            },
            set: { next in
                // A swipe-down or system dismissal closes this layer and every layer above it.
                if next == nil, navigator.presentations.count > level {
                    navigator.presentations.removeSubrange(level...)
                }
            }
        )
    }

    func body(content: Content) -> some View {
        #if os(iOS)
        content
            .sheet(item: layer { $0.isModal && $0 != .fullScreenModal }) { layer in
                GoatPresentedLayerView(navigator: navigator, level: level)
                    .goatSheetPresentation(layer.root.presentation, sizing: GoatSheetSizing.sizing(for: layer.root.name))
                    .background { if navigator.presentationHoldsGuardedRoute { GoatSheetLock() } }
            }
            .fullScreenCover(item: layer { $0 == .fullScreenModal }) { _ in
                GoatPresentedLayerView(navigator: navigator, level: level)
                    .modifier(DemoModePillInset())
            }
        #else
        content
            .sheet(item: layer { $0.isModal }) { layer in
                GoatPresentedLayerView(navigator: navigator, level: level)
                    .goatSheetPresentation(layer.root.presentation, sizing: GoatSheetSizing.sizing(for: layer.root.name))
                    .background { if navigator.presentationHoldsGuardedRoute { GoatSheetLock() } }
            }
        #endif
    }
}

/// Holds the sheet it stands in. `interactiveDismissDisabled(false)` around a sheet would also undo the lock a page sets for itself, so the
/// host says nothing while it has no reason to hold the sheet.
private struct GoatSheetLock: View {
    var body: some View { Color.clear.interactiveDismissDisabled() }
}

/// One presented layer: its own stack, with the next layer presented from it.
struct GoatPresentedLayerView: View {
    let navigator: GoatNavigator
    let level: Int

    var body: some View {
        if navigator.presentations.indices.contains(level) {
            NavigationStack(path: layerPath) {
                GoatRouteView(route: navigator.presentations[level].root)
                    .goatRouteDestinations()
            }
            .goatPresentations(navigator, level: level + 1)
            .modifier(GoatLinkAlertModifier(navigator: navigator, level: level + 1))
            .environment(navigator)
        }
    }

    /// The layer's stack, safe while the layer is being dismissed.
    private var layerPath: Binding<[GoatRoute]> {
        Binding(
            get: { navigator.presentations.indices.contains(level) ? navigator.presentations[level].path : [] },
            set: { next in
                if navigator.presentations.indices.contains(level) {
                    navigator.presentations[level].path = next
                }
            }
        )
    }
}

extension View {
    /// RN `sheetAllowedDetents` and `sheetGrabberVisible` as SwiftUI presentation detents.
    @ViewBuilder
    func goatSheetPresentation(_ presentation: GoatRoutePresentation, sizing: GoatSheetSizing = .host) -> some View {
        if case .formSheet(let detents, let grabberVisible) = presentation {
            if sizing == .content {
                // The route's own view sets its detents (see GoatSheetSizing).
                self.presentationDragIndicator(grabberVisible ? .visible : .hidden)
            } else if detents == [.fitToContents] {
                self.modifier(GoatFitToContentsSheet())
                    .presentationDragIndicator(grabberVisible ? .visible : .hidden)
            } else {
                self.modifier(GoatDetentSheet(detents: detents))
                    .presentationDragIndicator(grabberVisible ? .visible : .hidden)
            }
        } else {
            self
        }
    }
}

/// Who sizes a presented sheet. Most routes take the host's detents from the route table. The model and settings
/// pickers are `ComposerModelPickerSheet`, which sizes its own sheet as RN's settings sheet does (the compact effort
/// height, then large for the models, ThreadSettingsStages.tsx:45-49); the host's fit-to-contents sizing would pin
/// the presented NavigationStack to an ideal height UIKit's stack does not have, and the sheet drew blank.
public enum GoatSheetSizing: Sendable, Equatable {
    case host
    case content

    public static func sizing(for name: GoatRouteName) -> GoatSheetSizing {
        switch name {
        case .threadSettingsSheet, .threadModelPicker, .newTaskThreadSettings, .newTaskModelPicker: return .content
        default: return .host
        }
    }
}

extension GoatSheetDetent {
    var swiftUIDetent: PresentationDetent {
        switch self {
        case .fraction(let value): return .fraction(value)
        case .large, .fitToContents: return .large
        }
    }
}

/// RN opens a sheet at `sheetAllowedDetents[0]` (the smaller fraction from `formSheetDetents`); SwiftUI would
/// open a multi-detent sheet at its largest detent, so the first detent is selected explicitly.
struct GoatDetentSheet: ViewModifier {
    let detents: [GoatSheetDetent]
    @State private var selection: PresentationDetent

    init(detents: [GoatSheetDetent]) {
        self.detents = detents
        _selection = State(initialValue: (detents.first ?? .large).swiftUIDetent)
    }

    func body(content: Content) -> some View {
        content.presentationDetents(Set(detents.map(\.swiftUIDetent)), selection: $selection)
    }
}

/// RN `sheetAllowedDetents: "fitToContents"`: the sheet is as tall as its content.
struct GoatFitToContentsSheet: ViewModifier {
    @State private var height: CGFloat = 320

    func body(content: Content) -> some View {
        content
            .fixedSize(horizontal: false, vertical: true)
            .onGeometryChange(for: CGFloat.self) { proxy in
                proxy.size.height
            } action: { newHeight in
                if newHeight > 0 { height = newHeight }
            }
            .presentationDetents([.height(height)])
    }
}

extension GoatRoute {
    /// What a pushed screen is keyed by: the route, except a file's line. The same file at another line moves the
    /// open file screen to that line instead of building a new one (RN keys only the source view by the line,
    /// `ThreadFilesRouteScreen.tsx:243,585-593`).
    public var screenIdentity: GoatRoute {
        if case .threadFile(let context, let path, _) = self { return .threadFile(context, path: path) }
        return self
    }
}
