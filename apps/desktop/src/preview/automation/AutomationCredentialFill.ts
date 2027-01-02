// Types secrets, logins and cards with fill_fields.js. It checks the origins and types in one call in an isolated world, so
// no navigation or page script comes between the two.
import { readFileSync } from "node:fs";
import { isIP } from "node:net";
import { runCardFill } from "./AutomationCardGateways.ts";
import type { DomFillOutcome, LiveSession, SessionLookup } from "./AutomationDomHelpers.ts";
import { FILL_FIELDS_SCRIPT, FILLED_INPUT_WATCHER_SCRIPT, isolatedWorld, readTopFrameId, resolveInWorld } from "./AutomationPortShared.ts";

export const FILL_WORLD_NAME = "goat2-fill-fields";
const FRAME_PROOF_SCRIPT = readFileSync(new URL("../../../../../packages/browser-core/src/page-scripts/fill_frame_proof.js", import.meta.url), "utf8").trim();
const WATCHED_FILL_SCRIPT = `function (args, target) { try { ${FILLED_INPUT_WATCHER_SCRIPT.trim()}; } catch (_) {} return ${FILL_FIELDS_SCRIPT.trim()}(args, target); }`;
const PROVEN_FILL_SCRIPT = `function (args, target) { return ${FRAME_PROOF_SCRIPT}(args) || (${WATCHED_FILL_SCRIPT})(args, target); }`;

// target_gone means nothing was typed. With unknown_after_effect the page may have received the fill.
export type FillRefusal = "field_mismatch" | "origin_mismatch" | "top_origin_mismatch" | "card_form_unclear" | "stopped" | "target_gone" | "unknown_after_effect" | "devtools_open" | "unavailable" | null;

export interface FillInput {
  readonly tabId: string;
  readonly backendNodeId: number | undefined;
  readonly frameId: string | undefined;
  /** Asked right before the call that types. */
  readonly mayType?: (() => Promise<boolean>) | undefined;
  /** What fill_fields.js takes. A value that is not given is left out. */
  readonly args: { readonly kind: "secret" | "one_time_code" | "login" | "card"; readonly origin: string } & Readonly<Record<string, string | boolean | undefined>>;
}

export interface FillTarget {
  readonly session: LiveSession;
  readonly frameId: string;
  /** Whether the documents around the frame may surround it. Left out for the page itself. */
  readonly admits?: (around: readonly unknown[]) => boolean | Promise<boolean>;
}

/** The registrable domain of an https origin, or null. Different customers of a shared host are different sites. */
function secureSite(origin: string, isPublicSuffix: (domain: string) => boolean): string | null {
  const { protocol, hostname } = new URL(origin);
  if (protocol !== "https:" || isIP(hostname) !== 0) return null;
  const labels = hostname.split(".");
  const suffix = labels.findIndex((_, at) => isPublicSuffix(labels.slice(at).join(".")));
  return suffix < 1 ? null : labels.slice(suffix - 1).join(".");
}

/** Whether every document around the frame belongs to its site. An opaque origin is "null", which is no address. */
async function surroundedByOwnSite(origin: string, around: readonly unknown[]): Promise<boolean> {
  if (around.length === 0) return true;
  // The suffix list is large, so it loads with the first frame that needs it.
  const policy = await import("../../passkeys/policy.ts").catch(() => null);
  if (policy === null) return false;
  const { isPublicSuffix } = policy;
  const site = secureSite(origin, isPublicSuffix);
  return around.every((ancestor) => typeof ancestor === "string" && URL.canParse(ancestor) && site !== null && secureSite(ancestor, isPublicSuffix) === site);
}

export type RunFill = (input: FillInput, known?: FillTarget) => Promise<DomFillOutcome | FillRefusal>;

