# Keep idle work out of the first Bot chat render

Before `627f6486f3b`, opening a Bot chat could schedule Thread and Notes module evaluation while
the requested conversation was still arriving. GOAT 1 `bd37d35b333` imported both conversation
routes eagerly in `apps/mobile/src/Stack.tsx:74,135`.

In `9ebc7bbd648` through `8f21e1814ed`, the shell passes the existing route preload hold into the
Bot route. The list and the focused chat can both hold it. Last release schedules the parked work
once. Direct navigation, links and explicit route loads never wait. Only the visible single chat in
a connected foreground session consults history status and error for this optimization. Leaving,
a usable history, a failure or a four-second limit releases the hold. Changing chats starts a fresh
interval. With multiple open chats the route does not know the visible tab and leaves scheduling
alone. A main profile that has not arrived yet is treated as a single session.

On `661801afbea`, both the route and `state/prepare-conversation.ts` use the same open-tab rule
from `mobileBotChatTabs.ts`. The session always counts, including for old profiles that omit it.
Closed tabs do not count. Checking the rule avoids constructing the full list of open thread IDs.

Initial tests reproduced evaluation during the wait. Follow-ups caught the timer spanning two
chats and unnecessary status reads off screen. The integration run covering these cases, both
release orders, selection, ownership and navigation passed 124 tests across 12 files.

NOT RUN: physical phone or a timing claim for multi-chat conversations.
