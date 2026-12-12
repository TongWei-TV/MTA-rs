#!/usr/bin/env python3
"""假手机：TLS WebSocket 服务端，模拟 MTA 发送方 + ZIP 下载。

用法：python3 .run/fake_phone.py [port]
需要 cert.pem / key.pem（首次运行自动生成）。
"""

import base64
import hashlib
import io
import json
import os
import socket
import ssl
import struct
import sys
import threading
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
CERT = os.path.join(HERE, "cert.pem")
KEY = os.path.join(HERE, "key.pem")
PORT = int(sys.argv[1]) if len(sys.argv) > 1 else 9443
# 用例4：no_response 模式 —— sendRequest 后立刻发 type=3 no response status，
# 验证接收端 wss.rs 的 PeerTerminated 事件（而不是走下载）。
MODE_NO_RESPONSE = "no_response" in sys.argv
ZIP_NAME = "hello.txt"
ZIP_CONTENT = b"hello from fake phone\n"
FILES = [("hello.txt", b"hello from fake phone\n"),
         ("big.bin", b"B" * 5000),
         ("img.jpeg", b"J" * 1500)]

GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


def ensure_cert():
    if os.path.exists(CERT) and os.path.exists(KEY):
        return
    os.system(
        f'openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj "/CN=192.168.49.1" '
        f"-keyout {KEY} -out {CERT} 2>/dev/null"
    )


def make_zip() -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_STORED) as zf:
        for name, data in FILES:
            zf.writestr(f"0/{name}", data)
    return buf.getvalue()


def recv_exact(conn, n):
    buf = b""
    while len(buf) < n:
        chunk = conn.recv(n - len(buf))
        if not chunk:
            raise ConnectionError("closed")
        buf += chunk
    return buf


def read_frame(conn):
    h = recv_exact(conn, 2)
    fin = h[0] & 0x80
    op = h[0] & 0x0F
    masked = h[1] & 0x80
    ln = h[1] & 0x7F
    if ln == 126:
        ln = struct.unpack("!H", recv_exact(conn, 2))[0]
    elif ln == 127:
        ln = struct.unpack("!Q", recv_exact(conn, 8))[0]
    mask = recv_exact(conn, 4) if masked else b""
    data = recv_exact(conn, ln)
    if masked:
        data = bytes(b ^ mask[i % 4] for i, b in enumerate(data))
    return fin, op, data


def send_frame(conn, op, data: bytes):
    out = bytearray([0x80 | op])
    ln = len(data)
    if ln < 126:
        out.append(ln)
    elif ln <= 0xFFFF:
        out.append(126)
        out += struct.pack("!H", ln)
    else:
        out.append(127)
        out += struct.pack("!Q", ln)
    out += data
    conn.sendall(out)


def read_http(conn):
    buf = b""
    while b"\r\n\r\n" not in buf:
        buf += conn.recv(4096)
    head, rest = buf.split(b"\r\n\r\n", 1)
    return head.decode("latin1"), rest


def handle(conn):
    head, _ = read_http(conn)
    lines = head.split("\r\n")
    path = lines[0].split()[1]
    headers = {}
    for line in lines[1:]:
        k, _, v = line.partition(":")
        headers[k.strip().lower()] = v.strip()

    if path.startswith("/websocket"):
        key = headers.get("sec-websocket-key", "")
        accept = base64.b64encode(
            hashlib.sha1((key + GUID).encode()).digest()
        ).decode()
        conn.sendall(
            (
                "HTTP/1.1 101 Switching Protocols\r\n"
                "Upgrade: websocket\r\nConnection: Upgrade\r\n"
                f"Sec-WebSocket-Accept: {accept}\r\n\r\n"
            ).encode()
        )
        print("[fake] WS 已握手", flush=True)
        msg = 'action:1:versionNegotiation?' + json.dumps({"version": 1, "versions": [1]})
        send_frame(conn, 0x1, msg.encode())
        print("[fake] >>", msg, flush=True)
        _, _, ack = read_frame(conn)
        print("[fake] <<", ack.decode(errors="replace"), flush=True)

        msg = "action:2:sendRequest?" + json.dumps(
            {
                "taskId": "task123",
                "fileName": ZIP_NAME,
                "fileCount": 1,
                "totalSize": len(ZIP_CONTENT),
                "mimeType": "*/*",
                "file": [
                    {"name": n, "mimeType": "*/*", "size": len(d)} for n, d in FILES
                ],
            }
        )
        send_frame(conn, 0x1, msg.encode())
        print("[fake] >>", msg, flush=True)
        _, _, ack = read_frame(conn)
        print("[fake] <<", ack.decode(errors="replace"), flush=True)
        if MODE_NO_RESPONSE:
            # 用例4：模拟发送端确认超时，主动发 type=3 no response status。
            # 接收端 wss.rs 应解析为 PeerTerminated 事件，不报接收完成。
            status = (
                'action:99:status?'
                + json.dumps(
                    {
                        "id": "fake-no-response-1",
                        "taskId": "fake-no-response-1",
                        "type": 3,
                        "reason": "no response",
                    }
                )
            )
            send_frame(conn, 0x1, status.encode())
            print("[fake] >>", status, flush=True)
            # 接收端应回一个裸 ack；读一下确认链路通了
            try:
                _, _, ack2 = read_frame(conn)
                print("[fake] <<", ack2.decode(errors="replace"), flush=True)
            except Exception as e:
                print("[fake] 未收到 ack:", e, flush=True)
            send_frame(conn, 0x8, b"")
            return
        _, _, status = read_frame(conn)
        print("[fake] <<", status.decode(errors="replace"), flush=True)
        send_frame(conn, 0x8, b"")
        return

    if path.startswith("/download"):
        body = make_zip()
        conn.sendall(
            (
                "HTTP/1.1 200 OK\r\n"
                f"Content-Length: {len(body)}\r\n"
                "Content-Type: application/zip\r\n"
                "Connection: close\r\n\r\n"
            ).encode()
            + body
        )
        print(f"[fake] 已发送 zip {len(body)} 字节", flush=True)
        try:
            conn.shutdown(socket.SHUT_WR)
        except Exception:
            pass
        conn.close()
        return

    conn.sendall(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")


def serve():
    ensure_cert()
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(CERT, KEY)
    srv = socket.socket()
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", PORT))
    srv.listen(5)
    print(f"[fake] listening 127.0.0.1:{PORT}", flush=True)
    while True:
        raw, _ = srv.accept()
        print("[fake] accept", flush=True)
        try:
            conn = ctx.wrap_socket(raw, server_side=True)
        except Exception as e:
            print("[fake] TLS 失败:", e, flush=True)
            raw.close()
            continue
        threading.Thread(target=handle, args=(conn,), daemon=True).start()


if __name__ == "__main__":
    serve()
