---
name: vet-number
description: Vet a number you measured before you report it or act on it — a speedup, a regression, tokens per second, a latency, an agreement rate, an eval or experiment result, an engine gate. Use after any benchmark, bake-off or A/B run, before a figure goes into a reply, a pull request, a doc or a memory, and before a measured result decides which model, engine or setting to adopt.
---

# Vetting a number

A number reads as evidence whether or not it measured the work. The seven
questions below are what separates the two, and each is answered from a run,
never from reading the code.

For a ballpark the owner asked for, one run is enough: answer questions 4 and
7, and say it is one run. A choice between options is never a ballpark.

## Before running anything

- **Write the sentence you expect to report**, in the words you would ship:
  "prompt processing is 2× faster on the 64k prompt at `-np 2`". The
  questions test that sentence. Write also what result would change the
  decision, and how much two runs of the same side differ; an effect smaller
  than that spread is not an effect.
- **Read the measurement script.** Note what it times, what it counts, and
  what it ignores.
- **Find out what else the machine is doing.** `uptime`, `nvidia-smi`, and
  `mecha system probe` for what mecha itself reads. Nightly timers, a peer session's build and a
  resident chat model all share the box. Never more than one benchmark
  server, and none beside a resident chat model (the next point): on
  2026-12-10 three at once ran the machine out of memory and killed the
  router and the speech server. `mecha system admit --need 24G && ./bench …`
  makes the machine hold that line: it exits non-zero when the memory is
  not there.
- **A chat model is measured on the live router, never on a second server
  beside it.** `admit` counts free memory; it does not count a server that
  has not loaded yet. On 2026-12-20 one private `llama-server` beside the
  resident model left the GPU driver unable to start the on-demand
  embeddings server, and the graph nightly's `embed` step failed. Add the
  candidate as a preset, or swap the `llama-server` link, so one model is
  resident at a time.
- **Mark the runs.** `MECHA_SESSION_KIND=test` on anything that touches the
  real store, or the corpus measures your benchmark.

## The questions

1. **Why not double?** Name what bounds the result — GPU, one CPU core,
   memory bandwidth, the disk, queue wait on a slot — from counters taken
   during a run you do not report. If a change did not move the number, the
   limiter says why; find it before calling the change useless.
2. **Was each side run the way it is really run?** Release build, the unit's
   own launcher and flags (`scripts/start-router.sh` is the authority on the
   router's), the same quantisation, the same context and slot geometry, the
   cache as warm or cold as real use finds it. A side on defaults compared
   configurations, not implementations. If one side cannot be tuned, do not
   name a winner from that run.
3. **Does it break a limit?** Do the arithmetic. Removing a step that is 10%
   of the run makes the run at most 11% faster. A result past a limit
   measured a cache, a no-op or a bug.
4. **Did it fail?** Count errors and non-success answers, and check outputs
   are right, not merely present. A refusal is fast. Check the envelope
   first: HTTP 200 with empty `content`, `stop_reason: "refusal"`,
   `{"ok": false}`. A script that does not count failures gets the count
   added before its number is used.
5. **Does it repeat?** At least five runs a side, **alternated** (A, B, A, B)
   so warm-up, cache state, thermal drift and whatever else the box is doing
   favour neither. All of one arm and then all of the other is confounded
   with order, however many runs it has. Report the median and the range.
6. **Does it matter?** Beside any per-step figure, measure the path the owner
   waits on — time to first word, a whole turn, a whole thread — and give the
   step as a share of it. **Throughput is wall clock**: the server's
   per-request rates leave out queue wait.
7. **Did it happen at all?** Confirm the work ran inside what was timed. Ask
   the server what it served (`served_model` from `scripts/served-props.sh`;
   a bare `GET /props` on the router is a placeholder), that the tokens were
   generated, the rows written, the tool called. And prove the check can
   fail: run it once against a side you know is wrong. A gate that compared a
   whole probe line when only its last field varied passed everything.

For an eval or an experiment the same seven hold, with three additions: did
every run attempt the task (a run that never reached it is not a failure of
the arm); does the gap hold across seeds and across models; and is a rate
over an empty denominator reported as none rather than as zero.

## The report

- Lead with the verdict: faster, slower, no measurable difference, or
  inconclusive.
- Give the number with its unit, the run count, the range and the limiter.
  The form, with made-up figures:
  "prompt processing 410 → 1,180 tok/s, median of 5 alternated runs a side,
  range 1,150–1,210 after, bound by the GPU".
- **Inconclusive** when a difference is claimed and the limiter is not named,
  when a side ran untuned, or when questions 4 or 7 could not be checked.
  Say which.
- A figure goes into a doc, a pull request or a memory only with the command
  that produced it.

The questions are adapted from the `benchmark-checklist` skill in pstack
(<https://github.com/cursor/plugins/tree/main/pstack>, MIT).
