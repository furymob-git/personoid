# Voice

Real-time speech is optional and lives in `personoid-voice`. The runtime owns
the timing-critical, deterministic parts — voice activity detection (VAD),
endpointing, barge-in detection, sentence chunking and latency measurement —
and talks to speech models through OpenAI-compatible HTTP endpoints (or
deterministic mocks). No ML runtime is embedded in this repository.

```
16 kHz mono PCM frames
        │
        ▼
UtteranceRecorder (adaptive RMS VAD, 300 ms pre-roll)
        │  endpointed utterance
        ▼
Transcriber ── POST /audio/transcriptions (WAV multipart)
        │  transcript
        ▼
Human turn (memory + mood + LLM, as in text)
        │  reply
        ▼
split_sentences ──► Synthesizer per sentence ──► AudioChunk stream
                     POST /audio/speech (WAV)        │
                                                     ▼
                                        caller plays chunks

while playing: microphone frames ──► BargeIn detector ──► SpeechStart
                                                     ──► stop playback, listen
```

## Pipeline pieces

- **`audio`** — `Pcm` (mono `f32`), PCM16 conversion, a small WAV
  encoder/decoder and a streaming linear resampler (`LinearResampler`,
  `resample`) for 44.1/48 kHz microphones to 16 kHz. Input is 16 kHz mono.
- **`vad`** — `EnergyVad`: adaptive noise-floor RMS detector with configurable
  speech threshold, start delay, minimum speech duration and trailing silence.
  Behind the `Vad` trait, so an ONNX Silero VAD can replace it without touching
  the pipeline.
- **`pipeline::UtteranceRecorder`** — streaming input: feed arbitrary-sized
  chunks with `push_samples` (or fixed frames with `push_frame`); it returns
  endpointed utterances including pre-roll so the first syllable is not cut.
- **`stt`** — `Transcriber` trait, `MockTranscriber` (scripted/fallback) and
  `OpenAiTranscriber` (`POST {base}/audio/transcriptions`, multipart WAV).
- **`tts`** — `Synthesizer` trait, `MockSynthesizer` and `OpenAiSynthesizer`
  (`POST {base}/audio/speech`, WAV response). `VoicePipeline::respond`
  synthesizes sentence by sentence and records the time to the first chunk;
  callers that want to start playback sooner can iterate `split_sentences` and
  call `synthesize_sentence` themselves.
- **`pipeline::BargeIn`** — feed microphone frames while the human is
  speaking; it fires once on `VadEvent::SpeechStart` so the caller can cancel
  playback and return to listening.
- **`pipeline::VoicePipeline`** — builds STT/TTS from `config.toml`, applies
  the human's `[voice]` (`voice_id`, `speed`) to every TTS request, and runs a
  complete turn returning transcript, reply, WAV chunks and timings.
- **`transport`** — `Microphone` and `Speaker` built on `cpal`. The microphone
  downmixes and resamples the device stream to fixed 20 ms / 16 kHz frames
  sent over an async channel; the speaker decodes WAV chunks, resamples to the
  output device rate and feeds a queue that `stop()` clears instantly for
  barge-in. `list_devices()` enumerates input/output devices and
  `Microphone`/`Speaker` accept a 1-based index or name substring.

## Configuration

Missing sections fall back to deterministic mocks, like the chat tier:

```toml
[voice.stt]
provider = "openai-compat"
base_url = "http://127.0.0.1:8081/v1"
model = "whisper-large-v3-turbo"
language = "en"
# api_key_env = "PERSONOID_STT_API_KEY"

[voice.tts]
provider = "openai-compat"
base_url = "http://127.0.0.1:8082/v1"
model = "kokoro"
# api_key_env = "PERSONOID_TTS_API_KEY"
```

Any endpoint implementing the OpenAI audio API works: whisper.cpp server,
faster-whisper server, OpenAI, and local TTS servers such as Kokoro, Piper
HTTP wrappers or OpenAI speech. Voice identity comes from each human's
`identity.toml`:

```toml
voice = { engine = "piper", voice_id = "en_US-amy-medium", speed = 1.05, pitch = 0.05 }
```

When `voice_id` is empty the provider's configured default voice is used.

## Real-time terminal client

`personoid voice` wires the pipeline to real audio devices and a terminal
conversation loop:

