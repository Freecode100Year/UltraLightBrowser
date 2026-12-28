package main

// TUIC v5 lines (tuic://). The protocol client is mihomo's transport/tuic
// (GPL-3.0, github.com/MetaCubeX/mihomo) on its QUIC fork. The UDP socket is
// opened here with the standard library: no interface monitor or netlink, so
// it also works inside the Android app sandbox (sing-box's TUIC did not).
// Only TCP is relayed, like every other line here.
//
// Link: tuic://<uuid>:<password>@<host>:<port>?sni=<name>&alpn=h3&congestion_control=bbr#name
// The certificate is always checked; links that skip the check are refused
// like for the other protocols.

import (
	"context"
	"fmt"
	"math"
	"net"
	"net/netip"
	"net/url"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/gofrs/uuid/v5"
	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/transport/tuic"
	tuiccommon "github.com/metacubex/mihomo/transport/tuic/common"
	"github.com/metacubex/quic-go"
	"github.com/metacubex/tls"
)

type tuicProfile struct {
	id                    [16]byte
	password, host, sni   string
	port                  int
	alpn                  []string
	congestion, udpRelay  string
	disableSNI, reduceRTT bool
}

func isTUICLink(link string) bool {
	return strings.HasPrefix(strings.ToLower(strings.TrimSpace(link)), "tuic://")
}

func (p *tuicProfile) server() string { return net.JoinHostPort(p.host, strconv.Itoa(p.port)) }

func parseTUIC(link string) (*tuicProfile, error) {
	u, err := url.Parse(strings.TrimSpace(link))
	if err != nil || u.Hostname() == "" {
		return nil, fmt.Errorf("TUIC 链接格式不正确")
	}
	port, err := strconv.Atoi(u.Port())
	if err != nil || port < 1 || port > 65535 {
		return nil, fmt.Errorf("服务器端口不正确")
	}
	if u.User == nil {
		return nil, fmt.Errorf("TUIC 链接缺少 UUID 和密码")
	}
	id, err := uuid.FromString(u.User.Username())
	if err != nil {
		return nil, fmt.Errorf("TUIC 链接的 UUID 不正确")
	}
	pass, _ := u.User.Password()
	if pass == "" {
		// Only TUIC v5 (UUID + password) is supported; v4 used a single token.
		return nil, fmt.Errorf("TUIC 链接缺少密码（只支持 TUIC v5）")
	}
	q, err := url.ParseQuery(u.RawQuery)
	if err != nil {
		return nil, fmt.Errorf("线路参数格式不正确")
	}
	p := &tuicProfile{id: id, password: pass, host: u.Hostname(), port: port, alpn: []string{"h3"}, congestion: "bbr", udpRelay: "native"}
	for k, v := range q {
		if len(v) != 1 {
			return nil, fmt.Errorf("线路参数 %s 重复填写", k)
		}
		val := strings.TrimSpace(v[0])
		switch strings.ToLower(k) {
		case "sni", "peer":
			p.sni = val
		case "alpn":
			if val != "" {
				p.alpn = strings.Split(val, ",")
			}
		case "congestion_control", "congestion-controller", "congestion":
			switch strings.ToLower(val) {
			case "", "bbr":
				p.congestion = "bbr"
			case "cubic", "new_reno":
				p.congestion = strings.ToLower(val)
			default:
				return nil, fmt.Errorf("不支持拥塞控制 %s", val)
			}
		case "udp_relay_mode", "udp-relay-mode":
			switch strings.ToLower(val) {
			case "", "native", "quic":
				if val != "" {
					p.udpRelay = strings.ToLower(val)
				}
			default:
				return nil, fmt.Errorf("不支持 UDP 转发模式 %s", val)
			}
		case "disable_sni", "disable-sni":
			p.disableSNI = val == "1" || strings.EqualFold(val, "true")
		case "reduce_rtt", "reduce-rtt", "zero_rtt_handshake":
			p.reduceRTT = val == "1" || strings.EqualFold(val, "true")
		case "insecure", "allowinsecure", "allow_insecure", "skip-cert-verify":
			if val == "1" || strings.EqualFold(val, "true") {
				return nil, fmt.Errorf("不支持跳过证书验证的线路")
			}
		case "version":
			if val != "" && val != "5" {
				return nil, fmt.Errorf("只支持 TUIC v5")
			}
		case "udp":
			// Clash-style "UDP allowed" flag; the browser only sends TCP through the line.
		default:
			if isLabelParam(k) {
				continue
			}
			return nil, fmt.Errorf("暂不支持线路参数 %s", k)
		}
	}
	if p.disableSNI {
		// Without SNI the certificate cannot be checked by name.
		return nil, fmt.Errorf("不支持关闭 SNI 的 TUIC 线路（无法验证证书）")
	}
	if p.sni == "" {
		p.sni = p.host
	}
	return p, nil
}

// isLabelParam reports query keys that only name or group a node in a subscription
// (sub_tag=R002-260618, remarks=...). They change nothing about the connection.
func isLabelParam(k string) bool {
	switch strings.ToLower(k) {
	case "sub_tag", "subtag", "tag", "remarks", "remark", "name", "group", "emoji":
		return true
	}
	return false
}

