#!/usr/bin/env bash
# PII Scanner for task-enricher codebase
# Scans Rust source, TOML configs, Nix files, and docs for potential PII.
# Patterns: emails, API keys, private keys, tokens, SSN-like, phone-like.
#
# Usage: ./scripts/scan-pii.sh [root_dir]

set -euo pipefail

ROOT="${1:-$(pwd)}"
OUT="${2:-pii-scan-report.txt}"

echo "=== PII Scan Report ===" > "$OUT"
echo "Root: $ROOT" >> "$OUT"
echo "Date: $(date -u +%Y-%m-%dT%H:%M:%SZ)" >> "$OUT"
echo "" >> "$OUT"

PATTERNS=(
  'email:[[:space:]]*[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}'
  '[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}'
  'sk_live_[a-zA-Z0-9]+'
  'sk_test_[a-zA-Z0-9]+'
  'pk_live_[a-zA-Z0-9]+'
  'pk_test_[a-zA-Z0-9]+'
  'sk-[a-zA-Z0-9]{20,}'
  'api[_-]?key[[:space:]]*=[[:space:]]*[\"'\''][a-zA-Z0-9]{16,}["'\'']'
  'apikey[[:space:]]*=[[:space:]]*[\"'\''][a-zA-Z0-9]{16,}["'\'']'
  'API_KEY[[:space:]]*=[[:space:]]*[\"'\''][a-zA-Z0-9]{16,}["'\'']'
  'api_key[[:space:]]*=[[:space:]]*[\"'\''][a-zA-Z0-9]{16,}["'\'']'
  '-----BEGIN (RSA |EC |OPEN )?PRIVATE KEY-----'
  '[0-9]{3}-[0-9]{2}-[0-9]{4}'       # SSN-like
  '[0-9]{3}\.[0-9]{3}\.[0-9]{4}'     # Phone-like
  '[0-9]{3} [0-9]{3} [0-9]{4}'      # Phone-like
)

TOTAL=0

for pattern in "${PATTERNS[@]}"; do
  echo "--- Pattern: $pattern ---" >> "$OUT"
  count=$(grep -rniE "$pattern" "$ROOT" --include='*.rs' --include='*.toml' --include='*.nix' --include='*.md' --include='*.json' --include='*.yaml' --include='*.yml' --include='*.env' --include='*.sh' 2>/dev/null | wc -l)
  echo "Matches: $count" >> "$OUT"
  TOTAL=$((TOTAL + count))
  # Show first 10 matches
  grep -rniE "$pattern" "$ROOT" --include='*.rs' --include='*.toml' --include='*.nix' --include='*.md' --include='*.json' --include='*.yaml' --include='*.yml' --include='*.env' --include='*.sh' 2>/dev/null | head -10 | sed 's/^/  /' >> "$OUT"
  echo "" >> "$OUT"
done

echo "Total potential PII matches: $TOTAL" >> "$OUT"

echo "Report written to $OUT"
cat "$OUT"