```sh
# List WASAPI/ALSA/CoreAudio devices, default and selectable
personoid voice --list-devices

# Verify capture/playback callbacks on this machine (1 s mic capture + quiet test tone)
personoid voice --probe

# Talk to Lea with the default microphone and headphones/speakers
personoid voice lea --as alex
personoid voice lea --as alex --input-device "Microphone" --output-device "Headphones" --max-turns 4
```

How a live turn works:

1. `Microphone` captures continuously and delivers 20 ms frames at 16 kHz mono.
2. `UtteranceRecorder` endpoints the user's speech; the turn task runs STT, a
   normal `Human::turn_with_embedder` (memory, mood, LLM) and sentence-chunked
   TTS.
3. Each synthesized WAV chunk is enqueued on `Speaker` immediately, so
   playback starts on the first sentence while the next ones are synthesized.
4. While the human is speaking, frames go to `BargeIn`. If the user talks over
   the human, playback is stopped (`Speaker::stop()`), the turn synthesis task
   is aborted, the last 500 ms of microphone frames are replayed into a fresh
   VAD so the interruption's onset is kept, and the client listens again.

Use headphones or a headset when testing barge-in: the energy VAD treats the
assistant's own speaker output as user speech if it bleeds into the
microphone. `--probe` locally verified the transport on the reference machine:

```
microphone: Microphone (High Definition Audio Device) [Microphone] via Built-in (48000 Hz, 2 ch)
speaker: Headphones (High Definition Audio Device) [Headphones] via Built-in (48000 Hz, 2 ch)
captured 50 frames (1000 ms at 16 kHz), peak 0.0004, rms 0.0001
speaker test tone: queued=true finished=true in 122 ms
```

The client is a transport shell around the same `VoicePipeline`; platform
adapters (WebRTC, phone bridge, browser UI) use the same primitives.

## HTTP endpoint

`personoid serve` exposes an end-to-end voice turn:

```
POST /api/humans/{id}/conversation/{peer}/voice
Content-Type: audio/wav
Body: 16 kHz mono PCM16 WAV, up to 60 seconds (max request body 4 MB)
```

The audio is verified with the VAD (silence is rejected with `400` before any
model call), transcribed, passed through a normal `Human::turn_with_embedder`
call (memory, mood, relationship, pacing), then synthesized sentence by
sentence. Response:

```json
{
  "transcript": "do you remember my cat?",
  "reply": "yeah i remember, i have a black cat named Pixel",
  "metrics": {
    "stt_ms": 148.2,
    "think_ms": 612.4,
    "tts_first_chunk_ms": 102.1,
    "tts_total_ms": 381.0,
    "time_to_first_audio_ms": 862.7,
    "total_ms": 1141.4,
    "chunks": 2
  },
  "audio": [
    {
      "text": "yeah i remember, i have a black cat named Pixel",
      "mime": "audio/wav",
      "sample_rate": 24000,
      "duration_ms": 1720,
      "wav_base64": "UklGR..."
    }
  ]
}
```

The turn is stored in memory and logged exactly like a text turn; user and
assistant messages, mood, life and memory events are broadcast on `/api/events`.

## Latency budget

M7 targets **p50 end-of-speech to first playable audio below 1 s** on the
reference setups. The harness measures every stage:

```sh
# Mock providers + simulated local provider latencies
cargo run -p pn-cli -- bench voice --turns 20 --stt-ms 250 --tts-ms 120

# Real endpoints: configure chat/stt/tts, and pass real spoken audio
# (16 kHz mono WAV, resampled if needed; 800 ms trailing silence is added)
cargo run -p pn-cli -- bench voice --turns 20 --audio path/to/utterance.wav
```

Measured on the development machine with mock providers (debug build, mock
STT/TTS with simulated 250 ms STT and 120 ms first-chunk TTS, mock chat):

| Metric                     | Value    |
| -------------------------- | -------- |
| Time to first audio p50    | 401.0 ms |
| Time to first audio p95    | 405.5 ms |
| STT p50                    | 263.1 ms |
| Reply (memory + LLM) p50   | 4.4 ms   |
| First TTS chunk p50        | 132.3 ms |
| Budget (p50 < 1000 ms)     | pass     |

Without simulated provider latency the runtime overhead itself is ~2.2 ms p50
on the same machine.

### AMD reference setup (real endpoints)

Measured on 2026-12-24 with real local servers and real spoken audio:

- **CPU/RAM**: AMD Ryzen 7 5800X3D (8C/16T), 32 GB RAM, Windows, debug build of
  `personoid`.
