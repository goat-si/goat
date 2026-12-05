# Lane goat2_fleet_macos_memory_pressure

Owner request 2026-12-05 (widened the same day to Linux and Windows): GOAT 2's host pressure and fleet readings over-report memory trouble on Macs, because
macOS uses memory aggressively (file cache, compressed memory, swap). This lane researches how macOS and good
monitors measure memory trouble, audits every place GOAT 2 reads memory, and moves macOS onto the kernel's own
pressure level and swap traffic, with Activity Monitor's available memory where the UI shows memory.

Class C3 (host pressure feeds run admission and placement): full review for the Rust slice, light check for the
TS slice.

## Findings in one paragraph

On a Mac, free pages are not a pressure signal: the kernel keeps them near zero on purpose and declares trouble
itself through `kern.memorystatus_vm_pressure_level` (1 normal, 2 warn, 4 critical), which is what Activity
Monitor's green/yellow/red graph, Chromium, Firefox and the Stats app read. GOAT 1 and GOAT 2 instead judged memory
by "free + inactive + speculative pages" under 10% (elevated) or 5% (critical). Recorded on a real 32 GB Mac mini,
that reading said **21% free (ok)** while the kernel was at **warn**, and **11.5% free (ok)** while the kernel was
**critical with 48 GB of swap in use and 224 MiB/s of swap traffic**; and it said **13 GB free** on a Mac whose
kernel was normal and whose Activity Monitor would show **25 GB available** (22 GB of build output cached on the
active list). Host logs on the four Macs (juns-MacBook-Pro, mac-studio, macbookpro2, macmini-ts) show that every
pressure episode recorded since 2026-12-03 came from load or CPU, never from memory, so the "elevated" the owner
saw on Macs was load; the memory reading was wrong in both directions but had not yet been the trigger.

## 1. How macOS signals memory trouble (research)

