#!/usr/bin/env bash
# Idempotent user-level OpenCode install of VWL: skills, role subagents, slash commands, AGENTS.md block.
# Source of truth is the repo's generated .opencode/ (run `vwl harness refresh --harness opencode` first).
set -euo pipefail
REPO="$(cd "$(dirname "$0")/.." && pwd)"
CFG="${OPENCODE_CONFIG_DIR:-$HOME/.config/opencode}"
mkdir -p "$CFG/skills" "$CFG/agent" "$CFG/command"

for d in "$REPO"/.opencode/skills/*/; do
  name="$(basename "$d")"
  [ -f "$d/SKILL.md" ] || continue
  # Never overwrite a user's differently-sourced skill of the same name.
  if [ -d "$CFG/skills/$name" ] && ! grep -q "vwl" "$CFG/skills/$name/SKILL.md" 2>/dev/null && [ ! -f "$CFG/skills/$name/.vwl-managed" ]; then
    echo "skip skill (user-owned): $name"; continue
  fi
  mkdir -p "$CFG/skills/$name"; cp "$d/SKILL.md" "$CFG/skills/$name/SKILL.md"; touch "$CFG/skills/$name/.vwl-managed"
done
cp "$REPO"/.opencode/agent/vwl-*.md "$CFG/agent/"
for c in spec triage doctor promote; do cp "$REPO/.opencode/command/$c.md" "$CFG/command/vwl-$c.md"; done

BLOCK_START="<!-- BEGIN VWL -->"; BLOCK_END="<!-- END VWL -->"
AG="$CFG/AGENTS.md"
if [ -f "$AG" ] && ! grep -q "$BLOCK_START" "$AG"; then cp "$AG" "$AG.bak-vwl-$(date +%Y%m%d%H%M%S)"; fi
python3 - "$AG" "$BLOCK_START" "$BLOCK_END" <<'PY'
import sys,os,re
p,s,e=sys.argv[1:4]
block=f"""{s}
## VWL governed work
When the repository has `.vwl/gates.yaml`: run `vwl doctor`, pick work with `vwl frontier`, `vwl claim <task> --actor <node>`, `vwl wu begin`, work only in `vwl work <task>` worktrees, finish with `vwl verify precommit` and `vwl wu submit`. If quota/context runs out: `vwl wu checkpoint <task> --reason QUOTA_EXHAUSTED ...` then hand off with `vwl wu handoff`. Never commit private keys; they live in `~/.vwl/keys` (`vwl node keys status`). Subagents: `vwl-spec-writer`, `vwl-developer`, `vwl-validator`; commands `/vwl-spec /vwl-triage /vwl-doctor /vwl-promote`.
{e}
"""
t=open(p).read() if os.path.exists(p) else ""
if s in t:
    t=re.sub(re.escape(s)+".*?"+re.escape(e)+r"\n?",block,t,flags=re.S)
else:
    t=t.rstrip("\n")+"\n\n"+block
open(p,"w").write(t)
PY
echo "VWL installed for OpenCode in $CFG"
