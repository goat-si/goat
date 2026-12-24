import Foundation

/// Words of the device options menu in the app's nine languages (Resources/Localizable.xcstrings).
enum DevicePreviewL10n {
    enum Key: String, CaseIterable, Sendable {
        case devices = "device_preview_devices"
        case options = "device_preview_options"
        case retryHost = "device_preview_retry_host"
        case checkVersions = "device_preview_check_versions"
        case versions = "device_preview_versions"
        case reload = "device_preview_reload"
        case back = "device_preview_back"
        case appSwitcher = "device_preview_app_switcher"
        case rotate = "device_preview_rotate"
        case shutDown = "device_preview_shut_down"
        case shuttingDown = "device_preview_shutting_down"
        case shutDownFailed = "device_preview_shut_down_failed"
        case remove = "device_preview_remove"
        case removing = "device_preview_removing"
        case removeFailed = "device_preview_remove_failed"
        case removeUnsupported = "device_preview_remove_unsupported"
    }

    static func string(_ key: Key, locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(forKey: key.rawValue, defaultValue: key.rawValue, locale: locale)
    }
}
