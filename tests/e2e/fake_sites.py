#!/usr/bin/env python3
"""Two servers on 127.0.0.1: one that answers every web request with 200,
encrypted or not (HTTP_PORT, HTTPS_PORT), and one that sends a byte back
(ECHO_PORT). Prints each request.

    fake_sites.py HTTP_PORT HTTPS_PORT ECHO_PORT CERTIFICATE KEY
"""

import http.server
import socketserver
import ssl
import sys
import threading


class Web(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.end_headers()
        self.wfile.write(b"hello")

    def log_message(self, _format, *args):
        kind = "https" if isinstance(self.connection, ssl.SSLSocket) else "http"
        print(kind, args[0], flush=True)


class EchoServer(socketserver.ThreadingTCPServer):
    allow_reuse_address = True


class Echo(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.sendall(self.request.recv(1))
        print("echo", flush=True)


http_port, https_port, echo_port = map(int, sys.argv[1:4])
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain(sys.argv[4], sys.argv[5])
plain = http.server.ThreadingHTTPServer(("127.0.0.1", http_port), Web)
secure = http.server.ThreadingHTTPServer(("127.0.0.1", https_port), Web)
secure.socket = context.wrap_socket(secure.socket, server_side=True, do_handshake_on_connect=False)
echo = EchoServer(("127.0.0.1", echo_port), Echo)
for server in (plain, secure):
    threading.Thread(target=server.serve_forever, daemon=True).start()
echo.serve_forever()
