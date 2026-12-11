package wire

// In-band entitlement renewal on an uplink (contract "Entitlement renewal on the uplink", v1.21): the relay sends AuthRefreshCap after
// authentication when it takes renewals; the node then sends AuthRefreshPrefix + "<seq>:<token>" and the relay answers
// AuthRefreshOK + "<seq>:<exp>" or AuthRefreshNo + "<seq>:<reason>".
const (
	AuthRefreshCap    = "cap:1:auth-refresh"
	AuthRefreshPrefix = "auth:"
	AuthRefreshOK     = "auth-ok:"
	AuthRefreshNo     = "auth-no:"
)
