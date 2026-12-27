"""Real loopback HTTPS fixture: no access to the user's Proxmox or VM."""
import http.server
import json
import pathlib
import ssl
import socket
import queue
import subprocess
import tempfile
import threading
import unittest
from unittest.mock import patch

import pve_lab as p


class FakePVE(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_): pass

    def do_GET(self):
        if self.headers.get("Authorization") != "PVEAPIToken=test@pve!api=fixture-secret":
            self.send_error(401)
            return
        if self.path == "/api2/json/version":
            data = {"version": "fixture-9"}
        elif self.path == "/api2/json/cluster/resources?type=vm":
            data = [
                {"type":"qemu", "vmid":"400", "node":"kib", "status":"stopped", "name":"vm400", "template":"0"},
                {"type":"qemu", "vmid":401, "node":"kib", "status":"stopped", "template":1},
                {"type":"qemu", "vmid":999, "node":"other", "status":"running"},
            ]
        else:
            self.send_error(404)
            return
        body = json.dumps({"data":data}).encode()
        self.send_response(200)
        self.send_header("Content-Type","application/json")
        self.send_header("Content-Length",str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class FakeRfbWebsocket:
    def __init__(self):
        self.incoming = queue.Queue()
        self.incoming.put(b"RFB 003.008\n")
        self.sent = []

    def recv(self):
        return self.incoming.get(timeout=5)

    def send_binary(self, data):
        self.sent.append(data)
        self.incoming.put(b"\x01\x02")

    def close(self, timeout=1):
        self.incoming.put(b"")


class BridgeTests(unittest.TestCase):
    def test_http_probe_does_not_reach_proxmox(self):
        ws = FakeRfbWebsocket()
        bridge = p.Bridge(ws)
        try:
            with socket.create_connection(("127.0.0.1",bridge.port), timeout=3) as probe:
                probe.sendall(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
                self.assertEqual(probe.recv(12), b"RFB 003.008\n")
            with socket.create_connection(("127.0.0.1",bridge.port), timeout=3) as client:
                self.assertEqual(client.recv(12), b"RFB 003.008\n")
                client.sendall(b"RFB 003.")
                client.sendall(b"008\n")
                self.assertEqual(client.recv(2), b"\x01\x02")
            self.assertEqual(ws.sent, [b"RFB 003.008\n"])
        finally:
            bridge.close()

    def test_dependency_diagnostic_does_not_echo_rest_of_log(self):
        output = "Can't locate Time/Moment.pm in @INC (secret-value)"
        message = p.dependency_diagnostic(output)
        self.assertIn("Time::Moment",message)
        self.assertNotIn("secret-value",message)


class ConnectionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        path = pathlib.Path(cls.tmp.name)
        cert = path / "cert.pem"
        key = path / "key.pem"
        subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
                        "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
                        "-keyout", str(key), "-out", str(cert)], check=True,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        cls.cert = cert.read_text()
        cls.server = http.server.ThreadingHTTPServer(("127.0.0.1",0), FakePVE)
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(cert,key)
        cls.server.socket=ctx.wrap_socket(cls.server.socket, server_side=True)
        cls.thread=threading.Thread(target=cls.server.serve_forever,daemon=True)
        cls.thread.start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()
        cls.thread.join()
        cls.tmp.cleanup()

    def connect(self, mode, **kwargs):
        config = {"url":"https://localhost:"+str(self.server.server_port),
                  "token":"test@pve!api=fixture-secret",
                  "vmids":[400,401], "tls_mode":mode, **kwargs}
        with patch("pve_lab.config",return_value=config):
            return p.main({"action":"inventory"})

    def test_default_tls_rejects_untrusted(self):
        with self.assertRaises(p.LabError) as e:
            self.connect("system")
        self.assertNotIn("fixture-secret",str(e.exception))

    def test_custom_ca_and_allowlist(self):
        result=self.connect("custom", ca_pem=self.cert)
        self.assertTrue(result["connected"])
        self.assertTrue(result["tlsVerified"])
        self.assertEqual(result["version"],"fixture-9")
        self.assertEqual([v["vmid"] for v in result["vms"]],[400])
        self.assertEqual(result["missingVmids"],[401])
        self.assertIn("VM.Audit",result["diagnostic"])
        self.assertNotIn("fixture-secret",json.dumps(result))

    def test_explicit_insecure_mode(self):
        self.assertFalse(self.connect("insecure")["tlsVerified"])

    def test_invalid_ca_and_bad_token(self):
        with self.assertRaises(p.LabError) as e:
            self.connect("custom",ca_pem="invalid")
        self.assertNotIn("fixture-secret",str(e.exception))
        with self.assertRaises(p.LabError) as e:
            self.connect("custom",ca_pem=self.cert,token="bad-token")
        self.assertIn("401",str(e.exception))
        self.assertNotIn("bad-token",str(e.exception))


if __name__=="__main__":
    import sys
    if sys.argv[1:]==["--serve"]:
        ConnectionTests.setUpClass()
        try:
            print(json.dumps({"url":"https://localhost:"+str(ConnectionTests.server.server_port),
                              "ca":ConnectionTests.cert}),flush=True)
            sys.stdin.read()
        finally:
            ConnectionTests.tearDownClass()
    else:
        unittest.main()
