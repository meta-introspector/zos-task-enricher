#!/usr/bin/env bash
# PII Scanner for task-enricher codebase
# Scans source/config files for common PII patterns.
# Patterns: emails, API keys, private keys, tokens, phone/SSN-like.
# Usage: ./scripts/scan-pii.sh [root_dir]
set -uo pipefail

ROOT="${1:-$(pwd)}"

echo "=== PII Scan Report ==="
echo "Root: $ROOT"
echo "Date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
echo ""

# Patterns (regex) and human labels
PATTERNS=(
  'EMAIL_PATTERN:[[:alnum:]_.+-]+@[[:alnum:].-]+\.[[:alpha:]]{2,}'
  'API_KEY_PATTERN:api[_-]?key[[:space:]]*=[[:space:]]*"[^"]{16,}'
  'API_KEY_PATTERN:API_KEY[[:space:]]*=[[:space:]]*"[^"]{16,}'
  'PRIVATE_KEY_PATTERN:-----BEGIN (RSA |EC |OPEN )?PRIVATE KEY-----'
  'PHONE_PATTERN:[0-9]{3}[-.][0-9]{3}[-.][0-9]{4}'
  'SSN_PATTERN:[0-9]{3}-[0-9]{4}-[0-9]{4}'
)

for entry in "${PATTERNS[@]}"; do
  LABEL="${entry%%:*}"
  REGEX="${entry#*:}"
  echo "--- $LABEL ---"
  grep -rniE "$REGEX" "$ROOT" --include='*.rs' --include='*.toml' --include='*.nix' --include='*.md' --include='*.json' --include='*.yaml' --include='*.yml' --include='*.env' --include='*.sh' 2>/dev/null | head -5
  echo ""
done
echo "Done."
