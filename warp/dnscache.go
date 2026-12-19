package main

import (
	"net"
	"strings"
	"sync"
	"time"
)

// A browser opens many connections to the same few names, and every lookup inside
// the WireGuard tunnel is a round trip to Cloudflare DNS before the connection can
// even start. Answers are kept for a short time, and lookups for the same name that
// are already in flight share one answer. Failures are never cached.
const (
	dnsCacheTTL = 60 * time.Second
	dnsCacheMax = 512
)

type dnsEntry struct {
	owner   any // the tunnel network stack the answer came from; a new tunnel starts empty
	ips     []net.IP
	expires time.Time
}

type dnsFlight struct {
	done chan struct{}
	ips  []net.IP
	err  error
}

type dnsCache struct {
	mu      sync.Mutex
	entries map[string]dnsEntry
	flights map[string]*dnsFlight
	now     func() time.Time
}

func newDNSCache() *dnsCache {
	return &dnsCache{entries: map[string]dnsEntry{}, flights: map[string]*dnsFlight{}, now: time.Now}
}

func dnsKey(host string) string { return strings.ToLower(strings.TrimSuffix(host, ".")) }

func copyIPs(in []net.IP) []net.IP { return append([]net.IP(nil), in...) }

// Lookup returns the cached answer for host or runs resolve once for all callers asking at the same time.
func (c *dnsCache) Lookup(owner any, host string, resolve func() ([]net.IP, error)) ([]net.IP, error) {
	key := dnsKey(host)
	c.mu.Lock()
	if e, ok := c.entries[key]; ok {
		if e.owner == owner && c.now().Before(e.expires) {
			ips := copyIPs(e.ips)
			c.mu.Unlock()
			return ips, nil
		}
		delete(c.entries, key)
	}
	if f, ok := c.flights[key]; ok {
		c.mu.Unlock()
		<-f.done
		return copyIPs(f.ips), f.err
	}
	f := &dnsFlight{done: make(chan struct{})}
	c.flights[key] = f
	c.mu.Unlock()

	f.ips, f.err = resolve()

	c.mu.Lock()
	delete(c.flights, key)
	if f.err == nil && len(f.ips) > 0 {
		if len(c.entries) >= dnsCacheMax {
			c.entries = map[string]dnsEntry{} // simple bound; the cache refills within seconds
		}
		c.entries[key] = dnsEntry{owner: owner, ips: copyIPs(f.ips), expires: c.now().Add(dnsCacheTTL)}
	}
	c.mu.Unlock()
	close(f.done)
	return copyIPs(f.ips), f.err
}

// Forget drops a name, used when connecting to its cached addresses failed.
func (c *dnsCache) Forget(host string) {
	c.mu.Lock()
	delete(c.entries, dnsKey(host))
	c.mu.Unlock()
}
