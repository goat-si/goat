# Android phone alert posting

The live Android socket now hands host `phone_alert` frames to a local notification poster. The poster validates required fields, suppresses foreground alerts, checks notification permission, deduplicates recent socket events, and uses generic public lock-screen copy. Full mode accepts only the host preview through the shared bounded plain-line sanitizer.

NOT RUN: Gradle, Android device and notification permission checks (lead owns verification). The older bot-attention feed, cross-feed push deduplication, tap routing and background delivery when the live socket is disconnected remain unimplemented. Independent security review and native screenshot evidence remain outstanding.
