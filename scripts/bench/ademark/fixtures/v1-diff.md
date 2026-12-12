ademark 111111111111 -> 222222222222: FAIL (A1_cold_start_s, A6_idle_cpu_pct)

| metric | unit | before | after | delta | delta % | rule | status |
|---|---|---:|---:|---:|---:|---|---|
| A1_cold_start_s | s | 1.5 | 1.6 | +0.1 | +6.667% | <= +5% | regression |
| A2_relaunch_s | s | - | - | - | - | report | not-measured |
| A4_first_word_ms | ms | - | - | - | - | report | not-measured |
| A5_at_rest_mb | MB | 400 | 420 | +20 | +5% | <= +30 MB | pass |
| A6_idle_cpu_pct | pct | 0.3 | 0.5 | +0.2 | +66.667% | <= +0.15 pct | regression |
| A7_under_load_mb | MB | - | - | - | - | report | not-measured |
| A8_typing_lag_p95_ms | ms | - | - | - | - | report | not-measured |
| A9_ghost_weight_mb | MB | - | - | - | - | <= 0 | not-measured |
| A10_per_thread_mb | MB | - | - | - | - | report | not-measured |
| A11_long_thread_ms | ms | - | - | - | - | report | not-measured |
| B1_hello_tokens | tokens | - | - | - | - | report | not-measured |
| B1_sidecall_tokens | tokens | 0 | 0 | 0 | - | <= 0 | pass |
| GPU_iosurface_regions | count | - | - | - | - | report | not-measured |
| H1_host_announce_ms | ms | 41.2 | 40 | -1.2 | -2.913% | report | info |
| H2_host_ready_ms | ms | 55 | 52 | -3 | -5.455% | report | info |
| H3_host_rss_mb | MB | 38.5 | 39 | +0.5 | +1.299% | report | info |
| H4_host_children | count | 1 | 1 | 0 | 0% | report | info |