export function createCredentialFillHelpers(sessionFor: SessionLookup) {
  const targetOf = async (
    tabId: string,
    backendNodeId: number | undefined,
    frameId: string | undefined,
    origin: string,
  ): Promise<FillTarget | FillRefusal> => {
    const top = await sessionFor(tabId);
    if (top === null || typeof top === "string") return top;
    const topFrameId = await readTopFrameId((method, params) => top.send(method, params)).catch(() => null);
    // Observed main-frame refs carry the top frame's id.
    if (frameId === undefined || frameId === topFrameId) return topFrameId === null ? "origin_mismatch" : { session: top, frameId: topFrameId };
    // A frame alone names no field, and the focused element is looked up in the top document only.
    if (backendNodeId === undefined) return "field_mismatch";
    const session = await sessionFor(tabId, frameId);
    return session === null || typeof session === "string" ? session : { session, frameId, admits: (around) => surroundedByOwnSite(origin, around) };
  };

  const runFill: RunFill = async (input, known) => {
    const target = known ?? (await targetOf(input.tabId, input.backendNodeId, input.frameId, input.args.origin));
    if (target === null || typeof target === "string") return target;
    const { session } = target;
    const send = (method: string, params: Record<string, unknown>) => session.send(method, params);
    let objectId: string | null = null;
    let started = false;
    try {
      const executionContextId = await isolatedWorld(send, target.frameId, FILL_WORLD_NAME);
      if (executionContextId === null) return "origin_mismatch";
      if (input.backendNodeId !== undefined) {
        // The world belongs to the document of the frame. A node of another document cannot be resolved in it.
        objectId = await resolveInWorld(send, input.backendNodeId, executionContextId).catch((error: unknown) => {
          if (/no node|could not find node/i.test(error instanceof Error ? error.message : String(error))) throw error;
          return null;
        });
        if (objectId === null) return "origin_mismatch";
      }
      let ancestors: readonly unknown[] | undefined;
      if (target.admits) {
        // Nothing secret is sent for this.
        const proof = (await send("Runtime.callFunctionOn", {
          executionContextId,
          functionDeclaration: FRAME_PROOF_SCRIPT,
          arguments: [{ value: { origin: input.args.origin } }],
          returnByValue: true,
        })) as { readonly exceptionDetails?: unknown; readonly result?: { readonly value?: { readonly ancestors?: readonly unknown[] } | null } } | null;
        if (!proof || proof.exceptionDetails !== undefined) return "top_origin_mismatch";
        ancestors = proof.result?.value?.ancestors ?? [];
        if (!(await target.admits(ancestors))) return "top_origin_mismatch";
      }
      if (input.mayType && !(await input.mayType())) return "stopped";
      started = true;
      const reply = (await send("Runtime.callFunctionOn", {
        executionContextId,
        functionDeclaration: ancestors ? PROVEN_FILL_SCRIPT : WATCHED_FILL_SCRIPT,
        arguments: [{ value: { ...input.args, ...(ancestors ? { ancestors } : {}) } }, ...(objectId === null ? [] : [{ objectId }])],
        returnByValue: true,
      })) as { readonly exceptionDetails?: unknown; readonly result?: { readonly value?: unknown } } | null;
      // The script can throw after a value was written: never report that as nothing typed.
      return reply?.exceptionDetails === undefined ? readAnswer(reply?.result?.value) : "unknown_after_effect";
    } catch {
      // Also when the context is gone: a page can take its own frame away on the input it just received.
      if (started) return "unknown_after_effect";
      if (session.isDestroyed()) return null;
      return session.isDevToolsOpened() ? "devtools_open" : "target_gone";
    } finally {
      if (objectId) await session.send("Runtime.releaseObject", { objectId }).catch(() => undefined);
    }
  };

  return {
    async fillSecretField(
      tabId: string,
      backendNodeId: number | undefined,
      value: string,
      origin: string,
      kind: "secret" | "one_time_code" = "secret",
      frameId?: string,
    ): Promise<"ok" | FillRefusal> {
      const ran = await runFill({ tabId, backendNodeId, frameId, args: { kind, origin, value } });
      return ran === null || typeof ran === "string" ? ran : "ok";
    },

    fillLoginFields(
      tabId: string,
      backendNodeId: number | undefined,
      credentials: { readonly username?: string; readonly password?: string },
      origin: string,
      frameId?: string,
    ): Promise<DomFillOutcome | FillRefusal> {
      return runFill({ tabId, backendNodeId, frameId, args: { kind: "login", origin, username: credentials.username, password: credentials.password } });
    },

    fillCardFields(
      tabId: string,
      backendNodeId: number | undefined,
      card: { readonly number?: string; readonly expMonth?: string; readonly expYear?: string; readonly cvc?: string; readonly name?: string },
      origin: string,
      frameId?: string,
      mayType?: (gateway?: string) => Promise<boolean>,
    ): Promise<DomFillOutcome | FillRefusal> {
      const { number, expMonth: expiryMonth, expYear: expiryYear, cvc, name } = card;
      return runCardFill({ sessionFor, runFill, mayType }, { tabId, backendNodeId, frameId, args: { kind: "card", origin } }, { number, expiryMonth, expiryYear, cvc, name });
    },
  };
}

/** The answer of fill_fields.js: a refusal, or which fields it typed into. An answer it never gives may hide a fill. */
function readAnswer(raw: unknown): DomFillOutcome | FillRefusal {
  if (raw === "origin_mismatch") return raw;
  const { error, delivery, filledFields } = (raw ?? {}) as { readonly error?: unknown; readonly delivery?: unknown; readonly filledFields?: unknown };
  if (error === "target_gone" || error === "field_mismatch" || error === "top_origin_mismatch") return error;
  if (delivery !== "complete" && delivery !== "partial" && delivery !== "none") return "unknown_after_effect";
  return { delivery, filledFields: Array.isArray(filledFields) ? filledFields.filter((name): name is string => typeof name === "string") : [] };
}
