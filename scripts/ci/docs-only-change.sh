#!/usr/bin/env bash
set -euo pipefail

base="${1:-}"
head="${2:-}"
if [[ -z "${base}" || -z "${head}" || "${base}" =~ ^0+$ ]]; then
  exit 1
fi
git cat-file -e "${base}^{commit}" 2>/dev/null || exit 1
git cat-file -e "${head}^{commit}" 2>/dev/null || exit 1

changed="$(git diff --no-renames --name-only "${base}...${head}")"
while IFS= read -r path; do
  case "${path}" in
    "" | *.md | docs/* | .gitignore | LICENSE) ;;
    *) exit 1 ;;
  esac
done <<< "${changed}"
