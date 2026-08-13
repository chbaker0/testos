@AGENTS.md

Claude-specific notes. The shared project knowledge lives in
[AGENTS.md](AGENTS.md) (imported above); this file covers only the Claude
Code configuration tracked under `.claude/`.

## Claude Code tooling in this repo

* **Output style — `Terse`** (`.claude/output-styles/terse.md`), enabled
  project-wide via `.claude/settings.json` (`"outputStyle": "Terse"`).
  Trims prose output; reasoning budget is unaffected.
* **Skill — `qemu-boot`** (`.claude/skills/qemu-boot/SKILL.md`): rebuilds
  the image and boots it headlessly in QEMU under an external watchdog,
  distinguishing a real hang from a silent triple-fault reset from a normal
  panic. It encapsulates the manual procedure in AGENTS.md's "Booting
  headlessly and bounding the run" section — prefer invoking the skill over
  reproducing that dance by hand.
* **Subagent — `source-grounded-explorer`**
  (`.claude/agents/source-grounded-explorer.md`): for open-ended
  architectural/strategic questions about the kernel; reads the real source
  before answering and returns a labeled option menu with a recommendation.
  Not for concrete, already-decided implementation tasks.
