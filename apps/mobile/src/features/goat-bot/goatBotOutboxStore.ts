import type { ExpectedPoolOwner } from "./mobilePoolOwner";
/**
 * GOAT Bot's outbox on this phone (Part 7-02, H-36): the messages a bot has not accepted yet, one file
 * per computer under Documents/goat-bot-outbox, so an app kill or restart never drops one. The queue
 * (`createGoatBotSendQueue`) decides what each message does next; this file only keeps it.
 *
 * Writes for one computer run one at a time and the latest list wins. A file that cannot be read is
 * moved aside, never overwritten. Removing a computer deletes its file, and a write still pending
 * from before that is dropped.
 */
import type { GoatBotOutboxRecord } from "@goat2/client-runtime/goatBot";
import {
  ChannelQuestionId,
  ChannelTaskId,
  EnvironmentId,
  ThreadId,
} from "@goat2/contracts";
import * as Schema from "effect/Schema";

import { DraftComposerAttachmentSchema } from "../../lib/composer-image-schema";
import type { DraftComposerAttachment } from "../../lib/composerImages";
import { writeFileAtomically } from "../../lib/atomic-file";
import { loadFileSystem } from "../../native/lazyNativeModules";

const GoatBotOutboxRecordSchema = Schema.Struct({
  expectedPoolOwner: Schema.optional(Schema.Struct({
    clusterId: Schema.String, generation: Schema.String, rosterRevision: Schema.String, nodeId: Schema.String,
  })),
  clientKey: Schema.String,
  text: Schema.String,
  attachments: Schema.Array(DraftComposerAttachmentSchema),
  createdAt: Schema.String,
  bot: Schema.Struct({ environmentId: EnvironmentId, threadId: ThreadId }),
  taskId: Schema.optional(ChannelTaskId),
  questionId: Schema.optional(ChannelQuestionId),
  routeTo: Schema.optional(Schema.Struct({ botId: Schema.String, threadId: Schema.String })),
  status: Schema.Literals(["waiting", "failed", "rejected"]),
  rejectionReason: Schema.optional(Schema.String),
});

const GoatBotOutboxFileSchema = Schema.Struct({
  version: Schema.Literal(1),
  records: Schema.Array(GoatBotOutboxRecordSchema),
});

const decodeOutboxFile = Schema.decodeUnknownSync(GoatBotOutboxFileSchema);

export type MobileGoatBotOutboxRecord = GoatBotOutboxRecord<DraftComposerAttachment> & { readonly expectedPoolOwner?: ExpectedPoolOwner };

/** Where the files live; the app uses the document directory, tests keep them in memory. */
export interface GoatBotOutboxFiles {
  readonly read: (name: string) => Promise<string | null>;
  readonly write: (name: string, contents: string) => Promise<void>;
  readonly remove: (name: string) => Promise<void>;
  /** Keeps an unreadable file under another name so nothing in it is lost. */
  readonly setAside: (name: string) => Promise<void>;
}

export interface GoatBotOutboxStore {
  /**
   * The kept messages. An unreadable file is set aside and reads as none; a file that cannot be read
   * or set aside rejects, and the caller then saves nothing over it.
   */
  readonly load: (environmentId: EnvironmentId) => Promise<ReadonlyArray<MobileGoatBotOutboxRecord>>;
  readonly save: (
    environmentId: EnvironmentId,
    records: ReadonlyArray<MobileGoatBotOutboxRecord>,
  ) => Promise<void>;
  /** Deletes the computer's file once writes already running end; later saves from before are dropped. */
  readonly clear: (environmentId: EnvironmentId) => Promise<void>;
}

export const goatBotOutboxFileName = (environmentId: EnvironmentId) =>
  `${encodeURIComponent(environmentId)}.json`;

export function makeGoatBotOutboxStore(
  files: GoatBotOutboxFiles,
  warn: (message: string, cause: unknown) => void = (message, cause) =>
    console.warn(`[goat-bot-outbox] ${message}`, cause),
): GoatBotOutboxStore {
  const generation = new Map<EnvironmentId, number>();
  const writing = new Map<EnvironmentId, Promise<void>>();
  const latest = new Map<EnvironmentId, ReadonlyArray<MobileGoatBotOutboxRecord>>();

  // Writes the newest list, unless a write chained earlier already took it.
  const writeLatest = async (environmentId: EnvironmentId, owner: number) => {
    const records = latest.get(environmentId);
    if (records === undefined || (generation.get(environmentId) ?? 0) !== owner) return;
    latest.delete(environmentId);
    const name = goatBotOutboxFileName(environmentId);
    await (records.length === 0
      ? files.remove(name)
      : files.write(name, JSON.stringify({ version: 1, records })));
  };

  return {
    load: async (environmentId) => {
      const name = goatBotOutboxFileName(environmentId);
      const contents = await files.read(name);
      if (contents === null) return [];
      try {
        return decodeOutboxFile(JSON.parse(contents)).records as ReadonlyArray<MobileGoatBotOutboxRecord>;
      } catch (cause) {
        warn("could not read kept messages; the file was set aside", cause);
        await files.setAside(name);
        return [];
      }
    },
    save: (environmentId, records) => {
      latest.set(environmentId, records);
      const owner = generation.get(environmentId) ?? 0;
      // Each save settles only after a write that started after it, so it covers its own list.
      const run = (writing.get(environmentId) ?? Promise.resolve())
        .catch(() => undefined)
        .then(() => writeLatest(environmentId, owner))
        .catch((cause: unknown) => {
          warn("could not keep unsent messages", cause);
          throw cause;
        });
      writing.set(environmentId, run);
      void run
        .catch(() => undefined)
        .finally(() => {
          if (writing.get(environmentId) === run) writing.delete(environmentId);
        });
      return run;
    },
    clear: async (environmentId) => {
      generation.set(environmentId, (generation.get(environmentId) ?? 0) + 1);
      latest.delete(environmentId);
      await writing.get(environmentId)?.catch(() => undefined);
      // Removing a computer goes on even if its file cannot be deleted now; the failure is reported.
      await files
        .remove(goatBotOutboxFileName(environmentId))
        .catch((cause: unknown) => warn("could not delete a removed computer's kept messages", cause));
    },
  };
}

const OUTBOX_DIRECTORY = "goat-bot-outbox";

async function outboxFile(name: string) {
  const { Directory, File, Paths } = await loadFileSystem();
  const directory = new Directory(Paths.document, OUTBOX_DIRECTORY);
  directory.create({ idempotent: true, intermediates: true });
  return new File(directory, name);
}

const expoGoatBotOutboxFiles: GoatBotOutboxFiles = {
  read: async (name) => {
    const file = await outboxFile(name);
    return file.exists ? file.text() : null;
  },
  write: async (name, contents) => writeFileAtomically(await outboxFile(name), contents),
  remove: async (name) => {
    const file = await outboxFile(name);
    if (file.exists) file.delete();
  },
  setAside: async (name) => {
    const file = await outboxFile(name);
    if (file.exists) file.moveSync(await outboxFile(`${name}.unreadable-${Date.now()}`), { overwrite: true });
  },
};

export const goatBotOutboxStore = makeGoatBotOutboxStore(expoGoatBotOutboxFiles);
