#!/usr/bin/env python3
"""Tiny QMP client: qmp.py <qmp.sock> <command> [json-args]"""
import json
import socket
import sys


def main():
    sock_path, cmd = sys.argv[1], sys.argv[2]
    args = json.loads(sys.argv[3]) if len(sys.argv) > 3 else {}
    s = socket.socket(socket.AF_UNIX)
    s.connect(sock_path)
    f = s.makefile("rw")
    json.loads(f.readline())  # greeting
    f.write(json.dumps({"execute": "qmp_capabilities"}) + "\n"); f.flush()
    json.loads(f.readline())
    msg = {"execute": cmd}
    if args:
        msg["arguments"] = args
    f.write(json.dumps(msg) + "\n"); f.flush()
    while True:
        reply = json.loads(f.readline())
        if "event" in reply:
            continue
        print(json.dumps(reply, indent=1))
        break


if __name__ == "__main__":
    main()
