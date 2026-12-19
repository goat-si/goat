# Android local alert preference

Base: `fc2a56fb984`. The Android notification settings switch uses a device-local preference, defaulting on, and asks for notification permission from the switch on Android 13 and later. Both local alert feeds consult the same preference before posting. System permission is refreshed on resume; the system settings action remains available when notifications are disabled. Preview settings retain their service-driven behavior.

Regression coverage in `apps/mobile-android/app/src/test/java/si/goat/mobile/PhoneAlertDeliveryTest.kt` covers persistence and suppression of both feeds. The tests were written before the implementation.

NOT RUN: Gradle tests, build, emulator/device permission flow, screenshot, and independent review; the lane brief assigns Gradle to the lead and prohibits builds, devices, and children. Red-first behavior has not been executed.
