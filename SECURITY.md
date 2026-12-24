# Security Policy

## Supported versions

Only the latest release on `main` and the latest tagged version receive fixes.

## Reporting a vulnerability

Do not open a public issue. Use GitHub's private vulnerability reporting on the
repository ("Security" → "Report a vulnerability"). Include:

- a description of the issue and its impact,
- the smallest reproduction you can produce,
- versions and platform.

We aim to acknowledge within 72 hours and to ship a fix or mitigation within 30
days for confirmed issues.

## Threat model

personoid is designed for **local, single-user deployment**:

- The server binds `127.0.0.1` by default and has no authentication.
  **Do not expose it to the network** without putting it behind an
  authenticating reverse proxy.
- Human data (identities, memories, conversation logs) is stored unencrypted in
  SQLite files in the data directory. Protect the directory at the OS level.
- When a remote LLM or STT/TTS provider is configured, the prompt text (which
  includes identity and relevant memories) is sent to that provider. Everything
  else stays local. This is documented in `docs/ethics.md`.
- The web console has no build-time dependencies and no telemetry.
