#!/usr/bin/env bash
set -euo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
HOST="127.0.0.1"
PORT="8080"
URL="http://${HOST}:${PORT}/"

if ! curl -fsS "${URL}api/health" >/dev/null 2>&1; then
  nohup python3 "$DIR/sc_lite.py" > /tmp/sc-lite.log 2>&1 &
  # wait for server
  for i in {1..30}; do
    if curl -fsS "${URL}api/health" >/dev/null 2>&1; then break; fi
    sleep 0.2
  done
fi

if command -v firefox >/dev/null 2>&1; then
  exec firefox --new-window "$URL"
elif command -v xdg-open >/dev/null 2>&1; then
  exec xdg-open "$URL"
else
  echo "Open $URL in your browser"
fi
