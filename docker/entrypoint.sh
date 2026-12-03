#!/bin/sh
# Starts the offline translation server (unless OpenAI is requested) and then
# runs subtra with the given arguments, so `docker run image --scan /media` works.
set -e

case " $* " in
*" --backend openai "* | *" --backend=openai "*)
    echo "entrypoint: OpenAI backend requested, not starting the offline server"
    ;;
*)
    python /opt/offline_server.py &
    # Wait up to 60s for the server to answer its health check.
    for _ in $(seq 1 60); do
        if python -c "import urllib.request as u; u.urlopen('http://127.0.0.1:${OFFLINE_PORT:-5000}/health')" 2>/dev/null; then
            break
        fi
        sleep 1
    done
    ;;
esac

exec subtra "$@"
