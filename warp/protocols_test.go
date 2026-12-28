package main

import "testing"

func TestNewProtocolLinks(t *testing.T) {
	good := []string{
		"anytls://secret@example.com:443?sni=cdn.example.com#a",
		"anytls://secret@example.com:443/?security=tls&fp=firefox&type=tcp&insecure=0",
		"tuic://" + testUUID + ":secret@example.com:443?sni=example.com&alpn=h3&congestion_control=bbr&udp_relay_mode=native#t",
		"tuic://" + testUUID + ":secret@[2001:db8::1]:8443?sni=example.com",
		// Labels and flags that subscription exporters add (seen in real feeds, 2026-12).
		"anytls://secret@example.com:443?security=tls&packetEncoding=none&sub_tag=R002-260618&udp=1",
		"anytls://secret@example.com:443?security=none&username=x&alpn=h2#n",
		"tuic://" + testUUID + ":secret@example.com:443?sni=example.com&udp=true&sub_tag=M002-260618",
		"http://example.com:8080",
		"http://user:pw@192.0.2.1:3128/#name",
		"https://user:pw@proxy.example.com:443",
	}
	for _, l := range good {
		if err := checkLink(l); err != nil {
			t.Errorf("%s: %v", l, err)
		}
	}
	bad := []string{
		"anytls://example.com:443",                         // no password
		"anytls://secret@example.com:443?insecure=1",       // skips the certificate check
		"anytls://secret@example.com:443?fp=nonsense",      // unknown fingerprint
		"anytls://secret@example.com:443?security=reality", // not TLS
		"anytls://secret@example.com:443?obfs=salamander",  // unknown params that may matter stay refused
		"anytls://secret@example.com:443?allowInsecure=1&sub_tag=x",
		"tuic://secret@example.com:443",           // v4 token / no UUID
		"tuic://" + testUUID + "@example.com:443", // no password
		"tuic://" + testUUID + ":pw@example.com:443?allow_insecure=1",
		"tuic://" + testUUID + ":pw@example.com:443?disable_sni=1",
		"tuic://" + testUUID + ":pw@example.com:443?congestion_control=brutal",
		"http://example.com/",                                // a web page, not a proxy
		"https://sub.example.com:8443/api/v1/client?token=x", // a subscription address
		"https://proxy.example.com:443?insecure=1",
	}
	for _, l := range bad {
		if err := checkLink(l); err == nil {
			t.Errorf("accepted %s", l)
		}
	}
}

func TestNewProtocolDispatch(t *testing.T) {
	if !isAnyTLSLink(" AnyTLS://x@h:1") || !isTUICLink("TUIC://x:y@h:1") || isTUICLink("vless://x@h:1") {
		t.Fatal("scheme detection")
	}
	p, err := parseAnyTLS("anytls://u:pw@example.com:443")
	if err != nil || p.password != "pw" || p.sni != "example.com" || p.server() != "example.com:443" {
		t.Fatalf("anytls user:password form: %+v %v", p, err)
	}
	q, err := parseTUIC("tuic://" + testUUID + ":pw@[2001:db8::1]:443?sni=example.com&alpn=h3,h2")
	if err != nil || q.server() != "[2001:db8::1]:443" || len(q.alpn) != 2 || q.congestion != "bbr" {
		t.Fatalf("tuic: %+v %v", q, err)
	}
}
