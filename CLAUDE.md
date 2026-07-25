@AGENTS.md

## Claude-specific tooling

Everything general lives in [AGENTS.md](AGENTS.md); this section indexes the
Claude Code-specific configuration checked into `.claude/`:

* **Output style — `Terse`** (`.claude/output-styles/terse.md`). Enabled
  project-wide via `.claude/settings.json` (`"outputStyle": "Terse"`), so it
  is the default for sessions in this repo: minimum output, reasoning budget
  unchanged.
* **Skill — `qemu-boot`** (`.claude/skills/qemu-boot/SKILL.md`). Automates the
  "Booting headlessly and bounding the run" procedure in AGENTS.md: rebuilds
  the image, boots it in QEMU headlessly under an external `pkill` watchdog,
  and distinguishes a real hang from a silent triple-fault reset from a normal
  panic. Prefer it over re-deriving the boot dance by hand.
* **Subagent — `source-grounded-explorer`**
  (`.claude/agents/source-grounded-explorer.md`). For open-ended
  architectural/strategic questions about the kernel; it reads the actual
  source before answering and returns a labeled option menu with a
  recommendation. Not for concrete, already-decided implementation tasks.

Keep this list in sync when `.claude/` tooling is added, removed, or renamed.
