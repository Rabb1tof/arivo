#!/usr/bin/python3
"""Fixture deployed by Arivo under a non-privileged application account."""

import base64
import hashlib
import json
import os
import socket
import socketserver
import ssl
import subprocess
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


class Site(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path == "/ws" and self.headers.get("Upgrade", "").lower() == "websocket":
            challenge = self.headers["Sec-WebSocket-Key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
            accept = base64.b64encode(hashlib.sha1(challenge.encode()).digest()).decode()
            self.send_response(101)
            self.send_header("Upgrade", "websocket")
            self.send_header("Connection", "Upgrade")
            self.send_header("Sec-WebSocket-Accept", accept)
            self.end_headers()
            frame = self.rfile.read(10)
            if frame[:2] == b"\x81\x84" and len(frame) == 10:
                text = bytes(x ^ y for x, y in zip(frame[2:6], frame[6:], strict=True))
                self.wfile.write(b"\x81\x04" + text)
            self.close_connection = True
            return
        self.send_response(200)
        if self.path == "/stream":
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(b"data: start\n\n")
            time.sleep(1.5)
            self.wfile.write(f"data: {time.monotonic_ns()}\n\n".encode())
            return
        if self.path == "/load":
            data = b"x" * 8192
        else:
            data = json.dumps({
                "uri": self.path,
                "cookies": self.headers.get_all("Cookie", []),
                "version": os.environ["LABEL"],
            }).encode()
            self.send_header("Set-Cookie", "theme=dark; Path=/")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    do_HEAD = do_GET


class Echo(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.settimeout(8)
        try:
            with self.server.tls.wrap_socket(self.request, server_side=True) as conn:
                conn.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                conn.sendall(f"{conn.sni} {self.client_address[0]}\n".encode())
                while data := conn.recv(65536):
                    conn.sendall(data)
        except OSError:
            # Route health probes can close before or during a handshake.
            pass


def echo(address):
    state = Path(os.environ["STATE_DIRECTORY"])
    cert, key = state / "echo.crt", state / "echo.key"
    if not cert.exists():
        subprocess.run([
            "/usr/bin/openssl", "req", "-x509", "-nodes", "-days", "1",
            "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
            "-subj", "/CN=tcp.proxy.test", "-addext", "subjectAltName=DNS:tcp.proxy.test",
            "-keyout", key, "-out", cert,
        ], check=True)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(cert, key)
    tls.set_servername_callback(lambda sock, name, ctx: setattr(sock, "sni", name))
    socketserver.ThreadingTCPServer.allow_reuse_address = True
    with socketserver.ThreadingTCPServer(address, Echo) as server:
        server.tls = tls
        server.serve_forever()


if __name__ == "__main__":
    print("INFO proxy fixture online", flush=True)
    endpoint = ("127.0.0.1", int(os.environ["PORT"]))
    if os.environ.get("LABEL") == "echo":
        echo(endpoint)
    else:
        ThreadingHTTPServer(endpoint, Site).serve_forever()
