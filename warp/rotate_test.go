package main

import (
	"net/netip"
	"strings"
	"testing"
	"time"
)

// A made-up line (documentation prefix 2001:db8::/32, dummy UUID and key).
// Do not put the built-in public line here: it is kept out of plain text on purpose.
const testLink = "vless://00000000-1111-4222-8333-444444444444@[2001:db8:1:2::10]:443?encryption=none&flow=xtls-rprx-vision&security=reality&sni=www.example.com&fp=chrome&pbk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&sid=01&type=tcp"

// The server script computes the same addresses with
//
//	printf 'ulb-line-v3|%s|%d' "$UUID" "$PERIOD" | sha256sum | cut -c1-16   (daily, 4 pm New York)
//	printf 'ulb-line-v2|%s|%d' "$UUID" "$PERIOD" | sha256sum | cut -c1-16   (daily, 00:00 UTC, v2.13–v2.14)
//	printf 'ulb-line-v1|%s|%d' "$UUID" "$PERIOD" | sha256sum | cut -c1-16   (old 3-day)
//
// These vectors were produced that way; if they change, servers and browsers disagree.
func TestRotatedAddrMatchesServerScript(t *testing.T) {
	p := netip.MustParsePrefix("2001:db8:1:2::/64")
	if got, want := rotatedAddr(p, "00000000-1111-4222-8333-444444444444", 20806), netip.MustParseAddr("2001:db8:1:2:644c:7a28:e43f:af44"); got != want {
		t.Fatalf("daily 4 pm: got %s, want %s", got, want)
	}
	if got, want := utcDayAddr(p, "00000000-1111-4222-8333-444444444444", 20766), netip.MustParseAddr("2001:db8:1:2:1795:7679:50ac:d7eb"); got != want {
		t.Fatalf("daily UTC: got %s, want %s", got, want)
	}
	if got, want := legacyRotatedAddr(p, "00000000-1111-4222-8333-444444444444", 6922), netip.MustParseAddr("2001:db8:1:2:b7b:8019:b6d2:90a3"); got != want {
		t.Fatalf("3-day: got %s, want %s", got, want)
	}
	// Upper-case UUIDs give the same address.
	if a, b := rotatedAddr(p, "abcdef00-1111-4222-8333-444444444444", 6922), rotatedAddr(p, "ABCDEF00-1111-4222-8333-444444444444", 6922); a != b {
		t.Fatalf("case: %s != %s", a, b)
	}
}

// A new address starts at 16:00 New York time, winter and summer.
func TestRotatePeriodSwitchesAt4pmNewYork(t *testing.T) {
	for _, c := range []struct {
		unix int64
		want int64
		what string
	}{
		{1797800399, 20806, "2026-12-20 15:59:59 EST is still the 19th's address"},
		{1797800400, 20807, "2026-12-20 16:00:00 EST starts the 20th's"},
		{1805054399, 20890, "2027-03-14 15:59:59 EDT (daylight saving began that morning)"},
		{1805054400, 20891, "2027-03-14 16:00:00 EDT"},
		{1814473800, 21000, "2027-07-01 16:30 EDT"},
	} {
		if got := rotatePeriod(time.Unix(c.unix, 0)); got != c.want {
			t.Errorf("%s: got day %d, want %d", c.what, got, c.want)
		}
	}
	start := time.Unix(20766*86400, 0)
	if utcDayPeriod(start) != 20766 || utcDayPeriod(start.Add(-time.Second)) != 20765 {
		t.Fatal("UTC day boundaries wrong")
	}
	if RotatePeriod != 24*time.Hour || LegacyRotatePeriod != 72*time.Hour {
		t.Fatal("periods changed")
	}
	old := time.Unix(6922*259200, 0)
	if legacyRotatePeriod(old) != 6922 || legacyRotatePeriod(old.Add(-time.Second)) != 6921 {
		t.Fatal("legacy period boundaries wrong")
	}
}

