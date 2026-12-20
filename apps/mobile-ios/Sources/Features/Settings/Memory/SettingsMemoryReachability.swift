import Foundation

/// RN memoryReachability.logic.ts:15-31: GOAT 2 uses its Pen route and phone capability;
/// older environments advertise their Memory protocol in their environment capabilities.
public enum SettingsMemoryReachability {
    public static func isGoat2Available(isGoat2Pen: Bool, phoneCapabilities: [String]) -> Bool {
        isGoat2Pen && phoneCapabilities.contains("host_memory")
    }

    public static func isReachable(
        legacyMemorySupported: Bool,
        isGoat2Pen: Bool,
        phoneCapabilities: [String]
    ) -> Bool {
        legacyMemorySupported || isGoat2Available(isGoat2Pen: isGoat2Pen, phoneCapabilities: phoneCapabilities)
    }
}
