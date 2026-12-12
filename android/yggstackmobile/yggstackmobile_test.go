package yggstackmobile

import (
	"fmt"
	"io"
	"net"
	"strings"
	"testing"
	"time"
)

// startEchoServer echoes every byte back on a loopback listener and
// returns its port.
func startEchoServer(t *testing.T) int {
	t.Helper()
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { listener.Close() })
	go func() {
		for {
			conn, err := listener.Accept()
			if err != nil {
				return
			}
			go func(conn net.Conn) {
				defer conn.Close()
				_, _ = io.Copy(conn, conn)
			}(conn)
		}
	}()
	return listener.Addr().(*net.TCPAddr).Port
}

func freePort(t *testing.T) int {
	t.Helper()
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	port := listener.Addr().(*net.TCPAddr).Port
	listener.Close()
	return port
}

// Two nodes peer over loopback TCP. Node B exposes a remote mapping to
// the echo server; node A forwards a local loopback port to B. Writing
// to A's port and reading the echo back proves the node starts with a
// key and peers and accepts loopback TCP connections end to end.
func TestStartNodeAcceptsLoopbackConnection(t *testing.T) {
	keyB, err := GenerateKeyHex()
	if err != nil {
		t.Fatal(err)
	}
	addrB, err := AddressHex(keyB)
	if err != nil {
		t.Fatal(err)
	}
	echoPort := startEchoServer(t)
	peerPort := freePort(t)
	localPort := freePort(t)

	nodeB := NewNode()
	if _, err := nodeB.Start(keyB, "", fmt.Sprintf("tcp://127.0.0.1:%d", peerPort), "", fmt.Sprintf("18080:127.0.0.1:%d", echoPort)); err != nil {
		t.Fatal(err)
	}
	defer nodeB.Stop()

	keyA, err := GenerateKeyHex()
	if err != nil {
		t.Fatal(err)
	}
	if keyA == keyB {
		t.Fatal("generated keys must differ")
	}
	nodeA := NewNode()
	defer nodeA.Stop()
	peers := fmt.Sprintf("tcp://127.0.0.1:%d", peerPort)
	mapping := fmt.Sprintf("127.0.0.1:%d:[%s]:18080", localPort, addrB)
	bound, err := nodeA.Start(keyA, peers, "", mapping, "")
	if err != nil {
		t.Fatal(err)
	}
	if int(bound) != localPort {
		t.Fatalf("bound port = %d, want %d", bound, localPort)
	}

	deadline := time.Now().Add(30 * time.Second)
	for {
		conn, err := net.DialTimeout("tcp", fmt.Sprintf("127.0.0.1:%d", localPort), 2*time.Second)
		if err != nil {
			if time.Now().After(deadline) {
				t.Fatalf("loopback listener never accepted: %v", err)
			}
			time.Sleep(250 * time.Millisecond)
			continue
		}
		conn.SetDeadline(time.Now().Add(30 * time.Second))
		if _, err := conn.Write([]byte("ping")); err != nil {
			conn.Close()
			continue
		}
		buf := make([]byte, 4)
		if _, err := io.ReadFull(conn, buf); err != nil {
			conn.Close()
			if time.Now().After(deadline) {
				t.Fatalf("no echo through the Yggdrasil mapping: %v", err)
			}
			continue
		}
		if string(buf) != "ping" {
			t.Fatalf("echo = %q, want ping", buf)
		}
		conn.Close()
		return
	}
}

func TestStartNodeRejectsBadKeys(t *testing.T) {
	for _, key := range []string{
		"",
		"zz",
		strings.Repeat("00", 32),        // seed only, no public tail
		strings.Repeat("00", 63) + "ff", // corrupted public tail
		strings.Repeat("0", 127),        // short
	} {
		node := NewNode()
		if _, err := node.Start(key, "", "", "", ""); err == nil {
			t.Errorf("key %.8q…: expected error, got nil", key)
		}
		if err := node.Stop(); err != nil {
			t.Errorf("Stop after rejected start: %v", err)
		}
	}
}

func TestAddressHexMatchesKey(t *testing.T) {
	// Zero seed: the public key is the known test vector from the
	// desktop client, and its Yggdrasil address is pinned there too.
	const zeroKey = "0000000000000000000000000000000000000000000000000000000000000000" +
		"3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29"
	addr, err := AddressHex(zeroKey)
	if err != nil {
		t.Fatal(err)
	}
	if addr != "202:24ae:c219:8a4a:de94:eae2:b97e:ac87" {
		t.Fatalf("address = %s", addr)
	}
}
