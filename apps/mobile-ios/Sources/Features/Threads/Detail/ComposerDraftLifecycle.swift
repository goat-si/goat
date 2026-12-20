import Foundation
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Coordinates flushing debounced composer drafts when leaving a thread composer or leaving the foreground
/// (RN `state/use-composer-drafts.ts:1009-1025`).
public enum ComposerDraftLifecycle {
    public static var willResignActiveNotificationName: Notification.Name {
        #if canImport(UIKit)
        UIApplication.willResignActiveNotification
        #elseif canImport(AppKit)
        NSApplication.willResignActiveNotification
        #else
        Notification.Name("ComposerDraftLifecycleWillResignActive")
        #endif
    }

    public static func handleComposerDisappear(store: ComposerDraftStore?) {
        store?.flushIfPending()
    }

    public static func handleScenePhaseChange(_ phase: ScenePhase, store: ComposerDraftStore = .live) {
        guard phase != .active else { return }
        store.flushIfPending()
    }
}

/// Observes `willResignActiveNotification` at app scope so debounced draft writes survive leaving a thread
/// and immediately backgrounding or terminating the app within the 200 ms debounce window.
public final class ComposerDraftLifecycleObserver: @unchecked Sendable {
    private let notificationCenter: NotificationCenter
    private var token: (any NSObjectProtocol)?

    public init(
        store: ComposerDraftStore = .live,
        notificationCenter: NotificationCenter = .default,
        notificationName: Notification.Name = ComposerDraftLifecycle.willResignActiveNotificationName
    ) {
        self.notificationCenter = notificationCenter
        self.token = notificationCenter.addObserver(
            forName: notificationName,
            object: nil,
            queue: nil
        ) { _ in
            store.flushIfPending()
        }
    }

    deinit {
        if let token {
            notificationCenter.removeObserver(token)
        }
    }
}
