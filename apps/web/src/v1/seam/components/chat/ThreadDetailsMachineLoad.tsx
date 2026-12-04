// CPU, memory and disk on the machine the thread runs on (upstream t3code 9f887c5a39 #44714
// ThreadDetailsMachineLoad.tsx, MIT, adapted: GOAT 2 reads the machine's HostSample from the fleet feed
// (hostLoad.ts) and colors a row by that machine's pressure reasons; GOAT 1 916b5ccc1b2 has no such section).
import { useGT } from "gt-react";

import { cn } from "../../../lib/utils";
import { ThreadDetailsSection } from "../../../components/chat/ThreadDetailsSection";
import { formatBytes } from "../../../lib/formatBytes";
import { type LoadTone, kindTone, machineSample, useFleetLoad } from "../../goat2/hostLoad";

const toneClass = (tone: LoadTone) =>
  tone === "critical" ? "text-destructive" : tone === "elevated" ? "text-warning" : undefined;

/** `nodeId`: the thread card's machine (a remote thread); null for a thread on this machine. */
export function ThreadDetailsMachineLoad({ nodeId }: { readonly nodeId: string | null }) {
  const gt = useGT();
  const { snapshot, connected } = useFleetLoad();
  const sample = machineSample(snapshot, connected, nodeId);
  if (sample === null) return null;
  const memoryTotal = sample.memoryTotalBytes;
  const diskTotal = sample.disk.totalBytes;
  const rows = [
    {
      id: "cpu",
      label: gt("CPU", { $context: "machine load row label" }),
      value: `${Math.round(sample.cpuPercent)}%`,
      tone: kindTone(sample, "cpu"),
    },
    ...(memoryTotal > 0
      ? [
          {
            id: "memory",
            label: gt("Memory", { $context: "machine load row label" }),
            value: `${formatBytes(sample.memoryUsedBytes)} / ${formatBytes(memoryTotal)}`,
            tone: kindTone(sample, "memory"),
          },
        ]
      : []),
    ...(diskTotal > 0
      ? [
          {
            id: "disk",
            label: gt("Disk", { $context: "machine load row label" }),
            value: gt("{free} free", { free: formatBytes(sample.disk.availableBytes) }),
            tone: kindTone(sample, "disk"),
          },
        ]
      : []),
  ];
  return (
    <ThreadDetailsSection
      headingId="thread-details-machine-load-heading"
      title={gt("Machine load")}
      showHeading={false}
    >
      <div className="flex flex-col gap-1 px-2.5 py-1 text-xs" data-machine-load={nodeId ?? "local"}>
        {rows.map((row) => (
          <span key={row.id} className="flex justify-between gap-2">
            <span>{row.label}</span>
            <span className={cn("tabular-nums", toneClass(row.tone))}>{row.value}</span>
          </span>
        ))}
      </div>
    </ThreadDetailsSection>
  );
}
