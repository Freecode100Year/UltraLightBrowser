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
	_ "time/tzdata" // America/New_York on Windows and Android too, which have no zone database here
)

// Rotating line address.
//
// A line server with a routed IPv6 /64 answers on a different address every day,
// switching at 4 pm US Eastern time (16:00 in New York, daylight saving included).
// Server and browser derive the same address from the line's UUID and the day, so
// nothing has to be looked up or published:
//
//	day     = the New York date, minus one before 16:00, as days since 1970-01-01
//	suffix  = first 8 bytes of SHA-256("ulb-line-v3|" + uuid + "|" + day)
//	address = prefix (first 64 bits) + suffix
//
// Older schedules, each with its own tag so they never produce the same address:
//
//	ulb-line-v2  v2.13–v2.14  unix seconds / 86400 (a new address at 00:00 UTC)
//	ulb-line-v1  until v2.12  unix seconds / 259200 (every 3 days)
//
// server/ulb-line-ipv6.sh does the same on the server and keeps answering the older
// schedules for browsers that have not been updated. The browser tries today's
// address, then yesterday's (clock skew, a server that has not switched yet), then
// the older schedules' current addresses, then the address written in the link,
// so a server that does not rotate keeps working.
const RotatePeriod = 24 * time.Hour

// RotateHour is the hour (New York time) at which a new address starts.
const RotateHour = 16

var eastern = func() *time.Location {
	if l, err := time.LoadLocation("America/New_York"); err == nil {
		return l
	}
	return time.FixedZone("EST", -5*3600) // cannot happen with the embedded zone database
}()

// LegacyRotatePeriod is the 3-day schedule of browsers before v2.13.
const LegacyRotatePeriod = 3 * 24 * time.Hour

// rotatePeriod is the day of the address in use at t: a new one starts at 16:00
// New York time.
func rotatePeriod(t time.Time) int64 {
	lt := t.In(eastern)
	y, m, d := lt.Date()
	if lt.Hour() < RotateHour {
		d--
	}
	return time.Date(y, m, d, 0, 0, 0, 0, time.UTC).Unix() / 86400
}

// utcDayPeriod is the v2.13–v2.14 day (a new address at 00:00 UTC).
func utcDayPeriod(t time.Time) int64 { return t.Unix() / 86400 }

func legacyRotatePeriod(t time.Time) int64 { return t.Unix() / int64(LegacyRotatePeriod/time.Second) }

// rotatedAddr is the line address for one day (16:00 to 16:00 New York time).
func rotatedAddr(prefix netip.Prefix, uuid string, period int64) netip.Addr {
	return addrFor(prefix, "ulb-line-v3", uuid, period)
}

// utcDayAddr is the line address for one UTC day of the v2.13–v2.14 schedule.
func utcDayAddr(prefix netip.Prefix, uuid string, period int64) netip.Addr {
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
	if isNaiveLink(link) {
		return naiveCandidates(link, now)
	}
	p, err := netip.ParsePrefix(strings.TrimSpace(prefix))
	if err != nil || !p.Addr().Is6() || p.Bits() > 64 {
		return []string{link}
	}
	u, err := url.Parse(strings.TrimSpace(link))
	if err != nil || u.User == nil || u.Port() == "" {
		return []string{link}
	}
	n, d, m := rotatePeriod(now), utcDayPeriod(now), legacyRotatePeriod(now)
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
	add(at(utcDayAddr(p, uuid, d)))
	add(at(legacyRotatedAddr(p, uuid, m)))
	add(link)
	return out
}

// hostPortOf is "host:port" of a link, for status lines.
func hostPortOf(link string) string {
	if p, err := parseNaive(link); err == nil {
		return p.server()
	}
	u, err := url.Parse(link)
	if err != nil {
		return ""
	}
	if _, err := strconv.Atoi(u.Port()); err != nil {
		return ""
	}
	return net.JoinHostPort(u.Hostname(), u.Port())
}
