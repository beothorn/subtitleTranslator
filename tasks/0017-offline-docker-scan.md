# Task number
0017
# What client asked
An offline en -> pt-BR option for a low power i3 server, packaged as a Docker image that works on ZimaOS. Offline first, OpenAI optional through arguments. Scan a folder on demand and keep a cache so the full scan is not redone.
# Technical solution
- `translate/local.rs`: `LocalTranslator` posts batches to a LibreTranslate-compatible server (`/translate`). Speaker lines keep their breaks, broken sentences are joined, `<i>` is restored. No glossary/context.
- `scan.rs`: recursive scan; skips files with an `.srt` or an unchanged cache entry (path+size+mtime); caches done and no-English results, retries other failures.
- CLI: `--backend offline|openai` (default offline), `--offline-url`, `--scan`, `--cache`. `process_file` takes `&dyn Translator`.
- Docker: Argos Translate (CTranslate2, CPU) server in `docker/offline_server.py`, started by `docker/entrypoint.sh`; `Dockerfile` and a ZimaOS-ready `docker-compose.yml`.
# What changed
See files above; README has a new section.
# Notes
Argos `pt` is European Portuguese; we use its Brazilian model `pb` for pt-BR. The server is single threaded on purpose for a low power CPU, so extra `--jobs` do not speed up the offline backend.

# Follow-up (same task): ZimaOS docs and published image
- GitHub Actions workflow `.github/workflows/docker.yml` builds and pushes `ghcr.io/beothorn/subtitletranslator` (`latest` on main, SHA, `v*` tags).
- `docker-compose.yml` (offline) and `docker-compose.openai.yml` now pull that image.
- README rewritten with a step by step ZimaOS guide, offline vs OpenAI, troubleshooting.
- The package must be set to Public once on GitHub (cannot be done from the workflow).