- **GPU**: AMD Radeon RX 9060 XT 16 GB, llama.cpp `b13678` Vulkan x64 build,
  `--list-devices` reports `Vulkan0: AMD Radeon RX 9060 XT (16304 MiB)`,
  `llama-bench` on the same binary reports backend `Vulkan` with `-ngl 99`
  (212.25 tok/s generation, 975.95 tok/s prompt).
- **Chat LLM**: `llama-server` serving `Qwen2.5-1.5B-Instruct Q4_K_M`
  (`-c 4096 -ngl 99 -t 8 --jinja`), `max_reply_tokens = 80`.
- **STT**: whisper.cpp `b5907` `whisper-server` with `ggml-base.en.bin`
  (`-t 8 --inference-path /v1/audio/transcriptions`, CPU + OpenBLAS).
- **TTS**: Piper `en_US-amy-medium` through an OpenAI-compatible local wrapper
  (`scripts/piper-openai-server.py`, `piper-tts` on CPU, voice kept loaded and
  warmed up).
- **Embeddings**: deterministic mock (not on the latency path).
- **Input**: real spoken question synthesized with Piper, 16 kHz mono WAV:
  "Hey Lea, do you remember my cat Pixel?" (2.93 s; whisper transcript
  "Hey Lee, do you remember my cat Pixel?"), VAD-endpointed.

Config used (points at the three local endpoints):

```toml
[llm.chat]
provider = "openai-compat"
base_url = "http://127.0.0.1:8080/v1"
model = "qwen2.5-1.5b-instruct-q4_k_m.gguf"

[llm.embedding]
provider = "mock"

[runtime]
context_budget_tokens = 3000
max_reply_tokens = 80
history_messages = 200
prompt_history_messages = 14

[voice.stt]
provider = "openai-compat"
base_url = "http://127.0.0.1:8081/v1"
model = "whisper-base.en"
language = "en"

[voice.tts]
provider = "openai-compat"
base_url = "http://127.0.0.1:8082/v1"
model = "piper"
voice = "en_US-amy-medium"
```

Command and output (20 turns after server warm-up):

```sh
personoid bench voice --root personoid-voice-ref-data \
  --audio bench-input.wav --turns 20 --human lea --peer alex
```

```
voice benchmark (20 turns, human lea, input ...bench-input.wav, stt openai-compat, tts openai-compat, simulated stt 0 ms / tts 0 ms)
  time to first audio: p50 542.8 ms, p95 562.1 ms, max 570.6 ms
  stages p50: stt 307.0 ms · reply 167.8 ms · first tts chunk 56.2 ms · total 602.0 ms
  tts chunks: 2.0 per turn
  budget (p50 < 1000 ms): pass
```

A repeat warmed 20-turn run measured p50 547.7 ms / p95 576.3 ms / max
872.7 ms, confirming the reference number (~543–548 ms). A first 5-turn run
started against cold servers measured p50 554.8 ms / p95 2479.6 ms (one
cold-start outlier). `p50 = 542.8 ms < 1000 ms`: **budget passed on the AMD
reference setup** (Vulkan GPU for the LLM, CPU for whisper base.en and Piper).

NVIDIA (CUDA) reference numbers are still to record on an NVIDIA machine with
the same command and config shape. The benchmark always prints provider names
and measured latencies; it never simulates when real endpoints are configured.

## Current limits

- The LLM trait is non-streaming: the reply is complete before the first TTS
  request. Time-to-first-audio therefore includes the full reply generation
  time. When token streaming is added to `Llm`, sentence synthesis can start as
  soon as the first sentence is complete — the pipeline is already chunked for
  that.
- Speech-to-text is utterance-level streaming: audio streams into the VAD and
  is uploaded once at the end of the utterance. Token-level streaming STT
  depends on provider-specific WebSocket protocols.
- `EnergyVad` is cheap and deterministic but less robust than a neural VAD in
  very noisy rooms; implement `Vad` with Silero ONNX to swap it.
- The desktop terminal client (`personoid voice`) has real microphone/speaker
  transport, but there is no browser voice UI yet; the `POST .../voice`
  endpoint and the library are the stable contract, and a `demo/voice/`
  playground belongs to a later drop.
- Barge-in uses energy VAD on the microphone; speaker bleed can false-trigger
  it, so use headphones/a headset until echo cancellation or a neural VAD is
  added.
