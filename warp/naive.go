package main

// NaiveProxy lines. The official NaiveProxy client (BSD-3-Clause, Chromium's
// network stack, so its TLS looks like Chrome's) runs as a child process with
// a SOCKS5 listener on 127.0.0.1; the helper sends every connection there.
//
// Link: naive+https://<user>:<pass>@<domain>:<port>?addr=<server IP>&rotate6=<its /64>&rid=<id>#name
//   domain   name on the server's certificate (also the SNI)
//   addr     IP to connect to; without it the domain is looked up normally
//   rotate6  with rid: follow the server's rotating IPv6 addresses (see
//            rotate.go), computed from rid exactly like a vless line from its UUID
//
// The client program is looked up next to this helper: naive.exe (Windows),
// naive (Linux) or libnaive.so (Android, where executables ship as libraries),
// or at ULB_NAIVE.

import (
	"context"
	"errors"
	"fmt"
	"net"
	"net/netip"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"sync"
	"time"

	"golang.org/x/net/proxy"
)

type naiveProfile struct {
	user, pass, domain string
	port               int
	addr               string // IP literal or ""
	rotate6, rid       string
}

// checkLink reports whether a link can be used, without starting anything.
func checkLink(link string) error {
	if isNaiveLink(link) {
		_, err := parseNaive(link)
		return err
	}
	if isAnyTLSLink(link) {
		_, err := parseAnyTLS(link)
		return err
	}
	if isTUICLink(link) {
		_, err := parseTUIC(link)
		return err
	}
	_, _, err := parseLink(link)
	return err
}

func isNaiveLink(link string) bool {
	return strings.HasPrefix(strings.ToLower(strings.TrimSpace(link)), "naive+https://")
}

func parseNaive(link string) (*naiveProfile, error) {
	u, err := url.Parse(strings.TrimSpace(link))
	if err != nil || !strings.EqualFold(u.Scheme, "naive+https") {
		return nil, fmt.Errorf("naive+https:// 链接格式不正确")
	}
	if u.User == nil || u.User.Username() == "" {
		return nil, fmt.Errorf("NaiveProxy 链接缺少用户名")
	}
	pass, _ := u.User.Password()
	domain := u.Hostname()
	if domain == "" || strings.ContainsAny(domain, " ,;[]") {
		return nil, fmt.Errorf("NaiveProxy 链接缺少服务器域名")
	}
	port := 443
	if u.Port() != "" {
		if port, err = strconv.Atoi(u.Port()); err != nil || port < 1 || port > 65535 {
			return nil, fmt.Errorf("服务器端口不正确")
		}
	}
	q := u.Query()
	p := &naiveProfile{user: u.User.Username(), pass: pass, domain: domain, port: port,
		rotate6: strings.TrimSpace(q.Get("rotate6")), rid: strings.TrimSpace(q.Get("rid"))}
	if a := strings.Trim(strings.TrimSpace(q.Get("addr")), "[]"); a != "" {
		ip, err := netip.ParseAddr(a)
		if err != nil {
			return nil, fmt.Errorf("NaiveProxy 链接的 addr 不是 IP 地址")
		}
		p.addr = ip.String()
	}
	return p, nil
}

// server is "addr:port" (or "domain:port") for status lines.
func (p *naiveProfile) server() string {
	host := p.domain
	if p.addr != "" {
		host = p.addr
	}
	return net.JoinHostPort(host, strconv.Itoa(p.port))
}

// naiveCandidates is lineCandidates for a naive link: the rotating addresses
// replace addr, the domain (certificate and SNI) stays.
func naiveCandidates(link string, now time.Time) []string {
	p, err := parseNaive(link)
	if err != nil || p.rid == "" {
		return []string{link}
	}
	prefix, err := netip.ParsePrefix(p.rotate6)
	if err != nil || !prefix.Addr().Is6() || prefix.Bits() > 64 {
		return []string{link}
	}
	u, _ := url.Parse(strings.TrimSpace(link))
	at := func(a netip.Addr) string {
		v := *u
		q := v.Query()
		q.Set("addr", a.String())
		v.RawQuery = q.Encode()
		return v.String()
	}
	n, d, m := rotatePeriod(now), utcDayPeriod(now), legacyRotatePeriod(now)
	var out []string
	seen := map[string]bool{}
	for _, l := range []string{
		at(rotatedAddr(prefix, p.rid, n)),
		at(rotatedAddr(prefix, p.rid, n-1)),
		at(utcDayAddr(prefix, p.rid, d)),
		at(legacyRotatedAddr(prefix, p.rid, m)),
		link,
	} {
		if !seen[l] {
			seen[l] = true
			out = append(out, l)
		}
	}
	return out
}

