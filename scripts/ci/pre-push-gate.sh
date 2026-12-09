#!/usr/bin/env bash
set -euo pipefail
unset CDPATH

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "${ROOT_DIR}"

unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX

if [[ "${FULL_PRE_PUSH:-false}" != "true" ]] && bash scripts/ci/docs-only-change.sh "${BASE_SHA:-}" "${HEAD_SHA:-}"; then
  echo "[pre-push] documentation-only change; skipping Rust gate"
  exit 0
fi

bash scripts/ci/verify-tools.sh scan
bash scripts/ci/verify-tools.sh formal
make rust rust-features rust-audit
echo "[pre-push] kakaotalk-bot-rs gate passed"
