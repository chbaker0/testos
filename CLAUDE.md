@AGENTS.md

Claude-specific tooling lives under `.claude/` (all tracked/checked in). Keep
this list in sync as those assets are added or removed:

* **`.claude/skills/qemu-boot/`** — skill that rebuilds the image and boots it
  headlessly in QEMU with an external watchdog, then interprets the debugcon
  output (success line vs. panic vs. silent triple-fault). Prefer it over
  hand-running the "Booting headlessly" procedure in AGENTS.md.
* **`.claude/agents/source-grounded-explorer.md`** — read-only subagent for
  open-ended architectural/strategic questions about the kernel. It reads the
  actual source before answering and returns an option menu with a
  recommendation; not for direct, already-decided implementation instructions.
* **`.claude/output-styles/terse.md`** — the "Terse" output style, enabled
  project-wide via `.claude/settings.json`.
