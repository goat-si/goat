import type { BotApiAttemptView, BotApiKeyStatus, BotApiOp, BotApiResult } from "@goat2/contracts-rs";

interface FakeBotApiRecord {
  status: BotApiKeyStatus;
  attempts: BotApiAttemptView[];
}

const stores = new WeakMap<object, Map<string, FakeBotApiRecord>>();

function recordOf(host: object, botId: string): FakeBotApiRecord {
  let store = stores.get(host);
  if (!store) {
    store = new Map();
    stores.set(host, store);
  }
  let record = store.get(botId);
  if (!record) {
    record = {
      status: {
        botId,
        enabled: false,
        keyGeneration: 0,
        actsAsOwner: false,
        permissionVersion: 0,
        path: `/v1/bots/${botId}/messages`,
      },
      attempts: [],
    };
    store.set(botId, record);
  }
  return record;
}

/** In-memory bot API state. The plaintext key is returned, never retained in this store. */
export function runFakeBotApiOp(host: object, request: BotApiOp, now: string): BotApiResult {
  const record = recordOf(host, request.botId);
  const current = record.status;
  switch (request.op) {
    case "status":
      return { kind: "status", status: { ...current } };
    case "list_attempts":
      return { kind: "attempts", botId: request.botId, attempts: record.attempts.map((row) => ({ ...row })) };
    case "enable":
    case "rotate_key": {
      const generation = current.keyGeneration + 1;
      const key = `gbak_demo_${request.botId}_${generation}_copy_once`;
      record.status = {
        botId: request.botId,
        enabled: true,
        keyId: `fake-key-${generation}`,
        keyHint: key.slice(0, 9),
        keyGeneration: generation,
        actsAsOwner: false,
        permissionVersion: current.permissionVersion + 1,
        issuedAt: now,
        path: current.path,
      };
      return { kind: "key_issued", status: { ...record.status }, key };
    }
    case "disable":
      record.status = {
        botId: request.botId,
        enabled: false,
        keyGeneration: current.keyGeneration,
        actsAsOwner: false,
        permissionVersion: current.permissionVersion + 1,
        path: current.path,
      };
      return { kind: "status", status: { ...record.status } };
    case "set_acts_as_owner":
      record.status = {
        ...current,
        actsAsOwner: request.actsAsOwner,
        permissionVersion: current.permissionVersion + 1,
      };
      return { kind: "status", status: { ...record.status } };
  }
}
