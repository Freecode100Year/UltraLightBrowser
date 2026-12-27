package main

import (
	"net/url"
	"strings"
	"testing"
	"time"
)

const testNaive = "naive+https://u:p@edge.example.com:2053?addr=2001:db8:1:2::5&rotate6=2001:db8:1:2::/64&rid=5680cee3-6b91-4739-86b8-5aded88cd227#x"

func TestParseNaive(t *testing.T) {
	p, err := parseNaive(testNaive)
	if err != nil {
		t.Fatal(err)
	}
	if p.user != "u" || p.pass != "p" || p.domain != "edge.example.com" || p.port != 2053 || p.addr != "2001:db8:1:2::5" {
		t.Fatalf("parsed %+v", p)
	}
	if p.server() != "[2001:db8:1:2::5]:2053" {
		t.Fatalf("server %s", p.server())
	}
	for _, bad := range []string{
		"naive+https://edge.example.com:2053",             // no user
		"naive+https://u:p@:2053",                         // no domain
		"naive+https://u:p@edge.example.com:99999",        // bad port
		"naive+https://u:p@edge.example.com:2053?addr=xx", // bad addr
		"https://u:p@edge.example.com:2053",               // not naive
	} {
		if _, err := parseNaive(bad); err == nil {
			t.Errorf("accepted %q", bad)
		}
	}
	if err := checkLink(testNaive); err != nil {
		t.Fatal(err)
	}
}

// The rotating addresses must be the ones the vless line with the same UUID uses,
// because the server derives both from that UUID.
func TestNaiveCandidatesMatchVless(t *testing.T) {
	now := time.Date(2026, 12, 27, 20, 0, 0, 0, time.UTC)
	vless := "vless://5680cee3-6b91-4739-86b8-5aded88cd227@[2001:db8:1:2::9]:443?security=reality"
	vc := lineCandidates(vless, "2001:db8:1:2::/64", now)
	nc := lineCandidates(testNaive, "", now)
	if len(nc) != len(vc) {
		t.Fatalf("naive %d candidates, vless %d", len(nc), len(vc))
	}
	for i := 0; i < len(vc)-1; i++ {
		vu, _ := url.Parse(vc[i])
		nu, _ := url.Parse(nc[i])
		if nu.Query().Get("addr") != vu.Hostname() {
			t.Errorf("candidate %d: naive %s, vless %s", i, nu.Query().Get("addr"), vu.Hostname())
		}
		if nu.Hostname() != "edge.example.com" {
			t.Errorf("candidate %d lost the domain: %s", i, nu.Host)
		}
	}
	if nc[len(nc)-1] != testNaive {
		t.Errorf("last candidate should be the link itself")
	}
	if !strings.Contains(hostPortOf(nc[0]), ":2053") {
		t.Errorf("hostPortOf %s", hostPortOf(nc[0]))
	}
}

func TestAutoPrefersVlessOverNaive(t *testing.T) {
	links := []string{
		"vless://5680cee3-6b91-4739-86b8-5aded88cd227@[2001:db8:1:2::9]:443?security=reality&rotate6=2001:db8:1:2::/64",
		testNaive,
	}
	c := autoCandidates(links, time.Now())
	var naive int
	for _, x := range c {
		if isNaiveLink(x) {
			naive++
		}
	}
	if naive != 5 || len(c) != 10 {
		t.Fatalf("got %d candidates, %d naive", len(c), naive)
	}
}
