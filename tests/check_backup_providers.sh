#!/usr/bin/env bash
# Required in CI. Use only a temporary virtual environment and test keys.
set -euo pipefail
umask 077
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
/usr/bin/python3 -m venv "$work/venv"
python="$work/venv/bin/python"
"$python" -I -m pip --isolated --disable-pip-version-check install \
    --no-cache-dir --only-binary=:all: --retries 3 \
    'moto[s3]==5.2.7' 'asyncssh==2.25.0' 'boto3==1.45.8' \
    'flask==3.1.3' 'flask-cors==6.0.5' 'werkzeug==3.1.9'
"$python" -I -m pip --isolated --disable-pip-version-check check
TMPDIR="$work" "$python" -I -B tests/backup_providers.py
