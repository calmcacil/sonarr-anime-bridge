"""Replay frozen AniList responses through the native clients' HTTPS transport."""

import json
import os
import ssl
import subprocess
import threading
import time
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory


HOST = "graphql.anilist.co"
PAGE_SIZE = 50


def replay_tls(directory):
    def openssl(*args):
        subprocess.run(["openssl", *args], cwd=directory, check=True, timeout=10,
                       stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)

    key_flags = ("-config", os.devnull, "-new", "-newkey", "ec",
                 "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes")
    openssl("req", *key_flags, "-x509", "-days", "1", "-subj", "/CN=Native Replay CA",
            "-addext", "basicConstraints=critical,CA:TRUE,pathlen:0",
            "-addext", "keyUsage=critical,keyCertSign",
            "-addext", "subjectKeyIdentifier=hash", "-keyout", "ca.key", "-out", "ca.pem")
    openssl("req", *key_flags, "-subj", f"/CN={HOST}", "-keyout", "server.key", "-out", "server.csr")
    (directory / "server.ext").write_text(
        f"subjectAltName=DNS:{HOST}\n"
        "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\n"
        "extendedKeyUsage=serverAuth\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid\n"
    )
    openssl("x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
            "-set_serial", "1", "-days", "1", "-extfile", "server.ext", "-out", "server.pem")
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(directory / "server.pem", directory / "server.key")
    return tls


class ReplayServer(ThreadingHTTPServer):
    daemon_threads = False


class ReplayHandler(BaseHTTPRequestHandler):
    timeout = 5

    def log_message(self, *_):
        pass


@contextmanager
def origin(rows):
    """Yield AniList call records; start replay clients within this process-wide context."""
    calls = []

    class GraphQL(ReplayHandler):
        def do_POST(self):
            if self.path != "/":
                self.send_error(404)
                return
            try:
                size = int(self.headers["Content-Length"])
                if not 0 < size <= 65536:
                    raise ValueError("Invalid GraphQL request size")
                body = json.loads(self.rfile.read(size))
                variables = body["variables"]
                year, query = variables["y"], body["query"]
                pages = [variables[f"p{i}"] for i in range(4)]
                if (not isinstance(query, str) or type(year) is not int
                        or variables["perPage"] != PAGE_SIZE
                        or any(type(page) is not int or page < 1 for page in pages)):
                    raise ValueError("Invalid GraphQL page request")
            except (KeyError, TypeError, ValueError):
                self.send_error(400)
                return
            calls.append(dict(time=time.monotonic(), variables=variables, query=query,
                              agent=self.headers.get("User-Agent"), accept=self.headers.get("Accept"),
                              content_type=self.headers.get("Content-Type")))
            if year not in rows:
                self.send_error(404, "Year not in replay snapshot")
                return
            source = rows[year]
            data = {}
            for index, page in enumerate(pages):
                end = page * PAGE_SIZE
                data[f"page{index}"] = dict(pageInfo=dict(currentPage=page, hasNextPage=end < len(source)),
                                            media=source[end - PAGE_SIZE:end])
            payload = json.dumps(dict(data=data), separators=(",", ":")).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

    class Proxy(ReplayHandler):
        # Do not buffer across the transition from plaintext CONNECT to TLS.
        rbufsize = 0

        def do_CONNECT(self):
            if self.path != f"{HOST}:443":
                self.send_error(403)
                return
            self.send_response_only(200)
            self.end_headers()
            try:
                with tls.wrap_socket(self.connection, server_side=True) as sock:
                    GraphQL(sock, self.client_address, self.server)
            except (ConnectionError, TimeoutError, ssl.SSLError):
                pass
            self.close_connection = True

    with TemporaryDirectory(prefix="sab-replay-tls-") as temp:
        directory = Path(temp)
        tls = replay_tls(directory)
        with ReplayServer(("127.0.0.1", 0), Proxy) as server:
            proxy = f"http://127.0.0.1:{server.server_port}"
            env = dict(HTTPS_PROXY=proxy, HTTP_PROXY=proxy, ALL_PROXY=proxy,
                       https_proxy=proxy, http_proxy=proxy, all_proxy=proxy,
                       SSL_CERT_FILE=str(directory / "ca.pem"),
                       NO_PROXY="127.0.0.1,localhost,::1", no_proxy="127.0.0.1,localhost,::1")
            old = {key: os.environ.get(key) for key in env}
            thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": .05})
            thread.start()
            try:
                os.environ.update(env)
                yield calls
            finally:
                for key, value in old.items():
                    if value is None:
                        os.environ.pop(key, None)
                    else:
                        os.environ[key] = value
                server.shutdown()
                thread.join()
