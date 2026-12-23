import Foundation
#if canImport(UIKit)
import UIKit
#endif

/// Keeps the screen on while the person talks: auto-lock would cut a dictation or a call short (RN VoiceInputProvider.tsx).
/// Several can hold it at once. The last one to let go gives the app back the setting it had.
@MainActor
public final class VoiceScreenAwake {
    static let shared = VoiceScreenAwake(
        read: {
            #if os(iOS)
            UIApplication.shared.isIdleTimerDisabled
            #else
            false
            #endif
        },
        write: { isDisabled in
            #if os(iOS)
            UIApplication.shared.isIdleTimerDisabled = isDisabled
            #endif
        }
    )

    private let read: () -> Bool
    private let write: (Bool) -> Void
    private var holders: Set<UUID> = []
    private var before = false

    init(read: @escaping () -> Bool, write: @escaping (Bool) -> Void) {
        self.read = read
        self.write = write
    }

    fileprivate func set(_ id: UUID, holds: Bool) {
        guard holds != holders.contains(id) else { return }
        if holds {
            if holders.isEmpty {
                before = read()
                write(true)
            }
            holders.insert(id)
        } else {
            holders.remove(id)
            if holders.isEmpty { write(before) }
        }
    }

    /// One owner's share. It ends with the owner, also when nobody said so.
    final class Hold: Sendable {
        private let id = UUID()
        private let awake: VoiceScreenAwake

        init(_ awake: VoiceScreenAwake) { self.awake = awake }
        deinit {
            let (id, awake) = (id, awake)
            Task { @MainActor in awake.set(id, holds: false) }
        }

        @MainActor func set(_ holds: Bool) { awake.set(id, holds: holds) }
    }
}
