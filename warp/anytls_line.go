package main

// AnyTLS lines (anytls://). The session layer (multiplexing and the padding
// scheme) is mihomo's transport/anytls (GPL-3.0, github.com/MetaCubeX/mihomo);
// the TLS connection under it is uTLS with Chrome's fingerprint, the same
// library Xray uses, so no second TLS stack is linked in. Only TCP is relayed,
// like every other line here.
//
// Link: anytls://<password>@<host>:<port>?sni=<name>&fp=<fingerprint>#name
// The certificate is always checked; links that skip the check are refused
// like for the other protocols.

import (
	"context"
	"crypto/sha256"
	"encoding/binary"
	"fmt"
	"net"
	"net/url"
	"strconv"
	"strings"
	"sync/atomic"
	"time"

	"github.com/metacubex/mihomo/transport/anytls/padding"
	"github.com/metacubex/mihomo/transport/anytls/session"
	M "github.com/metacubex/sing/common/metadata"
	utls "github.com/refraction-networking/utls"
)

type anytlsProfile struct {
	password, host, sni string
	port                int
	fingerprint         utls.ClientHelloID
}

func isAnyTLSLink(link string) bool {
	return strings.HasPrefix(strings.ToLower(strings.TrimSpace(link)), "anytls://")
}

func (p *anytlsProfile) server() string { return net.JoinHostPort(p.host, strconv.Itoa(p.port)) }

func parseAnyTLS(link string) (*anytlsProfile, error) {
	u, err := url.Parse(strings.TrimSpace(link))
	if err != nil || u.Hostname() == "" {
		return nil, fmt.Errorf("AnyTLS 链接格式不正确")
	}
	port, err := strconv.Atoi(u.Port())
	if err != nil || port < 1 || port > 65535 {
		return nil, fmt.Errorf("服务器端口不正确")
	}
	if u.User == nil {
		return nil, fmt.Errorf("AnyTLS 链接缺少密码")
	}
	// The password is the user part; some exporters write user:password.
	password := u.User.Username()
	if pass, ok := u.User.Password(); ok && pass != "" {
		password = pass
	}
	if password == "" {
		return nil, fmt.Errorf("AnyTLS 链接缺少密码")
	}
	q, err := url.ParseQuery(u.RawQuery)
	if err != nil {
		return nil, fmt.Errorf("线路参数格式不正确")
	}
	p := &anytlsProfile{password: password, host: u.Hostname(), port: port, fingerprint: utls.HelloChrome_Auto}
	for k, v := range q {
		if len(v) != 1 {
			return nil, fmt.Errorf("线路参数 %s 重复填写", k)
		}
		val := strings.TrimSpace(v[0])
		switch strings.ToLower(k) {
		case "sni", "peer", "servername":
			p.sni = val
		case "fp", "client-fingerprint":
			fp, err := helloByName(val)
			if err != nil {
				return nil, err
			}
			p.fingerprint = fp
		case "insecure", "allowinsecure", "allow_insecure", "skip-cert-verify":
			if val == "1" || strings.EqualFold(val, "true") {
				return nil, fmt.Errorf("不支持跳过证书验证的线路")
			}
		case "security":
			// AnyTLS always runs over TLS with a checked certificate; some exporters write
			// security=none for it anyway. Anything else (reality, ...) is a different setup.
			if val != "" && !strings.EqualFold(val, "tls") && !strings.EqualFold(val, "none") {
				return nil, fmt.Errorf("AnyTLS 只能使用 TLS")
			}
		case "type":
			if val != "" && !strings.EqualFold(val, "tcp") {
				return nil, fmt.Errorf("AnyTLS 只支持 TCP 传输")
			}
		case "alpn", "udp", "packetencoding", "username":
			// ALPN comes from the fingerprint; UDP (and its packet encoding) is not relayed
			// here; AnyTLS has no user name, only the password.
		default:
			if isLabelParam(k) {
				continue
			}
			return nil, fmt.Errorf("暂不支持线路参数 %s", k)
		}
	}
	if p.sni == "" {
		p.sni = p.host
	}
	return p, nil
}

func helloByName(name string) (utls.ClientHelloID, error) {
	switch strings.ToLower(name) {
	case "", "chrome", "random", "randomized":
		return utls.HelloChrome_Auto, nil
	case "firefox":
		return utls.HelloFirefox_Auto, nil
	case "safari":
		return utls.HelloSafari_Auto, nil
	case "ios":
		return utls.HelloIOS_Auto, nil
	case "edge":
		return utls.HelloEdge_Auto, nil
	case "android":
		return utls.HelloAndroid_11_OkHttp, nil
	}
	return utls.ClientHelloID{}, fmt.Errorf("不支持 TLS 指纹 %s", name)
}

type anytlsLineEngine struct {
	client *session.Client
	cancel context.CancelFunc
}

func startAnyTLS(link string) (lineEngine, string, error) {
	p, err := parseAnyTLS(link)
	if err != nil {
		return nil, "", err
	}
	sum := sha256.Sum256([]byte(p.password))
	var pad atomic.Pointer[padding.PaddingFactory]
	padding.UpdatePaddingScheme(padding.DefaultPaddingScheme, &pad)

	dialOut := func(ctx context.Context) (net.Conn, error) {
		var d net.Dialer
		raw, err := d.DialContext(ctx, "tcp", p.server())
		if err != nil {
			return nil, err
		}
		tc := utls.UClient(raw, &utls.Config{ServerName: p.sni}, p.fingerprint)
		if err := tc.HandshakeContext(ctx); err != nil {
			raw.Close()
			return nil, err
		}
		// Authentication: sha256(password), then a padding length and that many zero bytes.
		var padLen int
		if sizes := pad.Load().GenerateRecordPayloadSizes(0); len(sizes) > 0 {
			padLen = sizes[0]
		}
		auth := make([]byte, len(sum)+2+padLen)
		copy(auth, sum[:])
		binary.BigEndian.PutUint16(auth[len(sum):], uint16(padLen))
		if _, err := tc.Write(auth); err != nil {
			tc.Close()
			return nil, err
		}
		return tc, nil
	}
	ctx, cancel := context.WithCancel(context.Background())
	c := session.NewClient(ctx, dialOut, &pad, "", 30*time.Second, 30*time.Second, 0, false)
	return &anytlsLineEngine{client: c, cancel: cancel}, p.server(), nil
}

func (e *anytlsLineEngine) Dial(ctx context.Context, host string, port int) (net.Conn, error) {
	conn, err := e.client.CreateStream(ctx)
	if err != nil {
		return nil, err
	}
	if err := M.SocksaddrSerializer.WriteAddrPort(conn, M.ParseSocksaddrHostPort(host, uint16(port))); err != nil {
		conn.Close()
		return nil, err
	}
	return conn, nil
}

func (e *anytlsLineEngine) Close() error {
	e.cancel()
	return e.client.Close()
}