func naiveBinary() (string, error) {
	if p := os.Getenv("ULB_NAIVE"); p != "" {
		return p, nil
	}
	self, err := os.Executable()
	if err != nil {
		return "", err
	}
	dir := filepath.Dir(self)
	names := []string{"naive", "libnaive.so"}
	if runtime.GOOS == "windows" {
		names = []string{"naive.exe"}
	}
	for _, name := range names {
		path := filepath.Join(dir, name)
		if st, err := os.Stat(path); err == nil && !st.IsDir() {
			return path, nil
		}
	}
	return "", errNoNaive
}

// errNoNaive is shown to users as is: reinstalling fixes it, unlike a dead server.
var errNoNaive = errors.New("缺少 NaiveProxy 组件，请重新安装浏览器")

type naiveLineEngine struct {
	cmd    *exec.Cmd
	dialer proxy.ContextDialer
	once   sync.Once
	done   chan struct{}
}

func freeLocalPort() (int, error) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return 0, err
	}
	defer ln.Close()
	return ln.Addr().(*net.TCPAddr).Port, nil
}

func startNaive(link string) (lineEngine, string, error) {
	p, err := parseNaive(link)
	if err != nil {
		return nil, "", err
	}
	bin, err := naiveBinary()
	if err != nil {
		return nil, "", err
	}
	port, err := freeLocalPort()
	if err != nil {
		return nil, "", err
	}
	listen := net.JoinHostPort("127.0.0.1", strconv.Itoa(port))
	upstream := url.URL{Scheme: "https", User: url.UserPassword(p.user, p.pass), Host: net.JoinHostPort(p.domain, strconv.Itoa(p.port))}
	args := []string{"--listen=socks://" + listen, "--proxy=" + upstream.String(), "--log="}
	if p.addr != "" {
		ip := p.addr
		if strings.Contains(ip, ":") {
			ip = "[" + ip + "]"
		}
		args = append(args, fmt.Sprintf("--host-resolver-rules=MAP %s %s", p.domain, ip))
	}
	cmd := exec.Command(bin, args...)
	cmd.Stdin, cmd.Stdout, cmd.Stderr = nil, nil, nil
	prepareChild(cmd)
	if err := cmd.Start(); err != nil {
		return nil, "", fmt.Errorf("NaiveProxy 组件启动失败")
	}
	adoptChild(cmd)
	e := &naiveLineEngine{cmd: cmd, done: make(chan struct{})}
	go func() { cmd.Wait(); close(e.done) }()

	// Wait for the SOCKS listener.
	deadline := time.Now().Add(5 * time.Second)
	for {
		c, err := net.DialTimeout("tcp", listen, 300*time.Millisecond)
		if err == nil {
			c.Close()
			break
		}
		select {
		case <-e.done:
			return nil, "", fmt.Errorf("NaiveProxy 组件启动后退出了")
		default:
		}
		if time.Now().After(deadline) {
			e.Close()
			return nil, "", fmt.Errorf("NaiveProxy 组件没有就绪")
		}
		time.Sleep(100 * time.Millisecond)
	}
	d, err := proxy.SOCKS5("tcp", listen, nil, proxy.Direct)
	if err != nil {
		e.Close()
		return nil, "", err
	}
	e.dialer = d.(proxy.ContextDialer)
	return e, p.server(), nil
}

func (e *naiveLineEngine) Dial(ctx context.Context, host string, port int) (net.Conn, error) {
	select {
	case <-e.done:
		return nil, fmt.Errorf("NaiveProxy 组件已退出")
	default:
	}
	return e.dialer.DialContext(ctx, "tcp", net.JoinHostPort(host, strconv.Itoa(port)))
}

func (e *naiveLineEngine) Close() error {
	e.once.Do(func() {
		if e.cmd.Process != nil {
			e.cmd.Process.Kill()
		}
	})
	return nil
}