Sources: Aside research run 2026-12-05 (XNU pinned at
[f6217f891ac0](https://github.com/apple-oss-distributions/xnu/commit/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea)),
checked against system_cmds `vm_stat.c` by hand.

- **The kernel's level.** `sysctl kern.memorystatus_vm_pressure_level` returns 1 normal, 2 warn, 4 critical
  (internal normal/warning/urgent/critical 0-3; urgent reads as warn).
  [sysctl handler](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/bsd/kern/kern_memorystatus_notify.c#L1884-L1910),
  [translation](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/bsd/kern/kern_memorystatus_notify.c#L1775-L1804),
  [flag values](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/bsd/sys/event_private.h#L296-L305).
- **How the kernel decides.** With the compressor active, N = active + inactive + free + speculative pages and
  A = N + pages the compressor occupies. Warn when N drops under the compaction threshold (10A/20 on Macs over
  3 GiB); critical when the compressor is nearly out of space or N drops under 1.2 x the swap-unthrottle threshold
  (10A/35). It returns to normal only when N is 20% above the warn threshold. Critical does not need swap to be
  full. So the level is about how hard the compressor and swapper are working, not about free pages.
  [transition tests](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/osfmk/vm/vm_pageout.c#L10296-L10362),
  [thresholds](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/osfmk/vm/vm_compressor_xnu.h#L435-L465),
  [macOS defaults](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/osfmk/vm/vm_compressor.c#L1062-L1079),
  [compaction and swapping](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/doc/vm/memorystatus_notify.md#L55-L71),
  [page-count macros](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/osfmk/vm/vm_page.h#L1526-L1551).
- **Events.** `DISPATCH_SOURCE_TYPE_MEMORYPRESSURE` delivers NORMAL (0x01), WARN (0x02) and CRITICAL (0x04); the
  handler's data ORs pending flags, so it is not a fresh reading of the level.
  [Apple](https://developer.apple.com/documentation/dispatch/dispatch_source_type_memorypressure),
  [libdispatch](https://github.com/apple-oss-distributions/libdispatch/blob/2361ffb78a76f7ee488cd052eb0bc5c767118bf9/src/event/event_kevent.c#L2771-L2789).
  GOAT samples every 30 s, so it reads the sysctl; events are not needed.
- **vm_stat and `host_statistics64(HOST_VM_INFO64)`.** vm_stat prints "Pages free" as `free_count - speculative_count`
  (Mach's free_count includes speculative pages), "File-backed pages" = `external_page_count`, "Anonymous pages" =
  `internal_page_count`, "Pages occupied by compressor" = `compressor_page_count` (RAM the compressor uses),
  "Pages stored in compressor" = `total_uncompressed_pages_in_compressor`, and lifetime "Swapins"/"Swapouts" in page
  units. "Pageins"/"Pageouts" are the pager's counters, not swap.
  [vm_stat.c:127-153](https://github.com/apple-oss-distributions/system_cmds/blob/408bba7453608006b89772db185defbac8fe2fd0/vm_stat/vm_stat.c#L127-L153),
  [vm_statistics.h](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/osfmk/mach/vm_statistics.h#L142-L177),
  [free_count accounting](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/osfmk/kern/host.c#L809-L830),
  [swap-in accounting](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/osfmk/vm/vm_compressor_backing_store.c#L1698-L1709).
- **Swap size vs swap rate.** `vm.swapusage` (struct xsw_usage, MiB in the CLI) is how much swap exists now. macOS
  keeps swap files after the pressure that made them has passed, so swap size alone says little; swap traffic
  (pages moving in and out per second) is what a person feels.
  [sysctl formatter](https://github.com/apple-oss-distributions/system_cmds/blob/408bba7453608006b89772db185defbac8fe2fd0/sysctl/sysctl.c#L1010-L1025),
  [kernel handler](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/bsd/kern/kern_sysctl.c#L4098-L4128).
  Measured: on all four Macs at rest the swap counters did not move over 40 s (0 MiB/s), although mac-studio and
  macmini-ts had swapped in about 290 GiB and 460 GiB since boot.
- **Activity Monitor.** Apple defines Memory Pressure from free memory, swap rate, wired memory and file cache,
  green = efficient, yellow = may eventually need more RAM, red = needs more RAM; Memory Used = App Memory + Wired +
  Compressed; Cached Files = file cache in otherwise unused RAM.
  [Memory tab](https://support.apple.com/guide/activity-monitor/view-memory-usage-actmntr1004/mac),
  [colors](https://support.apple.com/guide/activity-monitor/check-if-your-mac-needs-more-ram-actmntr34865/mac).
  The common formula that matches it: App Memory = (internal - purgeable) pages, Wired = wire_count, Compressed =
  compressor_page_count, Cached Files = external + purgeable; available = physical - Memory Used.
  [Hammerspoon](https://www.hammerspoon.org/2/main/ts/functions/hs.hostinfo.memoryUsage.html),
  [SiliconScope](https://github.com/kennss/SiliconScope/blob/main/Sources/SiliconScopeCore/MemorySampler.swift).

## 2. How good tools measure it

- **Stats (exelban)**: used = active + inactive + speculative + wired + compressed - purgeable - external (the same
  as App + Wired + Compressed); pressure from `kern.memorystatus_vm_pressure_level` (2 warn, 4 critical); swap from
  `vm.swapusage` and the Mach swapins/swapouts.
  [readers.swift](https://github.com/exelban/stats/blob/78482c84ba461677305cd3a57142a0c12b4e461d/Modules/RAM/readers.swift#L37-L105)
- **htop** (upstream main): used = wired + (internal - purgeable) + compressor; inactive, speculative and purgeable
  are cache. [Platform.c](https://github.com/htop-dev/htop/blob/b9dc8aae875cfe2f6f21131bd86c56b8b4c8ef6d/darwin/Platform.c#L417-L456)
- **btop**: used = active + wired, cached = external.
  [btop_collect.cpp](https://github.com/aristocratos/btop/blob/dff655f59e11bd0a571df43ca9128a96466c35bf/src/osx/btop_collect.cpp#L1249-L1256)
- **psutil / Glances**: available = inactive + free (the same shape GOAT 1 used); no pressure signal.
  [psutil mem.c](https://github.com/giampaolo/psutil/blob/9eea97dd6f1d16ea33f5144c8925f1ce7a0688e1/psutil/arch/osx/mem.c#L22-L81),
  [_psosx.py](https://github.com/giampaolo/psutil/blob/9eea97dd6f1d16ea33f5144c8925f1ce7a0688e1/psutil/_psosx.py#L91-L105)
- **Prometheus node_exporter (darwin)**: exports active, compressed, inactive, wired, free, internal, purgeable,
  swap used/total; no available or pressure metric (and its "swapped" counters are Mach pageins/pageouts).
  [meminfo_darwin.go](https://github.com/prometheus/node_exporter/blob/4c07a6a04e9be602e02e6e1da11314d85076557a/collector/meminfo_darwin.go#L43-L87)
- **Chromium**: subscribes to the dispatch source and rereads the sysctl; warn -> moderate, critical -> critical.
  [memory_pressure_monitor_mac.cc](https://github.com/chromium/chromium/blob/6e80b8a378765b0e699e6f23ad6dd2588e060b02/base/memory/memory_pressure_monitor_mac.cc#L30-L71),
  [newer evaluator](https://github.com/chromium/chromium/blob/b9411638a37b329cd0884919f1785cf42c679ae8/components/memory_pressure/system_memory_pressure_evaluator_mac.cc#L20-L135)
- **Firefox**: acts on the OS level (critical by default, warn behind a pref); no RAM-percentage threshold.
  [AvailableMemoryWatcherMac.cpp](https://github.com/mozilla-firefox/firefox/blob/e3e659aa94877a4264ea0c3ccef346819620df1e/xpcom/base/AvailableMemoryWatcherMac.cpp#L365-L507)
- **Docker Desktop / Colima**: Docker gives its VM 50% of host RAM and 1 GB swap by default and asks for more when
  it slows down; Colima starts at 2 GiB. Both size a VM; neither judges host pressure.
  [Docker settings](https://github.com/docker/docs/blob/183a94a67c3f632ac8c7ab28efbcd03cccd68c55/content/manuals/desktop/settings-and-maintenance/settings.md#L61-L77),
  [Colima](https://colima.run/docs/configuration/#cpu-memory-and-disk)

## 3. Linux, for parity

- **MemAvailable** is the kernel's estimate of memory a new program can get without swapping (free pages less
  reserves plus the reclaimable part of the file cache), not MemFree + Cached.
  [commit 34e431b0ae39](https://github.com/torvalds/linux/commit/34e431b0ae398fc54ea69ff85ec700722c9da773),
  [proc.rst](https://github.com/torvalds/linux/blob/7d0a66e4bb9081d75c82ec4957c50034cb0ea449/Documentation/filesystems/proc.rst#L1103-L1114)
- **PSI** (`/proc/pressure/memory`): `some` is the share of time at least one task stalls on memory, `full` the share
  when every non-idle task does; avg10/avg60 are percentages over 10 s and 60 s.
  [psi.rst](https://github.com/torvalds/linux/blob/7d0a66e4bb9081d75c82ec4957c50034cb0ea449/Documentation/accounting/psi.rst#L34-L88)
- **What kills**: systemd-oomd kills at full avg10 > 60% held 30 s
  ([oomd-manager.h](https://github.com/systemd/systemd/blob/63511d7283d7d0e2a2fc28075481afaf1a7be8f5/src/oom/oomd-manager.h#L25-L26));
  Facebook oomd's desktop policy at full avg10 > 60% for 30 s
  ([desktop.json](https://github.com/facebookincubator/oomd/blob/492c98a6ce4de90b9718f8d06c8b4c76814bdfd3/src/oomd/etc/desktop.json#L29-L69));
  Android lmkd calls 7% "some" (70 ms per second) medium and 70% "full" critical
  ([lmkd.cpp](https://android.googlesource.com/platform/system/memory/lmkd/+/767ae2336a12f0c474b19dbd86d5bd5164dbf912/lmkd.cpp#135)).
  GOAT holding new runs must come well before a killer acts.

### 3a. Linux inside cgroups, containers and VMs

- A process finds its cgroup in `/proc/self/cgroup` (`0::/path`). `memory.max` is the hard limit (`max` = none at that
  level), `memory.current` what the cgroup holds, `memory.stat` splits it (`anon`, `file`, `inactive_file`,
  `active_file`), and `memory.pressure` is PSI for that cgroup alone.
  [cgroup v2 memory](https://docs.kernel.org/admin-guide/cgroup-v2.html#memory-interface-files),
  [PSI interface](https://docs.kernel.org/accounting/psi.html#pressure-interface)
- `/proc/pressure/memory` is the whole kernel's (the host's inside a plain container, the guest's in a VM); a cgroup
  near its own limit stalls in its `memory.pressure` while the machine's PSI stays quiet.
  [psi.c](https://github.com/torvalds/linux/blob/e5f0a698b34ed76002dc5cff3804a61c80233a7a/kernel/sched/psi.c#L1507-L1519)
- "Available" inside a cgroup is an estimate, not a kernel number: Docker stats, cAdvisor's working set and the
  kubelet all use usage - inactive_file, so available = `memory.max - (memory.current - inactive_file)`, the tightest
  limited level winning (GOAT 1 read only its own level, `HostResources.ts:184-200`).
  [Docker stats](https://docs.docker.com/reference/cli/docker/container/stats/),
  [cAdvisor](https://github.com/google/cadvisor/blob/85d18c6139a3f1fd48120c49ae44eac5aa352d86/container/libcontainer/handler.go#L831-L854),
  [kubelet signals](https://kubernetes.io/docs/concepts/scheduling-eviction/node-pressure-eviction/#memory-signals)
- That estimate counts active file cache as used. On pen-cc-03 (Cursor Cloud KVM VM, the GOAT host in a 15.7 GB
  cgroup) it left 4.7 GB while MemAvailable said 12.4 GB, because 7.4 GB of the cgroup was active file cache. So the
  lane shows the capped number (what Docker and the kubelet show) and judges pressure by the machine's MemAvailable
  plus the worst of the machine's and every limited cgroup's PSI: a cgroup really short of memory stalls on its
  limit, and that is what raises the level.
- In a VM, guest MemAvailable and PSI describe the guest only; host-side reclaim of the VM's memory or a balloon
  can slow it without guest PSI moving.
  [virtio balloon](https://github.com/torvalds/linux/blob/adc218676eef25575469234709c2d87185ca223a/drivers/virtio/virtio_balloon.c#L242-L306)

### 3b. Windows

Sources: Aside research run 2026-12-05.

- **`GlobalMemoryStatusEx`**: `ullAvailPhys` is standby + free + zeroed pages (Task Manager's Available); `ullTotalPageFile`
  is the commit limit (RAM plus paging files) and `ullTotalPageFile - ullAvailPageFile` the commit charge; they are
  not paging-file figures. [MEMORYSTATUSEX](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/ns-sysinfoapi-memorystatusex#members),
  [PERFORMANCE_INFORMATION](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-performance_information#members)
- **Commit** is a promise: allocations fail when the charge reaches the limit even with RAM left; Windows grows a
  system-managed paging file past 90%.
  [page-file sizing](https://learn.microsoft.com/en-us/troubleshoot/windows-client/performance/how-to-determine-the-appropriate-page-file-size-for-64-bit-versions-of-windows#system-managed-page-files)
- **Windows' own signal**: `CreateMemoryResourceNotification(LowMemoryResourceNotification)` stays signalled while
  available RAM is under the kernel's low threshold (historically about 32 MB per 4 GB, at most 64 MB);
  `QueryMemoryResourceNotification` reads it without blocking.
  [create](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-creatememoryresourcenotification),
  [query](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-querymemoryresourcenotification),
  [threshold text](https://github.com/microsoft/referencesource/blob/ec9fa9ae770d522a5b5f0607898044b7478574a3/System.Runtime.Caching/System/Caching/PhysicalMemoryMonitor.cs#L41-L77)
- **Paging counters**: `Memory\Page Reads/sec` and `Pages Input/sec` count hard faults, which include reading DLLs and
  mapped files, so Microsoft does not treat them as a shortage by themselves; `Paging File\% Usage` is occupancy.
  Microsoft's troubleshooting table: Available under 10% warning, under 1% or 500 MB critical; commit 80-100%
  critical. [counters](https://learn.microsoft.com/en-us/previous-versions/windows/it-pro/windows-server-2003/cc778082(v=ws.10)),
  [thresholds](https://learn.microsoft.com/en-us/troubleshoot/windows-server/performance/troubleshoot-performance-problems-in-windows#memory)
- **Task Manager**: In use, Modified, Standby, Free; Available = standby + free + zeroed; Committed x/y = charge /
  limit; Compressed is inside In use. [Windows support](https://jpwinsup.github.io/blog/2021/05/10/Performance/SystemResource/TaskManagerMemory/)
- **Tools**: psutil, Rust sysinfo and btop4win read `ullAvailPhys` as available; windows_exporter exports available,
  commit, standby and pages/sec; Chromium calls 1000/400 MiB available moderate/critical; Firefox acts on the
  low-memory notification only when under 200 MiB of commit remains.
  [psutil](https://github.com/giampaolo/psutil/blob/9eea97dd6f1d16ea33f5144c8925f1ce7a0688e1/psutil/arch/windows/mem.c#L23-L46),
  [sysinfo](https://github.com/GuillaumeGomez/sysinfo/blob/b5a31ced3386ad54f89c79236420b6fa00f1c73a/src/windows/system.rs#L161-L190),
  [windows_exporter](https://github.com/prometheus-community/windows_exporter/blob/0e5e39ee01d484b18bde48be84511f4d9ff15fc3/internal/collector/memory/memory.go#L322-L399),
  [Chromium](https://github.com/chromium/chromium/blob/24389bd776ca380bdef779d39231912b0e30486f/components/memory_pressure/threshold_memory_pressure_evaluator.h#L47-L56),
  [Firefox](https://github.com/mozilla-firefox/firefox/blob/4158417dea796e9d702a01e278d551921d77e9a8/xpcom/base/AvailableMemoryWatcherWin.cpp#L298-L315)
- **GOAT before this lane**: v1 read Node's `os.freemem()` on Windows (the same `ullAvailPhys`,
  `HostResources.ts:169-170`). GOAT 2 read nothing on Windows when this lane started: `host.status` on
  DESKTOP-7ITA50E showed no CPU or memory and disk 0 of 0, and the Machines card showed dashes. Lane
  goat2_win_fleet_probe landed that reading the same day (goat2 a33f2cfb3c4: GetDiskFreeSpaceExW,
  GlobalMemoryStatusEx ullAvailPhys, GetSystemTimes); this lane merges onto it and adds the commit charge and the
  low-memory event.

## 4. Recommended model (what this lane builds)

| | macOS | Linux | Windows |
|---|---|---|---|
| available memory shown | physical - (App Memory + Wired + Compressed), as Activity Monitor | MemAvailable, capped by a limited cgroup (limit - (usage - inactive_file)) | ullAvailPhys, Task Manager's Available |
| elevated | kernel level warn, or swap traffic >= 16 MiB/s | MemAvailable <= 10% (v1), or PSI some avg60 >= 10% | Available <= 10% (v1), or commit >= 90% of its limit |
| critical | kernel level critical, or swap traffic >= 128 MiB/s | MemAvailable <= 5% (v1), or PSI full avg10 >= 20% (the machine's or any limited cgroup's) | Available <= 5% (v1), commit >= 97%, or Windows' low-memory event |
| never a signal | free pages, inactive pages, file cache, swap file size | the cgroup estimate (it counts active cache as used) | hard faults alone, paging file size |

Every reading still has to hold for v1's sustain time (3 minutes) before the level rises, and everything has to
stay 20% clear for v1's recovery time (5 minutes) before it falls, so a short burst never flips admission. Swap
traffic is swap-ins plus swap-outs per second between two samples (30 s apart). Why these numbers:

- The kernel level is the ground truth on a Mac; GOAT maps it one to one (Chromium and Stats do the same).
- At rest all four Macs showed 0 MiB/s of swap traffic, and the recorded warn episode 1.6 MiB/s, so 16 MiB/s
  held for three minutes (about 3 GB moved) means the Mac is really paging; the recorded critical episode moved
  224 MiB/s, so 128 MiB/s is a thrashing machine even if the kernel has not said critical yet.
- Linux PSI thresholds sit far below the kill points above (60% full): 20% full means every task waited on memory
  for a fifth of the last 10 s; 10% some over a minute is lmkd's "medium" territory. MemAvailable keeps v1's 10/5%.
- Admission is unchanged: new runs wait only while the level is critical (owner decision 2026-11-29). Placement
  keeps excluding critical hosts and ranks the rest by level, load and running work; its memory bonus now uses
  Activity Monitor's available memory on Macs.

The thresholds are fields of the host's pressure `Settings` (`goat2-host-kit/src/pressure.rs`, defaults above, 0
turns a rate check off). Making them owner-editable through `settings.json` (GOAT 1's `fleet.pressure` key,
`packages/contracts/src/hostPressure.ts:61-128` @916b5ccc1b2, which GOAT 2 never lifted) is the follow-up contracts
slice (section 7).

## 5. Audit: every GOAT 2 memory reading (goat2 @ 6d1f0c33aa6) vs GOAT 1 @ 916b5ccc1b2

| Reading | Where | Formula before | Threshold | macOS cache / compressed counted as | GOAT 1 |
|---|---|---|---|---|---|
| available memory (probe) | `crates/goat2-fleet/src/probe.rs:196-222` | macOS free + inactive + speculative pages; Linux MemAvailable (no cgroup cap); Windows nothing (the non-unix probe returned None for CPU, memory and disk) | none (feeds the rest) | active file cache = used; inactive app memory = free; compressed = used | `HostResources.ts:68-77,168-183` (vm_stat parse, same formula; Linux MemAvailable, plus cgroup memory.max at :184-200, which GOAT 2 does not lift) |
| host pressure, memory signal | `crates/goat2-host-kit/src/pressure.rs:215-232` | available / total | elevated <= 10%, critical <= 5% | as above; the kernel level, swap and PSI unread | `pressureModel.ts:99-100,232-241`, defaults `hostPressure.ts:116-117` |
| sustain / recovery | `pressure.rs:89-90` | 3 min up, 5 min down, exit at 80% of a threshold | | | `hostPressure.ts:122-123`, `pressureModel.ts:365-408` |
| run admission | `crates/goat2-host-core/src/core/sched.rs:429-440,512-520` | the pressure level | critical holds new runs (one slot while starting) | inherits the memory signal | `EffectOutbox.ts:215-219` (start lane drops to one slot) |
| schedule refusals, title generation | `crates/goat2-host-core/src/mcp/schedule.rs:247-252`, `thread_actions/title.rs:459` | the pressure level | critical | inherits | |
| Machines card "Memory free" | `apps/web/src/settings/MachinesSettingsPage.tsx:225,298` | total - used = available | none | inherits the probe | GOAT 1 has no Machines card; its Fleet view shows used % (`fleetTelemetry.ts:79-81`) |
| HostSample used memory (fleet, mesh peers) | `crates/goat2-fleet/src/lib.rs:97-102` | total - available | none | inherits | `fleetTelemetry.ts:73-85` |
| Fleet table memory bar, thread details "Memory" row | `apps/web/src/v1/seam/goat2/fleet/FleetMachinesTable.tsx:231`, `fleetAdapter.ts:111`, `apps/web/src/v1/seam/components/chat/ThreadDetailsMachineLoad.tsx:22-37` | used / total | tone from pressure reasons | inherits | `fleetTelemetry.ts:79-81` |
| rail machine-pressure warning | `apps/web/src/v1/seam/goat2/hostLoad.ts:16-43`, `RailHostPressureWarning.tsx:56-80` | memory reasons at critical | critical only | inherits | none in v1 (upstream t3code) |
| placement score (host.status placement) | `crates/goat2-fleet/src/placement.rs:360-397,430-432,492-500`; free ratio from `crates/goat2-host-core/src/mcp/host_status.rs:389-393`, `control/machine.rs:1123-1125,1181-1183` | critical excluded; elevated -25; +5 x free ratio; free ratio is a sort key after pressure, relay, load, running | | inherits | `pressureModel.ts:653-700` (elevated flat penalty, critical skipped; no memory term) |
| load and CPU warnings | `pressure.rs:183-213` | load per core 1.5/3; CPU 90% | elevated / critical | not memory; unchanged | `hostPressure.ts:112-114` |
| host diagnostics | `crates/goat2-host-diagnostics/src/host_diagnostics.rs:72-74,168-225` | passes HostPressure through | | inherits | |

Mobile reads the same `HostSample` and pressure frames, so it follows the host.

## 6. What changed (slice 1, Rust: goat2-fleet, goat2-host-kit)

- `crates/goat2-fleet/src/memory.rs` (new): `KernelPressure` (the sysctl's 1/2/4), `MacVm` (the HOST_VM_INFO64 fields
  as vm_stat prints them, with a vm_stat parser for recordings), Activity Monitor's used/available/cached,
  `swap_rate` (swap-ins + swap-outs per second between two readings), Linux `Psi` and MemAvailable parsers.
- `crates/goat2-fleet/src/probe.rs`: macOS available memory = physical - (App + Wired + Compressed); the reading
  also carries the kernel level and the VM counters (macOS) and PSI (Linux).
- `crates/goat2-host-kit/src/pressure.rs`: on a host with a kernel level (macOS), memory is judged by the level and
  swap traffic only; elsewhere v1's MemAvailable thresholds plus PSI. The sampler keeps the previous VM counters to
  compute swap traffic. New `Settings` fields with the defaults above. Reason messages: "macOS memory pressure warn",
  "macOS memory pressure critical", "swapping 223.6 MiB/s (threshold 128 MiB/s)", "memory stalls all work 25% of the
  last 10 s (threshold 20%)".
- `crates/goat2-host-kit/examples/memory_probe.rs`: prints the old and new reading of the machine it runs on.

Nothing changes in the wire contract: `HostSample.memoryUsedBytes` now means Activity Monitor's Memory Used on Macs,
and pressure reasons keep `signal: "memory"`.

## 6b. What changed (slice 2, Rust: Linux cgroups and Windows, stacked on slice 1)

- `crates/goat2-fleet/src/probe.rs` Linux: walks every cgroup v2 level from the host's own up to the root and caps
  available and total memory by the tightest limited level (`memory::CgroupLevel`, `cgroup_memory`); PSI is the worst
  of `/proc/pressure/memory` and every limited level's `memory.pressure`; the machine's own MemAvailable/MemTotal ride along
  as `Reading::machine_memory`, and pressure judges those (plus PSI), never the cache-counting estimate.
- `crates/goat2-fleet/src/probe.rs` Windows: on top of goat2_win_fleet_probe's reading (a33f2cfb3c4: Available from
  `GlobalMemoryStatusEx`, CPU from `GetSystemTimes`, disk from `GetDiskFreeSpaceExW`, kept as it landed), the commit
  charge against its limit from the same `GlobalMemoryStatusEx` call and the `LowMemoryResourceNotification` state
  (`windows-sys` gains the Win32_System_Memory feature for goat2-fleet). Windows hosts produce a HostSample, so the
  Machines card, Fleet table and placement see them.
- `crates/goat2-host-kit/src/pressure.rs`: Windows' low-memory event is critical ("Windows reports low memory"); the
  commit charge is elevated at 90% and critical at 97% of its limit ("memory commit 92% of its limit (threshold
  90%)"); both `Settings` fields, 0 turns the check off. Review r1 P2s are fixed in slice 1 (a Mac whose sysctl
  cannot be read is still judged by swap traffic; the admission test waits past the sustain).

## 7. Evidence

Fixtures (`crates/goat2-fleet/src/memory/fixtures/`), all recorded 2026-12-05 on macmini-ts (32 GB, 16 KB pages),
two snapshots 30 s apart each (`sysctl` + `vm_stat`):

| Fixture | How | Kernel | Before: free (level) | After: available (level) |
|---|---|---|---|---|
| macos-idle-big-cache | 22 GB of build output read 3x with cat | normal | 70.1% (ok) | 55.9% (ok) |
| macos-active-cache | 22 GB mapped and read 3x (cache on the active list) | normal | 13.0 GB / 40.6% (ok) | 25.0 GB / 78.1% (ok) |
| macos-warn | `memory_pressure -l warn` | warn | 21.0% (ok) | 9.8%, 1.6 MiB/s swap (elevated) |
| macos-heavy-swap | `memory_pressure -p 14` for 3 min | critical, 48 GB swap | 11.5% (ok) | 11.6%, 223.6 MiB/s swap (critical) |

Red first: with the old semantics put back (available = free + inactive + speculative; kernel level and PSI ignored)
7 of the 24 tests in the two crates' runs fail (`goat2-fleet` memory: 2, `goat2-host-kit` pressure: 5, among them the
warn and heavy-swap fixtures reading ok and the "full but fine" Mac reading critical); with the change all pass. The host test
`a_mac_that_is_only_caching_admits_and_its_kernels_critical_level_holds` (`crates/goat2-host/tests/admission.rs`)
proves the admission decision end to end: a Mac at 1% free pages with the kernel at normal starts new runs; the
kernel's critical level holds them behind the one critical slot and they start when it clears.

Before and after on real Macs (`memory_probe`, two readings 30 s apart, 2026-12-05 ~16:55 KST):

| Mac | RAM | Before: free (memory level) | After: available = RAM - (app + wired + compressed) | cached files | kernel | swap traffic | After: memory level |
|---|---|---|---|---|---|---|---|
| juns-MacBook-Pro | 128 GiB | 60.7 GiB, 47% (ok) | 46.7 GiB, 36% (68.0 + 9.8 + 3.5 used) | 38.1 GiB | normal | 0.00 MiB/s | ok |
| mac-studio | 64 GiB | 34.5 GiB, 54% (ok) | 29.0 GiB, 45% (21.8 + 11.6 + 1.7) | 26.8 GiB | normal | 0.00 MiB/s | ok |
| macbookpro2 | 48 GiB | 29.9 GiB, 62% (ok) | 31.6 GiB, 66% (11.9 + 3.7 + 0.8) | 14.8 GiB | normal | 0.00 MiB/s | ok |
| macmini-ts | 32 GiB | 13.4 GiB, 42% (ok) | 23.5 GiB, 74% (3.0 + 4.7 + 0.7) | 22.8 GiB | normal | 0.01 MiB/s | ok |

On a Mac with idle app memory (juns-MacBook-Pro) the number shown drops, because Activity Monitor counts idle app
memory as used; on a Mac whose cache sits on the active list (macmini-ts) it rises. Neither moves the level any more.

Windows and Linux fixtures (also in `crates/goat2-fleet/src/memory/fixtures/`):

| Fixture | How | Before (GOAT 2) | After |
|---|---|---|---|
| windows-idle (DESKTOP-7ITA50E, 31 GiB) | at rest | no memory reading at all (before a33f2cfb3c4) | Available 18.4 GB (55%), commit 51%: ok |
| windows-commit | 16 GiB committed, untouched | no commit signal | commit 92%: elevated |
| windows-low-available | 16 GiB written | no reading before a33f2cfb3c4 | Available 2.6 GB (8%): elevated (v1 threshold) |
| linux-cgroup-limited (pen-cc-03) | GOAT host's cgroup, 15.7 GB limit, 7.4 GB active file cache | MemAvailable 12.4 GB shown and judged | 4.7 GB shown (as Docker/kubelet), judged by MemAvailable 76% + PSI: ok |
| linux-host (lidge) | no cgroup limit | MemAvailable | unchanged |

Red first for slice 2: with the cgroup cap, the commit and low-memory checks and the machine-memory split stubbed
out, 3 of the new tests fail (`goat2-fleet` cgroup cap; `goat2-host-kit` Windows and cgroup judging); with the change
all pass. Linux (lidge, review worktree): `cargo check/clippy -p goat2-fleet -p goat2-host-kit --all-targets` clean,
`cargo test -p goat2-fleet -p goat2-host-kit` 63 + 60 passed. Windows (DESKTOP-7ITA50E, GOAT task in a managed
worktree at `519928fe562`): `cargo test -p goat2-fleet` 63 passed, `-p goat2-host-kit` 57 passed, clippy clean, and
`memory_probe` read 19.6 GiB available of 31.1 GiB while Windows' own counter read 19.59 GiB right after (8 MiB
apart). Before this slice the same PC's `host.status` carried no CPU or memory and disk 0 of 0.

Host logs, pressure episodes since 2026-12-03 (`~/.goat2/logs/host.log`, `stalls.ndjson`): juns-MacBook-Pro 19, all
"load N per core" and/or "CPU N%"; mac-studio 21, macbookpro2 5, macmini-ts 4 pressure notes, none with a memory
reason.
