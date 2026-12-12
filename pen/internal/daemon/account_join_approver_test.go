package daemon

import "testing"

// goat-si/goat#5551: the joined status keeps who approved the request it completes, and nothing else of that request.
func TestJoinedStatusKeepsOnlyTheApproverOfThePendingRequestItCompletes(t *testing.T) {
	pending := &AccountMeshJoinStatus{
		State: "pending_approval", MeshID: "solo", TargetMeshID: "mesh-a", RequestID: "req",
		QueuedBy: "studio", QRApproverNodeID: "tr4fov2pz7xxeexv3efjtt35ou",
		QRRequestID: "qr-req", QRChallenge: "challenge", QRVerifyCode: "123456", QRPubKeyHash: "hash", ExpiresAt: 9,
	}
	joined := func(mesh string) *AccountMeshJoinStatus {
		return &AccountMeshJoinStatus{State: "joined", MeshID: mesh, TargetMeshID: mesh, MemberCount: 2}
	}

	got := withApproverOf(pending, joined("mesh-a"))
	if got.QueuedBy != "studio" || got.QRApproverNodeID != "tr4fov2pz7xxeexv3efjtt35ou" {
		t.Fatalf("joined = %+v, want the approver of the pending request", got)
	}
	if got.RequestID != "" || got.QRRequestID != "" || got.QRChallenge != "" || got.QRVerifyCode != "" ||
		got.QRPubKeyHash != "" || got.ExpiresAt != 0 {
		t.Fatalf("joined kept request fields: %+v", got)
	}
	if pending.State != "pending_approval" {
		t.Fatal("the pending status was changed")
	}

	// Another mesh, a fresh flow ("joining" replaces an earlier flow's request), no earlier status, or a status that is
	// not joined: nothing carries over.
	for name, tc := range map[string]struct{ prev, next *AccountMeshJoinStatus }{
		"other mesh":  {pending, joined("mesh-b")},
		"fresh flow":  {&AccountMeshJoinStatus{State: "joining", TargetMeshID: "mesh-a"}, joined("mesh-a")},
		"no earlier":  {nil, joined("mesh-a")},
		"not joined":  {pending, &AccountMeshJoinStatus{State: "expired", TargetMeshID: "mesh-a"}},
		"no mesh ids": {&AccountMeshJoinStatus{State: "pending_approval", QueuedBy: "studio"}, &AccountMeshJoinStatus{State: "joined"}},
	} {
		if got := withApproverOf(tc.prev, tc.next); got.QueuedBy != "" || got.QRApproverNodeID != "" {
			t.Fatalf("%s: carried the approver: %+v", name, got)
		}
	}
	if withApproverOf(pending, nil) != nil {
		t.Fatal("a cleared status must stay cleared")
	}
}
