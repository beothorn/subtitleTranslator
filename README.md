# subtitleTranslator

This is an experiment on automated coding without knowledge, don't use it.

## Install Rust and dependencies

1. Install Rust via [rustup](https://rustup.rs/).
2. Install `ffmpeg` so the extractor can run. On Ubuntu:

   ```bash
   sudo apt-get update && sudo apt-get install -y ffmpeg
   ```

## Build

```bash
cargo build --release
```

The binary will be at `target/release/subtra`.

## Usage

Translate a video to Brazilian Portuguese:

```bash
export OPENAI_API_KEY=...  # your OpenAI key
subtra /path/to/video.mkv
```

The model defaults to the cheap `gpt-5-nano`. Pick another one with `--model` (or `OPENAI_MODEL`),
and pass the key with `--api-key` (or `OPENAI_API_KEY`). Arguments win over environment variables:

```bash
subtra --model gpt-5-mini --api-key sk-... /path/to/video.mkv
```

Note that a key given as an argument is visible in your shell history and in `ps`;
prefer the environment variable on shared machines.

This creates `/path/to/video.srt` with Portuguese subtitles.
Translate an existing SRT file:

```bash
subtra /path/to/subs.srt
```

This writes `/path/to/subs_pt_br.srt` without touching the original file.
Progress is logged as a percentage, each batch of 50 lines (configurable with `--batch-size`) reports an estimated
time remaining in minutes and seconds, and the tool saves a partial translation to
`/path/to/video_partial_translation_pt_br`. If interrupted, re-running the same
command resumes from where it left off. The translator automatically retries
OpenAI requests if they time out.

Batches are translated in parallel (4 at a time by default, change with `--jobs`;
use `--jobs 1` for sequential). Each batch gets the 4 previous English lines as context,
so output is the same regardless of `--jobs`. Higher values are faster but may hit
OpenAI rate limits.

```bash
subtra --jobs 8 video.mkv
```

Extract only the English subtitles from a video file:

```bash
subtra --onlyextract foo.mkv
```

This will create `foo_en.srt` in the same directory.

Show detailed logs for debugging:

```bash
subtra --debug video.mkv
```
This prints verbose progress messages for the translation pipeline while keeping third-party noise to a minimum.

Override the batch size if you want to translate a different number of lines per
request:

```bash
subtra --batch-size 100 video.mkv
```
