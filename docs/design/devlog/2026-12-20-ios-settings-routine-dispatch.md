# Scheduled task dispatch in Settings

B1 I04 combines iOS d77ea64bdb1 and #6787 aa32062792. The RN reference is 262794c8b540.
This change affects grants and destructive confirmation. The existing routine client and cutover gate stay in place.

- Check the app navigator from GOAT Bot Home through Scheduled tasks into New and Edit. Keep the Settings root unchanged.
- In SettingsScheduledTaskEditorModel, drop grants before changing computers and check the current selection, connection and grant generation at dispatch. Compare SettingsScheduledTasksRouteScreen.tsx lines 383–398 and 593–619.
- In SettingsScheduledTasksModel, invalidate all affected hosts before reading any of them. Verify with held reads and a disconnected host. Keep toggle and run permissions separate from edit and delete as in lines 1226–1266.
- Consume the displayed delete confirmation in the button action before SwiftUI dismisses it. Refuse stale, cancelled and duplicate actions. See lines 1372–1386.
- Guard save and retain the host task ID if notification policy read-back differs. Retry only changed fields. See lines 681–721.
- Use focused Swift tests with warnings as errors. Device and wider checks belong to consolidated QA.
