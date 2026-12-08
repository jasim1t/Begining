#!/bin/sh
set -eu
# Point only at an isolated test deployment. This sends read-only requests.
exec oha -z "${DURATION:-15s}" -c "${CONCURRENCY:-16}" "${1:-http://127.0.0.1:3000/readyz}"
