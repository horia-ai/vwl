---
name: promote-release
description: Human-governed promotion protocol (/promote, /branch) advancing main linearly from agent-main
---

# Human-Governed Promotion & Linear Git (/promote & /branch)

1. Canonicalizer advances `agent-main` exclusively via atomic expected-parent linear CAS (`STALE_PARENT` triggers `RE_EXECUTE`, never rebase or merge commit).
2. Inspect policy with `vwl branch` and promote confirmed work (`agent-main -> main`) only with explicit human approval (`vwl promote --yes --actor human:<login>`).