type tuicLineEngine struct {
	client *tuic.PoolClient

	mu     sync.Mutex
	conns  map[*quic.Conn]net.PacketConn
	closed bool
}

func startTUIC(link string) (lineEngine, string, error) {
	p, err := parseTUIC(link)
	if err != nil {
		return nil, "", err
	}
	const maxOpenStreams = 100
	streams := int64(maxOpenStreams + int(math.Ceil(maxOpenStreams/10.0)))
	qc := &quic.Config{
		InitialStreamReceiveWindow:     tuiccommon.DefaultStreamReceiveWindow / 10,
		MaxStreamReceiveWindow:         tuiccommon.DefaultStreamReceiveWindow,
		InitialConnectionReceiveWindow: tuiccommon.DefaultConnectionReceiveWindow / 10,
		MaxConnectionReceiveWindow:     tuiccommon.DefaultConnectionReceiveWindow,
		MaxIncomingStreams:             streams,
		MaxIncomingUniStreams:          streams,
		KeepAlivePeriod:                10 * time.Second,
		MaxDatagramFrameSize:           1400,
		EnableDatagrams:                true,
	}
	tc := &tls.Config{ServerName: p.sni, NextProtos: p.alpn, MinVersion: tls.VersionTLS13}
	e := &tuicLineEngine{conns: map[*quic.Conn]net.PacketConn{}}
	dial := func(ctx context.Context) (*quic.Conn, error) {
		addr, err := resolveUDP(ctx, p.host, p.port)
		if err != nil {
			return nil, err
		}
		network := "udp4"
		if addr.Addr().Is6() {
			network = "udp6"
		}
		pc, err := net.ListenUDP(network, nil)
		if err != nil {
			return nil, err
		}
		var conn *quic.Conn
		if p.reduceRTT {
			conn, err = quic.DialEarly(ctx, pc, net.UDPAddrFromAddrPort(addr), tc, qc)
		} else {
			conn, err = quic.Dial(ctx, pc, net.UDPAddrFromAddrPort(addr), tc, qc)
		}
		if err != nil {
			pc.Close()
			return nil, err
		}
		tuiccommon.SetCongestionController(conn, p.congestion, 32, "")
		if !e.track(conn, pc) {
			conn.CloseWithError(0, "")
			pc.Close()
			return nil, fmt.Errorf("线路已关闭")
		}
		go func() {
			<-conn.Context().Done()
			pc.Close()
			e.untrack(conn)
		}()
		return conn, nil
	}
	relay := tuic.NATIVE
	if p.udpRelay == "quic" {
		relay = tuic.QUIC
	}
	maxPacket := 1400 - tuic.PacketOverHeadV5
	if maxPacket > tuic.MaxFragSizeV5 {
		maxPacket = tuic.MaxFragSizeV5
	}
	e.client = tuic.NewPoolClientV5(&tuic.ClientOptionV5{
		Uuid:                  p.id,
		Password:              p.password,
		UdpRelayMode:          relay,
		MaxUdpRelayPacketSize: maxPacket,
		// Slightly under the server's limit to avoid "too many open streams".
		MaxOpenStreams: maxOpenStreams - int64(math.Ceil(maxOpenStreams/10.0)),
	}, dial)
	return e, p.server(), nil
}

func resolveUDP(ctx context.Context, host string, port int) (netip.AddrPort, error) {
	if ip, err := netip.ParseAddr(host); err == nil {
		return netip.AddrPortFrom(ip.Unmap(), uint16(port)), nil
	}
	ips, err := net.DefaultResolver.LookupNetIP(ctx, "ip", host)
	if err != nil || len(ips) == 0 {
		return netip.AddrPort{}, fmt.Errorf("找不到服务器 %s", host)
	}
	// Prefer IPv4: many networks still have no working IPv6.
	for _, ip := range ips {
		if ip.Unmap().Is4() {
			return netip.AddrPortFrom(ip.Unmap(), uint16(port)), nil
		}
	}
	return netip.AddrPortFrom(ips[0], uint16(port)), nil
}

func (e *tuicLineEngine) track(c *quic.Conn, pc net.PacketConn) bool {
	e.mu.Lock()
	defer e.mu.Unlock()
	if e.closed {
		return false
	}
	e.conns[c] = pc
	return true
}

func (e *tuicLineEngine) untrack(c *quic.Conn) {
	e.mu.Lock()
	delete(e.conns, c)
	e.mu.Unlock()
}

func (e *tuicLineEngine) Dial(ctx context.Context, host string, port int) (net.Conn, error) {
	md := &C.Metadata{NetWork: C.TCP, DstPort: uint16(port)}
	if ip, err := netip.ParseAddr(host); err == nil {
		md.DstIP = ip.Unmap()
	} else {
		md.Host = host
	}
	return e.client.DialContext(ctx, md)
}

// Close ends every QUIC connection of this line (the pool has no Close itself).
func (e *tuicLineEngine) Close() error {
	e.mu.Lock()
	e.closed = true
	conns := e.conns
	e.conns = map[*quic.Conn]net.PacketConn{}
	e.mu.Unlock()
	for c, pc := range conns {
		c.CloseWithError(0, "")
		pc.Close()
	}
	return nil
}
