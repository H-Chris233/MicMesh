"""Fetch three local excerpts for non-commercial acoustic research only.

Source: Yu et al., M2MeT, ICASSP 2022, AliMeeting test, OpenSLR 119.
Mirror metadata declares CC BY-NC 4.0. No audio or annotations are redistributed.
The loader only accepts partial responses from the pinned dataset revision.
"""
import hashlib
import pathlib
import struct
import sys
import time
import urllib.request
import wave

BASE = "https://huggingface.co/datasets/ggfox00000/dia-alimeeting-test/resolve/cef2837c4a1a0762074522c1bbbbb90eb4d1acf5/"
ROOMS = ["R8002_M8002_MS802", "R8004_M8005_MS803", "R8008_M8014_MS807"]
START, SECONDS, HZ, MICS = 30, 60, 16000, 8
OUT = pathlib.Path(__file__).resolve().parents[2] / "target" / "meetings"


def fetch(path, first, count):
    for attempt in range(3):
        try:
            request = urllib.request.Request(BASE + path)
            request.add_header("Range", f"bytes={first}-{first+count-1}")
            with urllib.request.urlopen(request, timeout=35) as response:
                span = response.headers.get("Content-Range", "")
                if response.status != 206 or not span.startswith(f"bytes {first}-"):
                    raise ValueError("Partial download unavailable")
                return response.read(count)
        except (OSError, ValueError):
            if attempt == 2:
                raise
            time.sleep(1 + attempt)


def extract(recording):
    name = f"audio/far/{recording}.wav"
    header = fetch(name, 0, 512)
    fmt = struct.unpack_from("<HHI", header, 20)
    if (header[:4] != b"RIFF" or header[8:16] != b"WAVEfmt " or
            fmt != (0xFFFE, MICS, HZ) or struct.unpack_from("<H", header, 34)[0] != 16 or
            struct.unpack_from("<H", header, 44)[0] != 1):
        raise ValueError("Expected 8-channel, signed 16-bit PCM")
    offset = header.index(b"data") + 8
    rate = HZ * MICS * 2
    raw = fetch(name, offset + START * rate, SECONDS * rate)
    if len(raw) != SECONDS * rate:
        raise ValueError("Short range")
    annotations = fetch(f"rttm/far/{recording}.rttm", 0, 1024 * 1024).decode()
    # Store only the number of active speakers per 10 ms tick.
    active = [0] * (SECONDS * 100)
    for row in annotations.splitlines():
        fields = row.split()
        if fields[0] != "SPEAKER" or fields[1] != recording:
            raise ValueError("Mismatched RTTM")
        begin = round((float(fields[3]) - START) * 100)
        end = begin + round(float(fields[4]) * 100)
        for tick in range(max(begin, 0), min(end, len(active))):
            active[tick] += 1
    if not any(active):
        raise ValueError("Missing speech annotation")
    with wave.open(str(OUT / (recording + ".wav")), "wb") as wav:
        wav.setparams((MICS, 2, HZ, 0, "NONE", "not compressed"))
        wav.writeframes(raw)
    (OUT / (recording + ".counts")).write_bytes(bytes(active))
    print(recording, "PCM SHA256", hashlib.sha256(raw).hexdigest(), flush=True)


if __name__ == "__main__":
    if sys.argv[1:] != ["--download"]:
        raise SystemExit("See the dataset terms in tools/quality/README.md, then pass --download")
    OUT.mkdir(exist_ok=True, parents=True)
    for room in ROOMS:
        extract(room)
