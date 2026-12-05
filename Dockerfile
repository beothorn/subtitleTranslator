# Image with subtra, ffmpeg, mkvtoolnix and an offline en->pt translator.
# Build:  docker build -t subtra .
# Use:    docker run -d -p 8080:8080 -v /path/to/media:/media -v subtra-data:/data subtra
#         then open http://localhost:8080
FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release -p subtra

# Converts the Opus-MT models to CTranslate2 int8 and downloads the tiny LLM.
# This stage needs torch/transformers, which do NOT end up in the final image.
FROM python:3.11-slim-bookworm AS models
RUN pip install --no-cache-dir torch --index-url https://download.pytorch.org/whl/cpu \
    && pip install --no-cache-dir ctranslate2 transformers sentencepiece huggingface_hub
RUN ct2-transformers-converter --model Helsinki-NLP/opus-mt-en-ROMANCE \
        --output_dir /models/opus-small --quantization int8 --copy_files source.spm target.spm \
    && ct2-transformers-converter --model Helsinki-NLP/opus-mt-tc-big-en-pt \
        --output_dir /models/opus-big --quantization int8 --copy_files source.spm target.spm \
    && python -c "from huggingface_hub import hf_hub_download as d; d('unsloth/gemma-3-1b-it-GGUF', 'gemma-3-1b-it-Q4_K_M.gguf', local_dir='/models')" \
    && rm -rf /models/.cache

FROM python:3.11-slim-bookworm
RUN apt-get update \
    && apt-get install -y --no-install-recommends ffmpeg mkvtoolnix ca-certificates \
    && rm -rf /var/lib/apt/lists/*
# torch is a dependency of argostranslate; the default wheel brings ~4 GB of CUDA
# libraries, so we install the CPU-only build first (the target is a CPU server).
# The en->pt-BR model is downloaded at build time so the container works fully
# offline afterwards.
RUN pip install --no-cache-dir torch --index-url https://download.pytorch.org/whl/cpu \
    && pip install --no-cache-dir argostranslate \
    && python -c "import argostranslate.package as p; p.update_package_index(); \
pk = next(x for x in p.get_available_packages() if x.from_code == 'en' and x.to_code == 'pb'); \
p.install_from_path(pk.download())"
# llama.cpp bindings for the tiny LLM engine (prebuilt CPU wheel, no compiler needed).
RUN pip install --no-cache-dir llama-cpp-python --only-binary=:all: \
    --extra-index-url https://abetlen.github.io/llama-cpp-python/whl/cpu
COPY --from=models /models /opt/models
COPY --from=build /src/target/release/subtra /usr/local/bin/subtra
COPY docker/offline_server.py /opt/offline_server.py
COPY docker/entrypoint.sh /entrypoint.sh
EXPOSE 8080
ENTRYPOINT ["/entrypoint.sh"]
# Default: the web interface on port 8080 (the ZimaOS version). Any other
# arguments replace this, e.g. `--scan /media` for the command line mode.
CMD ["--serve", "--cache", "/data/cache.json"]
