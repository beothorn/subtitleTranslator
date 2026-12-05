# Task number
0018
# What client asked
The ZimaOS version must be a small server (port 8080) with a field for the folder to analyse, one button to find videos and translate them to .srt, a field showing the log, errors and final result, an optional OpenAI key field (empty = offline) with a label saying which engine will be used. gpt-5-nano must be the default model.
# Technical solution
- `crates/cli/src/server.rs` (tiny_http): `GET /` page, `GET /status?since=N` (job state + incremental log), `POST /start {path, api_key}`. One job at a time in a background thread running `scan` with `LocalTranslator` (no key) or `OpenAiTranslator` (key, default model gpt-5-nano). Paths are canonicalized and must be inside `--root` (default /media). The key is only used to build the translator; never logged or stored.
- Logs: `tracing` writes to a `SharedLog` that tees to stdout and keeps lines for the page.
- `crates/cli/src/index.html`: the page (path, key, engine label, button, result box, log).
- CLI: `--serve`, `--port`, `--root`; Docker image default command is `--serve --cache /data/cache.json`, exposes 8080; compose file is a long-running app with `ports` and `x-casaos` port metadata. `docker-compose.openai.yml` removed (the key goes in the page).
# What changed
See above; README ZimaOS section rewritten for the web page.
# Notes
gpt-5-nano was already the default model in code; it is kept (OPENAI_MODEL env var can still override it). The server has no authentication: do not expose it to the internet.
