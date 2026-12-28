# Weekly loop

Slow, steady improvement: every Monday we release, plan the week and blind-test the release; every other day we fix a few of the week's issues. Everything is tracked in GitHub issues and measured in `bench/weekly/`. Scheduled T3 tasks start each step; this file is what they follow.

## Tracking
- **Milestone per week:** `YYYY-Www` (ISO week of the Monday), due the next Monday. The week's work is to close it; what's left rolls into the next one.
- **Labels:** what it is (`bug`, `feature`, `perf`, `improvement`), where it came from (`blind-test`), priority (`p1` = this week, `p2` = when there's room).
- **File only what's reproduced.** A tester's or reviewer's claim becomes an issue only after the lead reproduced it (command + output in the issue). Duplicates are merged into the existing issue.
- **Record:** `bench/weekly/YYYY-Www.json`, one file per week (format below). The weekly report is an x43 page built from these files.

## Monday 09:00 (CET)
1. **Release.** If `main` has commits since the last `v*` tag: bump the patch version (`crates/gve/Cargo.toml`, `Cargo.lock`, README download names), commit, tag, `gh release create --draft` with notes grouped New / Fixes, wait for the release workflow, check the assets' checksums, then publish it (`gh release edit <tag> --draft=false --latest`): installed copies update from it at once. Then install that release on the Mac (`~/.local/bin/gve`) and check `gve --version`.
2. **Bench** on the Mac, in its checkout at the release tag: `cargo build --release`, then 3 runs each of `gve render bench/scene.tsx` and `bench/long.sh`. Run the previous release once too (same scenes): the Mac's load and ffmpeg version change from week to week, so compare against that, not just last week's numbers. A slowdown over 10% against the previous release is a `perf` + `p1` issue.
3. **Optimisation review** (one reviewer): profile the bench scenes and last week's heaviest blind-test scene (`gve render --json` gives per-stage times; `--format raw -o /dev/null` takes the encoder out; macOS `sample` gives call stacks); file the 1–3 best opportunities as `perf` issues, each with the measured stage times.
4. **Improvement audit** (one reviewer): CLI messages, `gve check` diagnostics, AGENTS.md/REFERENCE.md against last week's blind-test friction, open items in `docs/review-followups.md`. File as `improvement`.
5. **Features:** pick 3–5 for the week from last week's blind tests, the audit and the backlog. File as `feature` + `p1`, each with the smallest useful scope.
6. **Blind tests:** 6 Sonnet testers (latest Sonnet, high effort) on the Mac, each in an empty folder `~/Movies/blind/YYYY-Www/<job>`, with only the released `gve` and what `gve new` writes (AGENTS.md, REFERENCE.md). No repo, no source. Each gets a different job from the rotation below and a brief that's a user's request, not a test plan. Each ends with `REPORT.md`: what they made, every error or surprise (exact command and output), and the numbers for the record.
7. **Triage:** the lead reads the reports and videos, reproduces each problem, files issues (`blind-test` + kind + priority), and writes the week's JSON.
8. **Report:** a short x43 page: last week's milestone (closed, slipped), bench trend, blind-test scores, this week's milestone.

**Job rotation** (6 a week, rotate so each comes back every 2 weeks): product pitch, data/chart explainer, voiceover + music (media-gen), kinetic typography, 3D/perspective, port an existing web or HyperFrames video, vertical social clip, Studio live editing, captions from a transcript, a long (3 min+) video.

## Daily 10:00 (CET), Tuesday–Sunday
1. Take the top 2–3 open issues of the current milestone (`p1` first, then oldest). If it's empty, take `p2` issues from the backlog. Skip assigned issues: they belong to a track someone is already running (e.g. Studio notes, #55).
2. One builder per issue (latest Opus, high effort; at most 2 at once), building on boats (`scripts/boat-box`, the agent rules in `docs/architecture.md`). Branch `fix/<issue>`, one PR with `Fixes #<n>`.
3. Review each PR (latest Claude Opus, high). Act only on findings with a concrete failure.
4. The lead builds the PR and its base on one boat, runs the tests there and `scripts/bench-check <base gve> <PR gve>` on the same box (if it fails, once more: only a slowdown that fails twice counts), then squash-merges and deletes the branch.
5. Stop there. Post a short summary: what merged, what's next.

## Record format
```json
{
  "week": "2026-W52",
  "version": "v0.1.2",
  "bench": { "machine": "MacBook Pro M1 Pro", "short_s": 0.9, "long_s": 8.3 },
  "testers": [
    { "job": "product pitch", "model": "claude-sonnet-5-5", "minutes": 25, "renders": 6,
      "failed_renders": 1, "render_s": 5.9, "score": 7, "issues": [12, 13] }
  ],
  "issues": { "opened": 14, "closed": 11 }
}
```
`minutes`: the tester's time to the final render. `failed_renders`: renders or checks that ended in an error. `score`: the lead's 1–10 for the finished video.
