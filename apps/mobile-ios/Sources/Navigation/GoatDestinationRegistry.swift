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

    public init() {}

    /// Registers a screen that draws every route with this name.
    public func register<Content: View>(
        _ name: GoatRouteName,
        @ViewBuilder _ content: @escaping @MainActor (GoatRoute) -> Content
    ) {
        builders[name] = { route in AnyView(content(route)) }
    }

    /// Registers a screen that draws only some params of a route (it returns `nil` for the rest). Used while a
    /// route's params are split between lanes, e.g. `Thread` drafts versus existing threads.
    public func registerPartial(_ name: GoatRouteName, _ builder: @escaping Builder) {
        builders[name] = builder
    }

    public func unregister(_ name: GoatRouteName) {
        builders[name] = nil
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

    public func canDraw(_ route: GoatRoute) -> Bool {
        view(for: route) != nil
    }
}
