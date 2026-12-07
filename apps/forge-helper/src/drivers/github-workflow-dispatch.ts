import { isAlias, isMap, isPair, isSeq, parseDocument } from "yaml";
import { ForgeError } from "../protocol.ts";

export type WorkflowInputType = "string" | "boolean" | "choice" | "number" | "environment";
export interface WorkflowInput { name: string; description: string; type: WorkflowInputType; required: boolean; defaultValue?: string; options?: string[] }
const object = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const fail = (): never => { throw new ForgeError("bad_request"); };
const short = (v: unknown, limit: number): v is string => typeof v === "string" && v.length <= limit && !/[\u0000-\u001f\u007f]/u.test(v);

/** Parse GitHub's YAML 1.2 event key without expanding aliases or accepting duplicate keys. */
export function parseDispatchWorkflow(source: string): WorkflowInput[] | null {
  if (Buffer.byteLength(source, "utf8") > 65536) return fail();
  let doc: ReturnType<typeof parseDocument>;
  try { doc = parseDocument(source, { version: "1.2", uniqueKeys: true, strict: true }); } catch { return fail(); }
  if (doc.errors.length || doc.warnings.length) return fail();
  // Traverse iteratively before toJS: conversion is recursive and an untrusted
  // workflow can otherwise exhaust the stack or expand a large node tree.
  const stack: Array<{ node: unknown; depth: number }> = [{ node: doc.contents, depth: 0 }];
  let nodes = 0;
  while (stack.length) {
    const current = stack.pop();
    if (!current) return fail();
    if (++nodes > 4096 || current.depth > 32 || isAlias(current.node)) return fail();
    if (isPair(current.node)) {
      if (nodes + stack.length + 2 > 4096) return fail();
      stack.push({ node: current.node.key, depth: current.depth + 1 }, { node: current.node.value, depth: current.depth + 1 });
    } else if (isMap(current.node) || isSeq(current.node)) {
      if (nodes + stack.length + current.node.items.length > 4096) return fail();
      for (const child of current.node.items) stack.push({ node: child, depth: current.depth + 1 });
    }
  }
  let data: unknown;
  try { data = doc.toJS({ maxAliasCount: 0 }); } catch { return fail(); }
  if (!object(data)) return fail();
  const on = data.on;
  if (on === "workflow_dispatch" || Array.isArray(on) && on.includes("workflow_dispatch")) return [];
  if (!object(on) || !Object.hasOwn(on, "workflow_dispatch")) return null;
  const dispatch = on.workflow_dispatch;
  if (dispatch === null) return [];
  if (!object(dispatch)) return fail();
  if (dispatch.inputs === undefined || dispatch.inputs === null) return [];
  if (!object(dispatch.inputs) || Object.keys(dispatch.inputs).length > 10) return fail();
  return Object.entries(dispatch.inputs).map(([name, raw]) => {
    if (!/^[A-Za-z_][A-Za-z0-9_-]{0,99}$/u.test(name) || !object(raw)) return fail();
    const type = raw.type === undefined ? "string" : raw.type;
    if (type !== "string" && type !== "boolean" && type !== "choice" && type !== "number" && type !== "environment") return fail();
    if (raw.description !== undefined && !short(raw.description, 512)) return fail();
    if (raw.required !== undefined && typeof raw.required !== "boolean") return fail();
    const options = raw.options;
    if (type === "choice" && (!Array.isArray(options) || options.length === 0 || options.length > 50 || !options.every((v) => short(v, 256) && v.length > 0) || new Set(options).size !== options.length)) return fail();
    if (type !== "choice" && options !== undefined) return fail();
    if (raw.default !== undefined && raw.default !== null && !["string", "number", "boolean"].includes(typeof raw.default)) return fail();
    const defaultValue = raw.default === undefined || raw.default === null ? undefined : String(raw.default);
    if (defaultValue !== undefined && !short(defaultValue, 1024)) return fail();
    const input: WorkflowInput = { name, description: typeof raw.description === "string" ? raw.description : "", type, required: raw.required === true, ...(defaultValue === undefined ? {} : { defaultValue }), ...(Array.isArray(options) ? { options: options as string[] } : {}) };
    if (defaultValue !== undefined) validateDispatchInputs([{ ...input, required: false }], { [name]: defaultValue });
    return input;
  });
}

export function validateDispatchInputs(inputs: WorkflowInput[], values: Record<string, unknown>): Record<string, string> {
  if (!object(values) || Object.keys(values).length > 10 || Object.keys(values).some((name) => !inputs.some((input) => input.name === name))) return fail();
  const pairs: Array<[string, string]> = [];
  for (const input of inputs) {
    const value = Object.hasOwn(values, input.name) ? values[input.name] : undefined;
    if (value === undefined || value === "") { if (input.required && input.defaultValue === undefined) return fail(); continue; }
    if (!short(value, 1024) || input.type === "boolean" && value !== "true" && value !== "false" || input.type === "choice" && !input.options?.includes(value) || input.type === "number" && (!value.trim() || !Number.isFinite(Number(value)))) return fail();
    pairs.push([input.name, value]);
  }
  return Object.fromEntries(pairs);
}

