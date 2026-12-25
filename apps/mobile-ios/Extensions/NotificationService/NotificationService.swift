import Foundation
import UserNotifications

/// Opens a sealed alert before iOS shows it. The push itself says "GOAT / New notification", and that is what stays
/// when the alert cannot be opened: no key yet, a phone that was not unlocked since it started, a changed envelope or no
/// time left.
@objc(NotificationService)
final class NotificationService: UNNotificationServiceExtension {
    private let lock = NSLock()
    private var finish: ((UNNotificationContent) -> Void)?
    private var fallback: UNNotificationContent?

    override func didReceive(_ request: UNNotificationRequest, withContentHandler contentHandler: @escaping (UNNotificationContent) -> Void) {
        let original = request.content
        // Without a key for this phone the relay writes a fixed English sentence for the kind of alert.
        guard SealedPushEnvelope.isPresent(in: original.userInfo) else {
            let suite = SealedPushStorage.ofBundle(Bundle.main.infoDictionary)?.defaultsSuite
            return contentHandler(SealedPushContent.unsealed(
                original, quietBurst: { PhoneAlertBurst.isQuiet(suite.flatMap { UserDefaults(suiteName: $0) }) }, words: Self.words))
        }
        lock.withLock {
            finish = contentHandler
            fallback = SealedPushContent.neutral(original, silent: false, words: Self.words)
        }
        guard let storage = SealedPushStorage.ofBundle(Bundle.main.infoDictionary) else { return deliver(nil) }
        let outcome = SealedPushProcessor(storage: storage).process(original.userInfo)
        deliver(SealedPushContent.content(for: outcome, original: original, privacy: storage.privacy,
                                          quietBurst: { PhoneAlertBurst.isQuiet(UserDefaults(suiteName: storage.defaultsSuite)) }, words: Self.words))
    }

    override func serviceExtensionTimeWillExpire() { deliver(nil) }

    private static func words(_ key: String) -> String { Bundle.main.localizedString(forKey: key, value: nil, table: nil) }

    /// Answers once, with the neutral alert when there is nothing better.
    private func deliver(_ content: UNNotificationContent?) {
        let (handler, neutral) = lock.withLock { () -> (((UNNotificationContent) -> Void)?, UNNotificationContent?) in
            defer { finish = nil }
            return (finish, fallback)
        }
        if let handler, let content = content ?? neutral { handler(content) }
    }
}
