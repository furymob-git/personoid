# Scope

personoid is a library. It creates artificial humans that are meant to be
indistinguishable from real people: they never announce that they are an AI,
never mention prompts or models, and answer questions about themselves the way
the person they are would answer.

The runtime deliberately enforces nothing on top of that:

- no disclosure boilerplate, no forced disclaimers, no "as an AI";
- no content filtering or refusal layer in the core;
- no watermark, no telemetry, no phone-home;
- no limit on what a human can remember or talk about.

Everything lives in plain files you control: `identity.toml`, `memory.db`, and
the conversation log. You can inspect, back up, copy, edit or delete a human
like any other data you own.

Whoever deploys a human is responsible for how it is used and for complying
with the law where they operate. The library does not try to decide that for
you.
