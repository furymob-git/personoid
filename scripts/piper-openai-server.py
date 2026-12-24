#!/usr/bin/env python3
"""Minimal OpenAI-compatible text-to-speech server backed by Piper.

Used by the voice latency benchmark and local voice demos. It keeps the Piper
voice loaded in memory and exposes:

    GET  /health
    POST /v1/audio/speech   (JSON {"input": "...", "voice": "...", "speed": 1.0})
    POST /audio/speech

Responses are mono 16-bit PCM WAV, the format `personoid-voice` expects.
Requires the `piper-tts` Python package and an ONNX voice (for example
en_US-amy-medium.onnx plus its .json config).

Example:
    python scripts/piper-openai-server.py \
        --model /path/to/en_US-amy-medium.onnx --port 8082
"""

from __future__ import annotations

import argparse
import io
import json
import threading
import wave
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from piper import PiperVoice, SynthesisConfig


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", required=True, help="path to the Piper .onnx voice")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8082)
    return parser.parse_args()


def main() -> None:
    args = parse_args()
    voice = PiperVoice.load(args.model)
    # Warm up ONNX Runtime so the first HTTP request does not pay lazy init.
    with wave.open(io.BytesIO(), "wb") as warmup:
        voice.synthesize_wav("warm up", warmup, SynthesisConfig(length_scale=1.0))
    lock = threading.Lock()

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, fmt: str, *values: object) -> None:
            return

        def send_body(self, status: int, body: bytes, content_type: str = "application/json") -> None:
            self.send_response(status)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self) -> None:  # noqa: N802 - http.server API
            if self.path in ("/health", "/v1/models"):
                self.send_body(200, json.dumps({"ok": True}).encode())
            else:
                self.send_body(404, b'{"error":"not found"}')

        def do_POST(self) -> None:  # noqa: N802 - http.server API
            if self.path not in ("/v1/audio/speech", "/audio/speech"):
                self.send_body(404, b'{"error":"not found"}')
                return
            length = int(self.headers.get("Content-Length", "0"))
            try:
                payload = json.loads(self.rfile.read(length) or b"{}")
                text = str(payload.get("input", "")).strip()
                if not text:
                    self.send_body(400, b'{"error":"empty input"}')
                    return
                speed = float(payload.get("speed") or 1.0)
                length_scale = 1.0 / speed if speed > 0 else 1.0
                output = io.BytesIO()
                with lock:
                    with wave.open(output, "wb") as wav:
                        voice.synthesize_wav(
                            text, wav, SynthesisConfig(length_scale=length_scale)
                        )
                self.send_body(200, output.getvalue(), "audio/wav")
            except Exception as error:  # noqa: BLE001 - report all failures as HTTP 500
                self.send_body(500, json.dumps({"error": str(error)}).encode())

    server = ThreadingHTTPServer((args.host, args.port), Handler)
    print(f"piper OpenAI-compatible TTS listening on http://{args.host}:{args.port}", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
