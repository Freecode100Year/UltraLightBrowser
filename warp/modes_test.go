package main

import "testing"

func TestSplitProbeLinesMatchesBrowser(t *testing.T) {
	// A line with only a non-ASCII space is a (broken) link to the browser, so it must keep its position here too.
	got := splitProbeLines("a://1\r\n\u3000\r\n  b://2 \t\n\n\u00a0\nc://3\r")
	want := []string{"a://1", "\u3000", "b://2", "\u00a0", "c://3"}
	if len(got) != len(want) {
		t.Fatalf("got %q want %q", got, want)
	}
	for i := range want {
		if got[i] != want[i] {
			t.Errorf("line %d: got %q want %q", i, got[i], want[i])
		}
	}
}
