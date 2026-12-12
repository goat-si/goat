// The approval QR a machine waiting to join the mesh shows (#5402). The window's AccountMeshJoinPanel draws it, and
// scripts/gen-cli-qr-golden.ts records it for the CLI's `goat2 connect join-qr` golden test (P15-9).
import { buildMeshJoinQrUri, MESH_JOIN_QR_DEFAULT_TTL_SEC } from "@goat2/shared/qrApproval";
import type { CloudAccountMeshJoinInfo } from "./cloudAccountCodec.ts";

const SAFE_APPROVER_ID_RE = /^[A-Za-z0-9._-]{1,128}$/;

export type MeshJoinQrFields = Pick<
  CloudAccountMeshJoinInfo,
  | "qrChallenge"
  | "devicePubKeyHash"
  | "targetMeshId"
  | "qrExpiresAt"
  | "qrRequestId"
  | "requestId"
  | "qrApproverNodeId"
  | "approverNodeId"
  | "queuedBy"
>;

/**
 * The `goat2-approve:mesh/v1` URI for a pending join, or null when a field is missing or invalid or the QR expired. The
 * account id is not asked for: the URI does not carry it, the phone does not check it, and Pen's `meshJoin` never holds
 * it (the joining account is saved only once the machine is admitted).
 */
export function buildSafeMeshJoinQrUri(meshJoin: MeshJoinQrFields, nowMs: number): string | null {
  const { qrChallenge, devicePubKeyHash, targetMeshId, qrExpiresAt } = meshJoin;
  const qrRequestId = meshJoin.qrRequestId ?? meshJoin.requestId;
  const approverNodeId = meshJoin.qrApproverNodeId ?? meshJoin.approverNodeId;
  if (
    !qrChallenge ||
    !devicePubKeyHash ||
    !targetMeshId ||
    !qrRequestId ||
    typeof qrExpiresAt !== "number" ||
    !Number.isFinite(qrExpiresAt)
  ) {
    return null;
  }
  const expSec = Math.floor(qrExpiresAt / 1000);
  const nowSec = Math.floor(nowMs / 1000);
  if (expSec <= 0) return null;
  const candidateApprover =
    approverNodeId && SAFE_APPROVER_ID_RE.test(approverNodeId)
      ? approverNodeId
      : meshJoin.queuedBy && SAFE_APPROVER_ID_RE.test(meshJoin.queuedBy)
        ? meshJoin.queuedBy
        : targetMeshId;
  // Keep building the immutable QR URI throughout its 90s lifetime even once <60s remain.
  const remainingSec = expSec - nowSec;
  const buildNowMs =
    remainingSec > 0 && remainingSec < 60
      ? (expSec - MESH_JOIN_QR_DEFAULT_TTL_SEC) * 1000
      : nowMs;
  try {
    return buildMeshJoinQrUri({
      joinChallenge: qrChallenge,
      newDevicePubKeyHash: devicePubKeyHash,
      targetMeshId,
      approverNodeId: candidateApprover,
      requestId: qrRequestId,
      expSec,
      nowMs: buildNowMs,
    });
  } catch {
    return null;
  }
}

