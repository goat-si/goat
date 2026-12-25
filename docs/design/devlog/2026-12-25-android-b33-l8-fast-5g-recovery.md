# Android .33 lane L8: fast recovery on 5G for Threads, Bot Chat and images

## Goal

A phone on 5G with full signal no longer stays on "Slow connection · Showing saved messages" for a minute. When the connection
died without a word, Threads, Bot Chat and images find out within seconds and go on over a new one.

## Baseline & Audit Evidence

Base `goat2` at 039284051d. Reported by the owner on 2026-12-25: recovery on 5G is far too slow in Threads and Bot Chat, and images
keep spinning. Read in the code of that base:

| Where | What it waited for |
|---|---|
| `core/transport/LiveGoatCoreClientReconnect.kt` | 45 s of silence and 10 s for an answer before a dead connection was closed, 35 s for a dial, 60 s after five failed dials, up to 30 s between two dials |
| `core/rpc/LiveThreadOpenLoader.kt` | 30 s for the newest page, 60 s while anything arrived. A page that failed over a working connection waited for Retry |
| `core/transport/LiveRemoteThreadRecovery.kt` | up to 30 s between two tries for a thread behind another computer |
| `features/bots/chat/GoatBotFullViewModel.kt` | nothing: a chat that failed over a working connection was not loaded again |
| `features/bots/LiveGoatBotOutbox.kt` | up to 30 s between two tries to send |
| `core/ffi/LivePenHttp.kt` | 125 s for a download, also after its connection was gone. `UnifiedMediaCache.withSingleFlight` kept every retry of the same image behind it |
| Message, tool and Markdown images | nothing: the effect that loads an image did not know about the connection, so a new one changed nothing |

Pings: `UniFFIPenSocketProxy.handleFrame` answers a `ping` and drops it, so it never counted as a sign of life in the app. The
runtime itself did not check this. It does now.
