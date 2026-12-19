package main

import (
	"errors"
	"net"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

func TestDNSCacheHitExpiryOwner(t *testing.T) {
	c := newDNSCache()
	now := time.Unix(1000, 0)
	c.now = func() time.Time { return now }
	var calls int
	res := func() ([]net.IP, error) { calls++; return []net.IP{net.ParseIP("1.2.3.4")}, nil }
	ownerA, ownerB := new(int), new(int)
	for i := 0; i < 3; i++ {
		if ips, err := c.Lookup(ownerA, "Example.com.", res); err != nil || len(ips) != 1 {
			t.Fatal(ips, err)
		}
	}
	if calls != 1 {
		t.Fatalf("cache missed: %d lookups", calls)
	}
	c.Lookup(ownerA, "example.com", res)
	if calls != 1 {
		t.Fatal("host key is not case/dot-insensitive")
	}
	c.Lookup(ownerB, "example.com", res) // a new tunnel must not reuse the old answer
	if calls != 2 {
		t.Fatal("answer leaked across tunnels")
	}
	now = now.Add(dnsCacheTTL + time.Second)
	c.Lookup(ownerB, "example.com", res)
	if calls != 3 {
		t.Fatal("expired entry served")
	}
	c.Forget("example.com")
	c.Lookup(ownerB, "example.com", res)
	if calls != 4 {
		t.Fatal("Forget did not drop the entry")
	}
}

func TestDNSCacheFailuresNotCachedAndResultsIsolated(t *testing.T) {
	c := newDNSCache()
	owner := new(int)
	var calls int
	fail := func() ([]net.IP, error) { calls++; return nil, errors.New("nx") }
	c.Lookup(owner, "x.test", fail)
	c.Lookup(owner, "x.test", fail)
	if calls != 2 {
		t.Fatal("failure was cached")
	}
	ok := func() ([]net.IP, error) { return []net.IP{net.ParseIP("9.9.9.9")}, nil }
	a, _ := c.Lookup(owner, "y.test", ok)
	a[0] = net.ParseIP("6.6.6.6") // the caller's slice must not alias the cache
	b, _ := c.Lookup(owner, "y.test", ok)
	if !b[0].Equal(net.ParseIP("9.9.9.9")) {
		t.Fatal("cache entry was modified through a returned slice")
	}
}

func TestDNSCacheSharesInflightLookups(t *testing.T) {
	c := newDNSCache()
	owner := new(int)
	var calls atomic.Int32
	release := make(chan struct{})
	res := func() ([]net.IP, error) {
		calls.Add(1)
		<-release
		return []net.IP{net.ParseIP("1.1.1.1")}, nil
	}
	var wg sync.WaitGroup
	for i := 0; i < 8; i++ {
		wg.Add(1)
		go func() { defer wg.Done(); c.Lookup(owner, "same.test", res) }()
	}
	time.Sleep(100 * time.Millisecond)
	close(release)
	wg.Wait()
	if calls.Load() != 1 {
		t.Fatalf("%d lookups for one name", calls.Load())
	}
}
