# Task number
0019
# What client asked
1. A user and password set in the compose yaml.
2. Translated subtitles must end with `por.srt` instead of `.srt`.
3. Look for alternative, light translation algorithms (very small LLMs or other neural networks) and make them options on the translate page.
# Technical solution
- Login: `SUBTRA_USER`/`SUBTRA_PASSWORD` env vars -> HTTP Basic auth checked for every request in `server::handle` (constant-time compare). Both unset: no login + warning; only one set: refuse to start.
- Naming: `translate::output_path` (`input.with_extension("por.srt")`) used by `process_file` and by the scan skip check.
- Engines: the Python offline server now has `argos`, `opus-small` (opus-mt-en-ROMANCE, `>>pt_br<<`), `opus-big` (opus-mt-tc-big-en-pt, `>>pob<<`) and `llm` (Gemma 3 1B Q4_K_M via llama-cpp-python). Opus models are converted to CTranslate2 int8 in a Docker build stage. One engine in memory at a time. `LocalTranslator::new(url, engine)`, `--engine` CLI option and a dropdown on the page.
# What changed
Rust (server, local translator, scan, mod), Python server, Dockerfile (models stage, llama wheel), compose (login), page (engine select), README.
# Notes
Research: NLLB-200 600M left out (CC-BY-NC, 3-4x slower than Opus-MT, ~1 GB). Measured on an i5-5257U: opus-small ~1 min, argos ~3 min, opus-big ~3 min, llm ~30 min per 1,000 lines. Image grows to about 3.4 GB. Output of the old naming (`Movie.srt`) is no longer produced or recognised as "done".
