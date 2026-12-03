# Task number
0015
# What client asked
Make the OpenAI model (and API key) configurable, also as CLI arguments, keeping a cheap model (appropriate for translations) as default.
# Technical solution
`OpenAiTranslator::new` reads `OPENAI_MODEL` (empty means unset) and stores it, defaulting to `gpt-5-nano`. Both requests use it.
# What changed
- model no longer hardcoded; `OPENAI_MODEL` env var added
- tests for default, override, empty value and request body
- `--model` and `--api-key` CLI options, taking precedence over env vars
- README documents them
# Notes
Default stays `gpt-5-nano`. Other models, e.g. `luna`, are chosen only by setting `OPENAI_MODEL`.