func TestLineCandidates(t *testing.T) {
	now := time.Unix(6922*259200+100, 0) // 4 pm day 20765, UTC day 20766, 3-day period 6922
	c := lineCandidates(testLink, "2001:db8:1:2::/64", now)
	if len(c) != 5 {
		t.Fatalf("want 5 candidates, got %d: %v", len(c), c)
	}
	p := netip.MustParsePrefix("2001:db8:1:2::/64")
	if want := rotatedAddr(p, "00000000-1111-4222-8333-444444444444", 20765).String(); !strings.Contains(c[0], "@["+want+"]:443?") {
		t.Fatalf("first candidate is not today's address %s: %s", want, c[0])
	}
	// Then yesterday's, then the older schedules (servers not yet updated).
	if !strings.Contains(c[2], "@[2001:db8:1:2:1795:7679:50ac:d7eb]:443?") {
		t.Fatalf("third candidate is not the UTC-day address: %s", c[2])
	}
	if !strings.Contains(c[3], "@[2001:db8:1:2:b7b:8019:b6d2:90a3]:443?") {
		t.Fatalf("fourth candidate is not the old 3-day address: %s", c[3])
	}
	if c[4] != testLink {
		t.Fatalf("last candidate must be the link itself")
	}
	for _, l := range c {
		if _, _, err := parseLink(l); err != nil {
			t.Fatalf("candidate does not parse: %v\n%s", err, l)
		}
		if !strings.Contains(l, "pbk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA") || !strings.Contains(l, "sni=www.example.com") {
			t.Fatalf("candidate lost parameters: %s", l)
		}
	}
	// Next day: the new address comes first and today's second.
	n := lineCandidates(testLink, "2001:db8:1:2::/64", now.Add(RotatePeriod))
	if n[1] != c[0] || n[0] == c[0] {
		t.Fatalf("rotation order wrong: %v", n)
	}
}

func TestLineCandidatesWithoutRotation(t *testing.T) {
	for _, prefix := range []string{"", "nonsense", "10.0.0.0/8", "2001:db8::/96"} {
		if c := lineCandidates(testLink, prefix, time.Now()); len(c) != 1 || c[0] != testLink {
			t.Fatalf("prefix %q: want the link only, got %v", prefix, c)
		}
	}
}

func TestLinkWithRotate6StillParses(t *testing.T) {
	l := testLink + "&rotate6=2001:db8:1:2::/64"
	if _, _, err := parseLink(l); err != nil {
		t.Fatalf("rotate6 parameter breaks the link: %v", err)
	}
	if c := lineCandidates(l, "2001:db8:1:2::/64", time.Now()); len(c) != 5 {
		t.Fatalf("want 5 candidates, got %v", c)
	}
}

// Several rotating servers in one automatic line (the built-in public lines):
// each link's &rotate6 gives its own rotating addresses, then its fixed one.
func TestAutoCandidatesRotatePerServer(t *testing.T) {
	now := time.Unix(6922*259200+100, 0)
	a := testLink + "&rotate6=2001:db8:1:2::/64"
	b := strings.Replace(testLink, "[2001:db8:1:2::10]", "[2001:db8:9:9::20]", 1) + "&rotate6=2001:db8:9:9::/64"
	plain := strings.Replace(testLink, "[2001:db8:1:2::10]", "[2001:db8:5:5::30]", 1)
	c := autoCandidates([]string{a, b, plain}, now)
	if len(c) != 11 {
		t.Fatalf("want 5 + 5 + 1 candidates, got %d: %v", len(c), c)
	}
	if !strings.Contains(c[0], "@[2001:db8:1:2:") || c[4] != a {
		t.Fatalf("first server's rotating addresses must come first, then its link: %v", c[:5])
	}
	if !strings.Contains(c[5], "@[2001:db8:9:9:") || c[9] != b {
		t.Fatalf("second server rotates within its own /64: %v", c[5:10])
	}
	if c[10] != plain {
		t.Fatalf("a link without rotate6 is used as is: %s", c[10])
	}
	if next := autoCandidates([]string{a, b}, now.Add(RotatePeriod)); next[0] == c[0] || next[1] != c[0] {
		t.Fatalf("the next day must start with a new address, today's second: %v", next[:2])
	}
}
