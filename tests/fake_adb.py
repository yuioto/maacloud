#!/usr/bin/env python3
"""ADB test double. Only handles a local fixture and never invokes a device."""

import gzip
import os
import struct
import sys
import zlib
from pathlib import Path


def screencap(png):
    w, h = 1280, 720
    row = bytes((87, 120, 50, 255)) * w
    if not png:
        return gzip.compress(struct.pack("<IIII", w, h, 1, 0) + row * h, 1)

    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress((b"\0" + row) * h))
        + chunk(b"IEND", b"")
    )


def main():
    cmd = " ".join(sys.argv[1:])
    with Path(__file__).with_name("commands").open("a") as log:
        print(cmd, file=log)
    if cmd == "devices":
        print("List of devices attached\nfixture\tdevice\n")
        return
    if not cmd.startswith("-s fixture "):
        sys.exit(1)
    if "get-state" in cmd:
        print("device")
    elif cmd == "-s fixture shell getprop sys.boot_completed":
        print("0" if Path(__file__).with_name("booting").exists() else "1")
    elif "shell cat" in cmd:
        while data := os.read(0, 1024):
            os.write(1, data)
    elif "android_id" in cmd:
        print("12345678abcdef01")
    elif "ro.build.version.release" in cmd:
        print("14")
    elif "wm size" in cmd:
        print("1280\n720" if "grep" in cmd else "Physical size: 1280x720")
    elif "screencap" in cmd and ("gzip" in cmd or "-p" in cmd):
        sys.stdout.buffer.write(screencap("-p" in cmd))
    elif "shell input " not in cmd:
        sys.exit(1)


if __name__ == "__main__":
    main()
