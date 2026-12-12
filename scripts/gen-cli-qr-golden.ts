// Writes crates/goat2-host-cli/src/testdata/qr_golden.json, the web side of the CLI's QR tests (P15-9):
// `node scripts/gen-cli-qr-golden.ts` rewrites it; `--check` exits 1 when it no longer matches.
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { QrCode } from "../packages/shared/src/qrCode.ts";
import { buildMeshJoinQrUri, classifyApproveQrPayload, MESH_JOIN_QR_DEFAULT_TTL_SEC } from "../packages/shared/src/qrApproval.ts";
const NOW_MS = 1797100000000;
const SAFE = /^[A-Za-z0-9._-]{1,128}$/;
// buildSafeMeshJoinQrUri of apps/web/src/auth/AccountMeshJoinPanel.tsx, on the fields the host's extract_mesh_join hands it.
function windowUri(mj, nowMs) {
  const { qrChallenge, devicePubKeyHash, targetMeshId, accountId, qrExpiresAt } = mj;
  const qrRequestId = mj.qrRequestId ?? mj.requestId;
  const approverNodeId = mj.qrApproverNodeId ?? mj.approverNodeId;
  if (!qrChallenge || !devicePubKeyHash || !targetMeshId || !qrRequestId || !accountId || typeof qrExpiresAt !== "number") return null;
  const expSec = Math.floor(qrExpiresAt / 1000), nowSec = Math.floor(nowMs / 1000);
  if (expSec <= 0) return null;
  const approver = approverNodeId && SAFE.test(approverNodeId) ? approverNodeId : mj.queuedBy && SAFE.test(mj.queuedBy) ? mj.queuedBy : targetMeshId;
  const remaining = expSec - nowSec;
  const buildNowMs = remaining > 0 && remaining < 60 ? (expSec - MESH_JOIN_QR_DEFAULT_TTL_SEC) * 1000 : nowMs;
  try { return buildMeshJoinQrUri({ joinChallenge: qrChallenge, newDevicePubKeyHash: devicePubKeyHash, targetMeshId, approverNodeId: approver, requestId: qrRequestId, expSec, nowMs: buildNowMs }); } catch { return null; }
}
const base = { state: "pending_approval", qrChallenge: "Q2hhbGxlbmdlLWZpeHR1cm", devicePubKeyHash: "47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuFU", targetMeshId: "mesh_7f3a.home-1", accountId: "acct-1", qrRequestId: "cmVxdWVzdC1maXh0dXJl", qrApproverNodeId: "node-A.studio_2", qrExpiresAt: NOW_MS + 90000, qrVerifyCode: "123456" };
const without = (o, k) => { const c = { ...o }; delete c[k]; return c; };
const uriCases = [
  ["live_90s", base],
  ["left_59s", { ...base, qrExpiresAt: NOW_MS + 59000 }],
  ["left_40s", { ...base, qrExpiresAt: NOW_MS + 40000 }],
  ["left_26s", { ...base, qrExpiresAt: NOW_MS + 26000 }],
  ["left_120s", { ...base, qrExpiresAt: NOW_MS + 120000 }],
  ["left_121s", { ...base, qrExpiresAt: NOW_MS + 121000 }],
  ["expired", { ...base, qrExpiresAt: NOW_MS }],
  ["invalid_primary_approver_uses_queued_by", { ...base, qrApproverNodeId: "Mac Studio", approverNodeId: "node-b", queuedBy: "studio-2" }],
  ["secondary_approver", { ...without(base, "qrApproverNodeId"), approverNodeId: "node-b", queuedBy: "studio-2" }],
  ["approver_falls_back_to_mesh", { ...without(base, "qrApproverNodeId"), queuedBy: "Mac Studio" }],
  ["display_request_id_only", { ...without(base, "qrRequestId"), requestId: "8D65 E213" }],
].map(([name, meshJoin]) => {
  const uri = windowUri(meshJoin, NOW_MS);
  const phone = uri === null ? null : classifyApproveQrPayload(uri, NOW_MS);
  return { name, meshJoin, uri, phoneAccepts: phone?.kind === "mesh_join" };
});
const uri = uriCases[0].uri;
const long = Array.from({ length: 40 }, (_, i) => "segment-" + i + "/approve?x=" + (i * 7919)).join("&");
const cases = [
  { name: "mesh_uri_m", text: uri, ecc: "MEDIUM" },
  { name: "short_m", text: "goat2 terminal qr", ecc: "MEDIUM" },
  { name: "short_l", text: "goat2 terminal qr", ecc: "LOW" },
  { name: "mesh_uri_q", text: uri, ecc: "QUARTILE" },
  { name: "mesh_uri_h", text: uri, ecc: "HIGH" },
  { name: "long_m", text: long, ecc: "MEDIUM" },
].map(c => {
  const qr = QrCode.encodeText(c.text, QrCode.Ecc[c.ecc]);
  const rows = [];
  for (let y = 0; y < qr.size; y++) { let r = ""; for (let x = 0; x < qr.size; x++) r += qr.getModule(x, y) ? "#" : "."; rows.push(r); }
  return { name: c.name, text: c.text, ecc: c.ecc, version: qr.version, mask: qr.mask, eccOut: ["LOW", "MEDIUM", "QUARTILE", "HIGH"][qr.errorCorrectionLevel.ordinal], rows };
});
const text = JSON.stringify({ generatedBy: "packages/shared/src/qrCode.ts QrCode.encodeText; packages/shared/src/qrApproval.ts buildMeshJoinQrUri and classifyApproveQrPayload; the window's buildSafeMeshJoinQrUri", nowMs: NOW_MS, uri, uriCases, cases }) + "\n";
const target = fileURLToPath(new URL("../crates/goat2-host-cli/src/testdata/qr_golden.json", import.meta.url));
if (process.argv.includes("--check")) {
  if (readFileSync(target, "utf8") !== text) {
    console.error("qr_golden.json is out of date: run node scripts/gen-cli-qr-golden.ts");
    process.exit(1);
  }
} else {
  writeFileSync(target, text);
}

