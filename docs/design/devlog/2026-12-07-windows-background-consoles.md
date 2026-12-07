# Windows background consoles

Baseline for the symptom comparison is `48779df28a`. The implementation starts at
`cf3d0b0499`. The owner reported visible Terminal windows at startup and during polling.

1. Build the baseline host and exercise it with a disposable project, data directory and port.
   Record helper process ancestry and visible top-level windows separately.
2. Cover background Rust, Node and Go command construction. Preserve pseudoconsole
   ownership for interactive terminals, updater job flags and process lifetime.
3. Test a headless scheduled action using a uniquely named disposable task. Check both
   legacy and wrapped ownership before migrating a task. Reject unrelated actions.
4. Add source ratchets with positive and negative fixtures. Run the Windows build and
   repeat the desktop and task probes, observing each for three minutes.
5. Obtain Terra review, verify fast CI at the PR head and record the landed squash.

NOT RUN: baseline and candidate runtime probes, source ratchets, review and CI.
