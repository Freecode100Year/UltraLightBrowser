package main

import (
	"crypto/sha256"
	"encoding/binary"
	"fmt"
	"net"
	"net/netip"
	"net/url"
	"strconv"
	"strings"
	"time"
)

// Rotating line address.
//
// A line server with a routed IPv6 /64 can answer on a different address every
// RotatePeriod. Server and browser derive the same address from the line's UUID
// and the period number, so nothing has to be looked up or published:
//
//	period  = unix seconds / 86400             (1 day)
//	suffix  = first 8 bytes of SHA-256("ulb-line-v2|" + uuid + "|" + period)
//	address = prefix (first 64 bits) + suffix
//
// Until v2.12 the period was 3 days (259200 s) with the tag "ulb-line-v1"; servers
// that still run that schedule are tried too. The different tag keeps the two
// schedules from ever producing the same address.
//
// server/ulb-line-ipv6.sh does the same on the server (and keeps answering the old
// 3-day addresses for browsers that have not been updated). The browser tries
// today's address, then yesterday's (clock skew, a server that has not switched
// yet), then the old 3-day addresses, then the address written in the link, so a
// server that does not rotate keeps working.
const RotatePeriod = 24 * time.Hour

// LegacyRotatePeriod is the 3-day schedule of browsers before v2.13.
const LegacyRotatePeriod = 3 * 24 * time.Hour

func rotatePeriod(t time.Time) int64 { return t.Unix() / int64(RotatePeriod/time.Second) }

func legacyRotatePeriod(t time.Time) int64 { return t.Unix() / int64(LegacyRotatePeriod/time.Second) }

// rotatedAddr is the line address for one day.
func rotatedAddr(prefix netip.Prefix, uuid string, period int64) netip.Addr {
	return addrFor(prefix, "ulb-line-v2", uuid, period)
}

// legacyRotatedAddr is the line address for one 3-day period of the old schedule.
func legacyRotatedAddr(prefix netip.Prefix, uuid string, period int64) netip.Addr {
	return addrFor(prefix, "ulb-line-v1", uuid, period)
}

func addrFor(prefix netip.Prefix, tag, uuid string, period int64) netip.Addr {
	sum := sha256.Sum256([]byte(fmt.Sprintf("%s|%s|%d", tag, strings.ToLower(uuid), period)))
	b := prefix.Masked().Addr().As16()
	copy(b[8:], sum[:8])
	if binary.BigEndian.Uint64(b[8:]) == 0 {
		b[15] = 1 // never the subnet-router anycast address
	}
	return netip.AddrFrom16(b)
}

// lineCandidates lists the links to try, best first. With an empty or invalid
// prefix it is just the link itself.
func lineCandidates(link, prefix string, now time.Time) []string {
	p, err := netip.ParsePrefix(strings.TrimSpace(prefix))
	if err != nil || !p.Addr().Is6() || p.Bits() > 64 {
		return []string{link}
	}
	u, err := url.Parse(strings.TrimSpace(link))
	if err != nil || u.User == nil || u.Port() == "" {
		return []string{link}
	}
	n, m := rotatePeriod(now), legacyRotatePeriod(now)
	var out []string
	seen := map[string]bool{}
	add := func(l string) {
		if !seen[l] {
			seen[l] = true
			out = append(out, l)
		}
	}
	at := func(a netip.Addr) string {
		v := *u
		v.Host = net.JoinHostPort(a.String(), u.Port())
		return v.String()
	}
	uuid := u.User.Username()
	add(at(rotatedAddr(p, uuid, n)))
	add(at(rotatedAddr(p, uuid, n-1)))
	add(at(legacyRotatedAddr(p, uuid, m)))
	add(at(legacyRotatedAddr(p, uuid, m-1)))
	add(link)
	return out
}

// hostPortOf is "host:port" of a link, for status lines.
func hostPortOf(link string) string {
	u, err := url.Parse(link)
	if err != nil {
		return ""
	}
	if _, err := strconv.Atoi(u.Port()); err != nil {
		return ""
	}
	return net.JoinHostPort(u.Hostname(), u.Port())
}
