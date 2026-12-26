#!/usr/bin/env bash
# render-references.sh — render plugin/references/*.md from their Kairos documents.
#
# The source of truth (KAIROS-A-0014) is three documents in the Kairos deployment this
# repository is wired to:
#
#   KAIROS-D-0007  ->  plugin/references/architecture-review.md
#   KAIROS-D-0008  ->  plugin/references/diataxis.md
#   KAIROS-D-0025  ->  plugin/references/simplified-technical-english.md
#
# The first two were Metis specifications until 2026-09-26 (KAIROS-S-0007, KAIROS-S-0008).
# KAIROS-D-0025 is the generic STE reference (KAIROS-T-0850). KAIROS-D-0009, the STE spec
# of this repository, is not a source of a plugin file now.
#
# Rendering:
#   1. fetches the document's markdown over the REST API,
#   2. strips the migration footer the Metis import appended,
#   3. keeps the "# <Title>" H1 and everything after,
#   4. replaces the sentence naming the source of truth with the marker
#      "Rendered from its source document: do not edit here."
#
# The marker and the rendered text name no item code of Kairos (KAIROS-T-0850): the plugin
# is public, and only a member of this deployment can open an item. A source document
# must have the sentence of step 4, or the render fails.
#
# Reproducible: output depends only on the documents. Needs the deployment reachable and a
# bearer that can read them:
#
#   KAIROS_URL   defaults to the deployment of the binding of this checkout:
#                `kairos config show --json` (a [[project]] of config.toml), else
#                the only login of the CLI (KAIROS-T-0710)
#   KAIROS_KEY   defaults to $KAIROS_MCP_KEY (what the Claude Code MCP client uses)

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

# The deployment of the binding, from the CLI: the CLI is the one parser of
# the binding. Empty when the CLI is not on PATH or gives no deployment.
binding_url() {
  command -v kairos >/dev/null 2>&1 || return 0
  KAIROS_UPDATE_CHECK=0 kairos config show --json "$REPO_ROOT" 2>/dev/null | python3 -c '
import json, sys
try:
    data = json.load(sys.stdin)
except ValueError:
    sys.exit(0)
value = ((data.get("values") or {}).get("deployment") or {}).get("value")
print(value or data.get("login_url") or "")
' || true
}

if [ -z "${KAIROS_URL:-}" ]; then
  KAIROS_URL="$(binding_url)"
fi
KAIROS_KEY="${KAIROS_KEY:-${KAIROS_MCP_KEY:-}}"
if [ -z "${KAIROS_URL:-}" ] || [ -z "$KAIROS_KEY" ]; then
  echo "render-references: set KAIROS_URL and KAIROS_KEY, or bind this checkout with \`kairos config project --deployment <url>\` and set KAIROS_MCP_KEY" >&2
  exit 2
fi
export KAIROS_URL KAIROS_KEY

render() {
  local code="$1" dst="$2"
  python3 - "$code" "$dst" <<'PY'
import json
import os
import re
import sys
import urllib.request

code, dst = sys.argv[1:3]
req = urllib.request.Request(
    os.environ["KAIROS_URL"].rstrip("/") + "/api/documents/" + code,
    headers={"authorization": "Bearer " + os.environ["KAIROS_KEY"], "accept": "application/json"},
)
with urllib.request.urlopen(req, timeout=30) as resp:
    text = json.load(resp)["content"]

# 2. Strip the migration footer, if this document came from Metis.
text = re.sub(r"\n---\n\n\*Migrated from Metis `[^`]+`.*\Z", "\n", text, flags=re.DOTALL)

# 3. Keep the H1 and everything after (drop leading blank lines).
text = text.lstrip("\n").rstrip("\n") + "\n"

# 4. Replace the source-of-truth sentence with the rendered-artifact marker.
text, replaced = re.subn(
    r"It renders into the skills plugin as .*?source of truth\.",
    "Rendered from its source document: do not edit here.",
    text,
    count=1,
    flags=re.DOTALL,
)
if replaced != 1:
    sys.exit(
        f"render-references: {code} has no sentence that starts "
        '"It renders into the skills plugin as" and ends "source of truth."'
    )

with open(dst, "w", encoding="utf-8") as f:
    f.write(text)
print(f"rendered {dst} from {code}")
PY
}

mkdir -p "$REPO_ROOT/plugin/references"

render "KAIROS-D-0007" "$REPO_ROOT/plugin/references/architecture-review.md"
render "KAIROS-D-0008" "$REPO_ROOT/plugin/references/diataxis.md"
render "KAIROS-D-0025" "$REPO_ROOT/plugin/references/simplified-technical-english.md"
