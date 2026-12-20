import Foundation

/// apps/mobile/src/features/settings/SettingsMemoryRouteScreen.logic.ts:56-62 and
/// packages/client-runtime/src/memoryPresentation.ts:211-221 preserve pending re-enrollments.
public enum SettingsMemoryOwnerSelection {
    public static func toggle(active: [String], pending: [String], id: String) -> [String] {
        var seen = Set<String>()
        let desired = (active + pending).filter { seen.insert($0).inserted }
        return desired.contains(id) ? desired.filter { $0 != id } : desired + [id]
    }
}
