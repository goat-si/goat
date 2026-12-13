import type { ComposerContextRecord, MachineRef } from "@goat2/contracts-rs";

export function buildCreateSideChatCommand(params: {
  readonly threadId: string;
  readonly title?: string | undefined;
  readonly prompt?: string | undefined;
  readonly contextRecords?: ReadonlyArray<ComposerContextRecord> | undefined;
  readonly machine?: MachineRef | null | undefined;
}) {
  return {
    type: "create_side_chat" as const,
    threadId: params.threadId,
    ...(params.title !== undefined ? { title: params.title } : {}),
    ...(params.prompt !== undefined ? { prompt: params.prompt } : {}),
    ...(params.contextRecords && params.contextRecords.length > 0
      ? { contextRecords: [...params.contextRecords] }
      : {}),
    ...(params.machine ? { machine: params.machine } : {}),
  };
}
