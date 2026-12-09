package pathrace

import "testing"

// ForgetNodeRelayWinner drops one node's relay win and leaves the others.
func TestForgetNodeRelayWinnerDropsOnlyThatNode(t *testing.T) {
	ForgetRelayWinners()
	t.Cleanup(ForgetRelayWinners)
	noteWinner("a", true)
	noteWinner("b", true)
	ForgetNodeRelayWinner("a")
	if RelayWonLast("a") {
		t.Fatal("a's relay win survived ForgetNodeRelayWinner")
	}
	if !RelayWonLast("b") {
		t.Fatal("ForgetNodeRelayWinner(a) dropped b's relay win")
	}
	ForgetNodeRelayWinner("unknown")
	if !RelayWonLast("b") {
		t.Fatal("forgetting an unknown node changed b")
	}
}
