# Desktop shortcut and web-app guards

Base: `bec0cc128d77a37a83210dc18d151b9f77c22105`.

- Destructive system shortcuts require `destructive: true` even when strict input guards are off; pass it only when the person asked for the action. Tabs ignore the option like `send`.
- Safari and Orion web-app bundle IDs are refused for desktop input and binding; use `screen.openTab({ url })` or ask the person.
- The screen-cell regression first failed on the unchanged prelude because the option was treated as a target, and passed after forwarding was added.
- NOT RUN: packaged-app live verification and independent security review; these remain for the coordinator before merge.
