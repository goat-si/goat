import SwiftUI
import os

/// Maps RN route names to the native screens that draw them. A feature lane registers its screen once, in
/// `GoatAppDestinations.register(into:workspace:)` (App layer), with one line:
///
/// ```swift
/// registry.register(.settingsUsage) { _ in UsageScreenView(client: workspace.client) }
/// ```
///
/// The navigator refuses a route whose name has no registration (see `GoatNavigator.onUnregisteredRoute`):
/// nothing is pushed and Debug builds stop on an assertion, so a missing screen is never covered by a
/// placeholder.
@MainActor
@Observable
public final class GoatDestinationRegistry {
    public typealias Builder = @MainActor (GoatRoute) -> AnyView?

    private var builders: [GoatRouteName: Builder] = [:]
    /// Names whose registration draws every route, so `canDraw` answers without building the screen.
    private var drawsEveryRoute: Set<GoatRouteName> = []

    public init() {}

    /// Registers a screen that draws every route with this name.
    public func register<Content: View>(
        _ name: GoatRouteName,
        @ViewBuilder _ content: @escaping @MainActor (GoatRoute) -> Content
    ) {
        builders[name] = { route in AnyView(content(route)) }
        drawsEveryRoute.insert(name)
    }

    /// Registers a screen that draws only some params of a route (it returns `nil` for the rest). Used while a
    /// route's params are split between lanes, e.g. `Thread` drafts versus existing threads.
    public func registerPartial(_ name: GoatRouteName, _ builder: @escaping Builder) {
        builders[name] = builder
        drawsEveryRoute.remove(name)
    }

    public func unregister(_ name: GoatRouteName) {
        builders[name] = nil
        drawsEveryRoute.remove(name)
    }

    public func isRegistered(_ name: GoatRouteName) -> Bool {
        builders[name] != nil
    }

    public var registeredNames: Set<GoatRouteName> {
        Set(builders.keys)
    }

    /// The screen for a route, or `nil` when no registration draws it.
    public func view(for route: GoatRoute) -> AnyView? {
        builders[route.name]?(route)
    }

    /// Whether a screen exists for the route. Headers and menus ask this on every redraw, so a screen is built only
    /// for a partial registration, whose builder is the one that knows.
    public func canDraw(_ route: GoatRoute) -> Bool {
        drawsEveryRoute.contains(route.name) || view(for: route) != nil
    }
}
