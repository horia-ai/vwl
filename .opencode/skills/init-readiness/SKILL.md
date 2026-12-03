---
name: init-readiness
description: Harness-first /init initialization pipeline (Discover -> Plan -> Approve -> Apply -> Verify) with zero financial side effects
---

# Harness-First /init Readiness Pipeline (/init)

1. Run `vwl init [--org <org>]` to execute idempotent `Discover -> Plan -> Apply`.
2. Prepare hierarchical `Org -> Repo -> Project` bindings, `GitHubPrincipal`, `AutonomyMode`, `GitPublicationPolicy` (`agent-main`), in-memory PDK + `KeyEnvelope`s, and non-destructive `GitHubIacPlan`.
3. Verify zero plaintext PDK files and zero financial fund movement during initialization.