export interface DispatchWorkflow { id: number; name: string; inputs: WorkflowInput[] }
type Response = { status: number; body: string; truncated?: boolean; invalidUtf8?: boolean };
type Rest = (method: "GET" | "POST", path: string, body?: unknown) => Promise<Response>;
const repositoryPath = (repository: string): string | null => {
  const parts = repository.split("/");
  return parts.length === 2 && parts.every((part) => /^[A-Za-z0-9_.-]+$/u.test(part) && part !== "." && part !== "..") ? parts.map(encodeURIComponent).join("/") : null;
};
function json(response: Response): Record<string, unknown> {
  if (response.status !== 200 || response.truncated || response.invalidUtf8 || Buffer.byteLength(response.body) > 262144) return fail();
  try { const value: unknown = JSON.parse(response.body); if (object(value)) return value; } catch { /* invalid JSON */ }
  return fail();
}
export async function listDispatchWorkflows(input: { repository: string; headSha: string; rest: Rest }): Promise<{ workflows: DispatchWorkflow[]; truncated: boolean }> {
  const repo = repositoryPath(input.repository);
  if (!repo || !/^[a-f0-9]{40,64}$/iu.test(input.headSha)) return fail();
  const result = json(await input.rest("GET", `repos/${repo}/actions/workflows?per_page=30`));
  if (!Array.isArray(result.workflows) || !Number.isSafeInteger(result.total_count) || (result.total_count as number) < 0) return fail();
  const workflows: DispatchWorkflow[] = [];
  let used = 0, incomplete = false;
  for (const item of result.workflows.slice(0, 30)) {
    if (!object(item) || !Number.isSafeInteger(item.id) || (item.id as number) <= 0 || !short(item.name, 256) || !item.name || !short(item.path, 512)) { incomplete = true; continue; }
    if (item.state !== "active") continue;
    if (!/^\.github\/workflows\/[A-Za-z0-9_.-]+\.ya?ml$/iu.test(item.path)) { incomplete = true; continue; }
    const path = item.path.split("/").map(encodeURIComponent).join("/");
    try {
      const file = json(await input.rest("GET", `repos/${repo}/contents/${path}?ref=${encodeURIComponent(input.headSha)}`));
      if (file.encoding !== "base64" || typeof file.content !== "string" || file.content.length > 100000 || !/^[A-Za-z0-9+/=\r\n]*$/u.test(file.content)) return fail();
      const encoded = file.content.replace(/[\r\n]/gu, "");
      const bytes = Buffer.from(encoded, "base64");
      if (bytes.toString("base64") !== encoded || bytes.length > 65536) return fail();
      let source: string;
      try { source = new TextDecoder("utf-8", { fatal: true }).decode(bytes); } catch { return fail(); }
      const fields = parseDispatchWorkflow(source);
      if (fields !== null) {
        const workflow = { id: item.id as number, name: item.name, inputs: fields };
        used += Buffer.byteLength(JSON.stringify(workflow), "utf8");
        if (used > 120 * 1024) { incomplete = true; break; }
        workflows.push(workflow);
      }
    } catch (error) {
      if (error instanceof ForgeError && error.code === "not_found") continue;
      if (error instanceof ForgeError && error.code === "bad_request") { incomplete = true; continue; }
      throw error;
    }
  }
  return { workflows, truncated: incomplete || (result.total_count as number) > 30 || result.workflows.length > 30 };
}
export async function dispatchWorkflow(input: { repository: string; host: string; headSha: string; headBranch: string; headRepository: string; workflowId: number; inputs: Record<string, unknown>; rest: Rest }): Promise<boolean> {
  const repo = repositoryPath(input.repository);
  if (!repo || input.headRepository.toLowerCase() !== input.repository.toLowerCase() || !/^[a-f0-9]{40,64}$/iu.test(input.headSha) || !Number.isSafeInteger(input.workflowId) || input.workflowId <= 0 || !input.headBranch || input.headBranch.length > 255 || /[\u0000-\u0020\u007f~^:?*\[\\]/u.test(input.headBranch) || input.headBranch.includes("..") || input.headBranch.includes("@{") || input.headBranch.split("/").some((part) => !part || part.startsWith(".") || part.startsWith("-") || part.endsWith(".") || part.endsWith(".lock"))) return false;
  const refPath = `repos/${repo}/git/ref/heads/${input.headBranch.split("/").map(encodeURIComponent).join("/")}`;
  const ref = json(await input.rest("GET", refPath));
  if (!object(ref.object) || ref.object.sha !== input.headSha) return false;
  const found = await listDispatchWorkflows(input);
  const workflow = found.workflows.find((item) => item.id === input.workflowId);
  if (!workflow) return false;
  let values: Record<string, string>;
  try { values = validateDispatchInputs(workflow.inputs, input.inputs); } catch { return false; }
  const latest = json(await input.rest("GET", refPath));
  if (!object(latest.object) || latest.object.sha !== input.headSha) return false;
  const result = await input.rest("POST", `repos/${repo}/actions/workflows/${input.workflowId}/dispatches`, { ref: input.headBranch, inputs: values });
  if (result.status !== 204) throw new ForgeError("result_unknown");
  return true;
}

/** Closed, bounded helper response validator for workflow definitions. */
export function isDispatchWorkflows(value: unknown): value is DispatchWorkflow[] {
  return Array.isArray(value) && value.length <= 30 && value.every((flow) => object(flow) && Object.keys(flow).every((key) => ["id", "name", "inputs"].includes(key)) && Number.isSafeInteger(flow.id) && (flow.id as number) > 0 && short(flow.name, 256) && Array.isArray(flow.inputs) && flow.inputs.length <= 10 && flow.inputs.every((field: unknown) => object(field) && Object.keys(field).every((key) => ["name", "description", "type", "required", "defaultValue", "options"].includes(key)) && typeof field.name === "string" && /^[A-Za-z_][A-Za-z0-9_-]{0,99}$/u.test(field.name) && short(field.description, 512) && ["string", "boolean", "choice", "number", "environment"].includes(field.type as string) && typeof field.required === "boolean" && (field.defaultValue === undefined || short(field.defaultValue, 1024)) && (field.options === undefined || Array.isArray(field.options) && field.options.length <= 50 && field.options.every((option: unknown) => short(option, 256)))));
}
