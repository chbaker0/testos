@AGENTS.md

## Claude-specific tooling

The `.claude/` directory carries Claude Code configuration checked into the
repo. Currently:

* **"Terse" output style** (`.claude/output-styles/terse.md`), enabled
  project-wide via `.claude/settings.json`: minimum output, reasoning budget
  unchanged.
* **`qemu-boot` skill** (`.claude/skills/qemu-boot/`): rebuilds the image and
  boots it headlessly in QEMU with the bounded-run watchdog, distinguishing a
  real hang from a silent triple-fault reset from a normal panic. It
  encapsulates the manual procedure documented under "Verifying changes →
  Booting headlessly and bounding the run" in AGENTS.md — prefer the skill over
  hand-running those steps.
* **`source-grounded-explorer` subagent** (`.claude/agents/`): for open-ended
  architectural/strategic questions about this kernel, it reads the actual
  source before reasoning and returns a labeled option menu with tradeoffs and
  a recommendation. Not for concrete, already-decided implementation tasks.
