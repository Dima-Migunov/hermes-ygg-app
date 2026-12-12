// Package yggstackmobile embeds a Yggdrasil node (via the upstream
// yggstack netstack, pinned to the same 1.0.7 release as the desktop
// sidecar) behind a small gomobile-friendly API: start a node with a
// hex private key, peers, optional listen URIs, and optional local /
// remote TCP port mappings, then stop it. The Android app binds this
// package with gomobile into an AAR; the loopback listener it opens is
// indistinguishable from the desktop sidecar's for the Rust backend.
package yggstackmobile

import (
	"crypto/ed25519"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"net"
	"strings"
	"sync"

	"github.com/gologme/log"

	"github.com/yggdrasil-network/yggdrasil-go/src/address"
	"github.com/yggdrasil-network/yggdrasil-go/src/config"
	"github.com/yggdrasil-network/yggdrasil-go/src/core"

	"github.com/yggdrasil-network/yggstack/src/netstack"
	"github.com/yggdrasil-network/yggstack/src/types"
)

// GenerateKeyHex returns a fresh 128-character hex private key in the
// same seed||public form the desktop client stores in ygg.key.
func GenerateKeyHex() (string, error) {
	seed := make([]byte, ed25519.SeedSize)
	if _, err := rand.Read(seed); err != nil {
		return "", err
	}
	priv := ed25519.NewKeyFromSeed(seed)
	return hex.EncodeToString(priv), nil
}

func parseKey(privateKeyHex string) (ed25519.PrivateKey, error) {
	raw, err := hex.DecodeString(strings.TrimSpace(privateKeyHex))
	if err != nil {
		return nil, fmt.Errorf("private key is not hex: %w", err)
	}
	if len(raw) != ed25519.PrivateKeySize {
		return nil, errors.New("private key must be 64 bytes (128 hex chars)")
	}
	priv := ed25519.PrivateKey(raw)
	derived := ed25519.NewKeyFromSeed(priv.Seed())
	if !priv.Equal(derived) {
		return nil, errors.New("private key does not match its public key")
	}
	return priv, nil
}

// AddressHex derives the Yggdrasil IPv6 address for a hex private key.
func AddressHex(privateKeyHex string) (string, error) {
	priv, err := parseKey(privateKeyHex)
	if err != nil {
		return "", err
	}
	pub := priv.Public().(ed25519.PublicKey)
	addr := address.AddrForKey(pub)
	return net.IP(addr[:]).String(), nil
}

func splitURIs(text string) []string {
	var out []string
	for _, line := range strings.Split(text, "\n") {
		if uri := strings.TrimSpace(line); uri != "" {
			out = append(out, uri)
		}
	}
	return out
}

type runningNode struct {
	core   *core.Core
	stack  *netstack.YggdrasilNetstack
	local  net.Listener
	remote net.Listener
}

// Node is one embeddable Yggdrasil node. A Node can be restarted with
// Start; Stop releases every listener and the core.
type Node struct {
	mu      sync.Mutex
	current *runningNode
}

// NewNode creates a stopped node handle.
func NewNode() *Node {
	return &Node{}
}

func (n *Node) stopLocked() {
	if n.current == nil {
		return
	}
	cur := n.current
	n.current = nil
	if cur.local != nil {
		cur.local.Close()
	}
	if cur.remote != nil {
		cur.remote.Close()
	}
	// Upstream 1.0.7 netstack exposes no Close; core.Stop tears down
	// the packet connection its goroutines are bound to.
	cur.core.Stop()
}

// Stop shuts the node down. It is safe to call on a stopped node.
func (n *Node) Stop() error {
	n.mu.Lock()
	defer n.mu.Unlock()
	n.stopLocked()
	return nil
}

// Start (re)starts the node with the given hex private key. peers and
// listen are newline-separated URIs. localTCP is a single upstream
// yggstack mapping ("127.0.0.1:4242:[200:...]:4242") or empty for no
// loopback listener; remoteTCP is a single remote mapping
// ("18080:127.0.0.1:8080") or empty. It returns the bound loopback
// port (0 when no local mapping was requested).
func (n *Node) Start(privateKeyHex, peers, listen, localTCP, remoteTCP string) (int32, error) {
	priv, err := parseKey(privateKeyHex)
	if err != nil {
		return 0, err
	}
	var locals types.TCPLocalMappings
	if strings.TrimSpace(localTCP) != "" {
		if err := locals.Set(localTCP); err != nil {
			return 0, fmt.Errorf("local-tcp mapping: %w", err)
		}
		if len(locals) != 1 {
			return 0, errors.New("expected exactly one local-tcp mapping")
		}
	}
	var remotes types.TCPRemoteMappings
	if strings.TrimSpace(remoteTCP) != "" {
		if err := remotes.Set(remoteTCP); err != nil {
			return 0, fmt.Errorf("remote-tcp mapping: %w", err)
		}
		if len(remotes) != 1 {
			return 0, errors.New("expected exactly one remote-tcp mapping")
		}
	}

	cfg := config.GenerateConfig()
	cfg.PrivateKey = config.KeyBytes(priv)
	if err := cfg.GenerateSelfSignedCertificate(); err != nil {
		return 0, err
	}
	cfg.AdminListen = "none"
	cfg.MulticastInterfaces = nil

	logger := log.New(io.Discard, "", log.Flags())
	logger.EnableLevel("error")

	options := []core.SetupOption{}
	for _, uri := range splitURIs(listen) {
		options = append(options, core.ListenAddress(uri))
	}
	for _, uri := range splitURIs(peers) {
		options = append(options, core.Peer{URI: uri})
	}
	nodeCore, err := core.New(cfg.Certificate, logger, options...)
	if err != nil {
		return 0, err
	}
	stack, err := netstack.CreateYggdrasilNetstack(nodeCore)
	if err != nil {
		nodeCore.Stop()
		return 0, err
	}

	cur := &runningNode{core: nodeCore, stack: stack}
	var boundPort int32

	if len(locals) == 1 {
		mapping := locals[0]
		listener, err := net.ListenTCP("tcp", mapping.Listen)
		if err != nil {
			nodeCore.Stop()
			return 0, err
		}
		cur.local = listener
		boundPort = int32(listener.Addr().(*net.TCPAddr).Port)
		go func() {
			for {
				client, err := listener.Accept()
				if err != nil {
					return
				}
				remote, err := stack.DialTCP(mapping.Mapped)
				if err != nil {
					client.Close()
					continue
				}
				go types.ProxyTCP(nodeCore.MTU(), client, remote)
			}
		}()
	}

	if len(remotes) == 1 {
		mapping := remotes[0]
		listener, err := stack.ListenTCP(mapping.Listen)
		if err != nil {
			if cur.local != nil {
				cur.local.Close()
			}
			nodeCore.Stop()
			return 0, err
		}
		cur.remote = listener
		go func() {
			for {
				client, err := listener.Accept()
				if err != nil {
					return
				}
				remote, err := net.DialTCP("tcp", nil, mapping.Mapped)
				if err != nil {
					client.Close()
					continue
				}
				go types.ProxyTCP(nodeCore.MTU(), client, remote)
			}
		}()
	}

	n.mu.Lock()
	n.stopLocked()
	n.current = cur
	n.mu.Unlock()
	return boundPort, nil
}
