#!/usr/bin/env python3
"""Every interleaving of the model-switch handshake, checked.

`python3 scripts/test_hold_model.py` runs the checks.
`python3 scripts/test_hold_model.py --trace NAME` prints a scenario's shortest
failing schedule, step by step (`--list` names them). Standard library only.

**Why this exists.** `mecha-core/src/hold.rs` promises that a run is answered
by one model from start to finish: a switch waits until no run holds the
router, and a run that starts meanwhile waits for the switch. The contenders
are separate processes that share only files, so the promise rests on the
*order* of their file operations, and a unit test runs one order. This walks
all of them, for a small number of runs and switches, and prints the shortest
schedule that breaks a rule.

**What is modelled.** One step here is one read or one write of the shared
directory there. Two are several system calls taken as one — `Holds::live`
and `withdraw_all_switches` each walk the directory — and that loses
nothing: a hold written after `live`'s walk is still caught, because the
switch file was linked before the walk and the run reads it after writing.

| here | there |
|---|---|
| a run writes its hold, then reads the switch file | `Holds::try_hold` |
| a run that saw a switch drops its hold and waits | `Holds::hold_when_clear` |
| a switch links its file if none exists | `Holds::begin_switch` |
| a switch reads "still mine?", then reads the holds | `wait_for_runs` (`mecha model use`) |
| the last "still mine?" before anything changes | the `still_pending` ensure in `use_` |
| a finished switch reads "still mine?", then removes | `Drop for Switching` |
| cancel sees a switch file, then removes it | `Holds::withdraw_all_switches` (`mecha model cancel-switch`) |

**What is not.** A process that dies (the pid sweep in `live` and `pending`, and
so a switch file left behind by nobody),
`--now` and "switch now" (which cut runs off by the owner's ruling, so they
break the first rule on purpose), unreadable files, more than one router,
and more than one `cancel-switch` in a schedule. The switch here is
`mecha model use`; `engine_gate::take_switch` and `setup_engine` share
`begin_switch` and the wait, and differ after it.
A pass covers the model at these sizes; it is not a proof about the code.

**Keeping it in step.** Nothing here reads the Rust: this is a hand-kept
copy, and a reorder there leaves it green and wrong. A finding closed in
`hold.rs` is closed here by hand too. Last read against `hold.rs` and
`mecha-cli/src/commands/model.rs` at commit 06e9952c1. A change to the order
of file operations in any function the table names needs the matching step
here changed, and the scenarios run again.
"""
import sys
import unittest
from collections import deque
from dataclasses import dataclass
from typing import NamedTuple, Optional


@dataclass(frozen=True)
class Model:
    runs: int = 2
    switches: int = 1
    cancel: bool = False
    # A deliberately broken run, to show the first rule can fail: it reads
    # the switch file and only then writes its hold.
    run_reads_first: bool = False
    # One change the code does not have, to ask whether it would close the
    # findings: cancel leaves a switch alone from its last check until its
    # file is gone, **and checks and removes in one step**. The one step is
    # the whole result: split into a look and a removal, all three findings
    # return. No such operation exists in the code today.
    #
    # **This is stronger than honouring the `.past` marker as `use_` writes
    # it today.** A plain `mecha model use` writes that marker only once
    # the router has accepted the load, so the window from the last check
    # to that moment has no marker in it. The other two switch-makers
    # (`engine_gate::take_switch`, `setup_engine`) do write it straight
    # after their wait. `request_now` and the chip read it; the cancel
    # path does not — `withdraw_all_switches` deletes it unread.
    cancel_honours_past: bool = False


class State(NamedTuple):
    holds: frozenset  # runs whose hold file exists
    switch: int  # whose switch file exists; 0 is none
    run: tuple  # each run's place in its code
    sw: tuple  # each switch's place in its code
    cancel: str
    clobbered: str = ""  # set once a switch has removed another's file


def start(m: Model) -> State:
    return State(frozenset(), 0, ("idle",) * m.runs, ("idle",) * m.switches,
                 "idle" if m.cancel else "done")


def put(t: tuple, i: int, v: str) -> tuple:
    return t[:i] + (v,) + t[i + 1:]


def steps(m: Model, s: State):
    """Every step some process can take from `s`: (what happened, the state after)."""
    for i, at in enumerate(s.run):
        r, who = i + 1, f"run {i + 1}"
        if at == "idle" and m.run_reads_first:
            if s.switch:
                yield f"{who} reads the switch file: one is pending, so it waits", \
                    s._replace(run=put(s.run, i, "waiting"))
            else:
                yield f"{who} reads the switch file: none pending", \
                    s._replace(run=put(s.run, i, "clear"))
        elif at == "idle":
            yield f"{who} writes its hold file", \
                s._replace(holds=s.holds | {r}, run=put(s.run, i, "written"))
        elif at == "clear":
            yield f"{who} writes its hold file and starts", \
                s._replace(holds=s.holds | {r}, run=put(s.run, i, "running"))
        elif at == "written" and s.switch:
            yield f"{who} reads the switch file: one is pending, so it yields", \
                s._replace(run=put(s.run, i, "yielding"))
        elif at == "written":
            yield f"{who} reads the switch file: none pending, so it starts", \
                s._replace(run=put(s.run, i, "running"))
        elif at == "yielding":
            yield f"{who} drops its hold file and waits for the switch", \
                s._replace(holds=s.holds - {r}, run=put(s.run, i, "waiting"))
        elif at == "waiting" and not s.switch:
            yield f"{who} sees the switch file gone and tries again", \
                s._replace(run=put(s.run, i, "idle"))
        elif at == "running":
            yield f"{who} finishes and drops its hold file", \
                s._replace(holds=s.holds - {r}, run=put(s.run, i, "done"))

    for i, at in enumerate(s.sw):
        k, who = i + 1, f"switch {chr(65 + i)}"
        mine = s.switch == k
        if at == "idle" and s.switch:
            yield f"{who} finds a switch already pending and is refused", \
                s._replace(sw=put(s.sw, i, "done"))
        elif at == "idle":
            yield f"{who} links its switch file into place", \
                s._replace(switch=k, sw=put(s.sw, i, "waiting"))
        elif at == "waiting" and mine:
            yield f"{who} reads the switch file: still its own", \
                s._replace(sw=put(s.sw, i, "looking"))
        elif at == "waiting":
            yield f"{who} reads the switch file: withdrawn, so it stops", \
                s._replace(sw=put(s.sw, i, "done"))
        elif at == "looking" and s.holds:
            yield f"{who} reads the holds: {len(s.holds)} live, so it keeps waiting", \
                s._replace(sw=put(s.sw, i, "waiting"))
        elif at == "looking":
            yield f"{who} reads the holds: none, so the wait is over", \
                s._replace(sw=put(s.sw, i, "last-check"))
        elif at == "last-check" and mine:
            yield f"{who} makes its last check: the switch file is still its own", \
                s._replace(sw=put(s.sw, i, "go"))
        elif at == "last-check":
            yield f"{who} makes its last check: withdrawn, so it stops", \
                s._replace(sw=put(s.sw, i, "done"))
        elif at == "go":
            yield f"{who} starts replacing the model", \
                s._replace(sw=put(s.sw, i, "loading"))
        elif at == "loading":
            yield f"{who} has loaded its model", \
                s._replace(sw=put(s.sw, i, "dropping"))
        elif at == "dropping" and mine:
            yield f"{who}, finishing, reads the switch file: still its own", \
                s._replace(sw=put(s.sw, i, "removing"))
        elif at == "dropping":
            yield f"{who}, finishing, reads the switch file: not its own, and leaves it", \
                s._replace(sw=put(s.sw, i, "done"))
        elif at == "removing":
            whose = "" if mine else f" (by now it is switch {chr(64 + s.switch)}'s)" if s.switch else " (already gone)"
            took = "" if mine or not s.switch else f"{who} removed switch {chr(64 + s.switch)}'s file"
            yield f"{who} removes the switch file{whose}", \
                s._replace(switch=0, sw=put(s.sw, i, "done"), clobbered=s.clobbered or took)

    committed = any(at in ("go", "loading", "dropping", "removing") for at in s.sw)
    if s.cancel == "idle" and s.switch and m.cancel_honours_past:
        # One step, or the look and the removal straddle the last check and
        # the change closes nothing.
        if not committed:
            yield "cancel-switch removes the switch file, no switch being past its last check", \
                s._replace(switch=0, cancel="done")
    elif s.cancel == "idle" and s.switch:
        yield "cancel-switch sees a switch file", s._replace(cancel="removing")
    elif s.cancel == "removing":
        whose = f" (switch {chr(64 + s.switch)}'s)" if s.switch else " (already gone)"
        yield f"cancel-switch removes the switch file{whose}", s._replace(switch=0, cancel="done")


def one_model_per_run(s: State) -> Optional[str]:
    """No run is under way while a switch replaces the model."""
    running = [i + 1 for i, at in enumerate(s.run) if at == "running"]
    loading = [chr(65 + i) for i, at in enumerate(s.sw) if at == "loading"]
    if running and loading:
        return f"run {running[0]} is under way while switch {loading[0]} replaces the model"
    return None


def one_switch_at_a_time(s: State) -> Optional[str]:
    """Two switches never replace the model at once."""
    loading = [chr(65 + i) for i, at in enumerate(s.sw) if at == "loading"]
    if len(loading) > 1:
        return f"switches {' and '.join(loading)} are both replacing the model"
    return None


def a_switch_removes_only_its_own_file(s: State) -> Optional[str]:
    """A finishing switch never removes another switch's file."""
    return s.clobbered or None


RULES = (one_model_per_run, one_switch_at_a_time, a_switch_removes_only_its_own_file)


def check(m: Model, rules=RULES):
    """Walk every reachable state, shortest schedules first.

    Returns `(states seen, None)` when every rule holds everywhere, or
    `(states seen, (what broke, the steps that got there))` for the first —
    and so a shortest — schedule that breaks one.
    """
    first = start(m)
    came_from = {first: None}
    queue = deque([first])
    while queue:
        s = queue.popleft()
        for rule in rules:
            broke = rule(s)
            if broke:
                trace = []
                while came_from[s] is not None:
                    s, what = came_from[s]
                    trace.append(what)
                return len(came_from), (broke, trace[::-1])
        for what, after in steps(m, s):
            if after not in came_from:
                came_from[after] = (s, what)
                queue.append(after)
    return len(came_from), None


# name -> (the model, whether every rule is expected to hold)
SCENARIOS = {
    "handshake": (Model(runs=2, switches=1), True),
    "two-switches": (Model(runs=2, switches=2), True),
    "broken-run": (Model(runs=1, switches=1, run_reads_first=True), False),
    "cancel": (Model(runs=1, switches=1, cancel=True), False),
    "two-switches-cancel": (Model(runs=1, switches=2, cancel=True), False),
    "cancel-guarded": (Model(runs=2, switches=2, cancel=True, cancel_honours_past=True), True),
}


class Handshake(unittest.TestCase):
    def holds(self, name):
        self.assertTrue(SCENARIOS[name][1], f"{name} is listed as expected to break")
        _, broke = check(SCENARIOS[name][0])
        self.assertIsNone(broke, broke and "\n".join([broke[0], *broke[1]]))

    def breaks(self, name, rule, *must_include):
        # The named rule alone: with every rule walked, the first to break
        # ends the walk and a later one is never reached.
        self.assertFalse(SCENARIOS[name][1], f"{name} is listed as expected to hold")
        _, broke = check(SCENARIOS[name][0], (rule,))
        self.assertIsNotNone(broke, f"{name}: every rule held, and one was expected to break")
        what, trace = broke
        self.assertIsNotNone(rule(replay(SCENARIOS[name][0], trace)), what)
        for step in must_include:
            self.assertTrue(any(step in t for t in trace), f"{step!r} not in:\n" + "\n".join(trace))
        return trace

    def test_write_then_read_keeps_runs_and_a_switch_apart(self):
        self.holds("handshake")

    def test_a_second_switch_changes_nothing(self):
        self.holds("two-switches")

    def test_the_check_can_fail(self):
        """Read-then-write, the order the handshake forbids, is caught."""
        self.breaks("broken-run", one_model_per_run, "reads the switch file: none pending")

    def test_finding_a_cancel_after_the_last_check_releases_runs_into_the_swap(self):
        """**A finding about the code as it stands**, pinned so it is not lost.

        `cancel-switch` after a switch's last `still_pending` check removes
        the file while the model is being replaced, and a waiting run then
        starts. When the code closes this, this test fails: move the scenario
        to the ones expected to hold.
        """
        trace = self.breaks("cancel", one_model_per_run,
                            "makes its last check", "cancel-switch removes the switch file")
        self.assertLess(
            next(i for i, t in enumerate(trace) if "last check" in t),
            next(i for i, t in enumerate(trace) if "cancel-switch removes" in t))

    def test_finding_a_cancel_after_the_last_check_lets_a_second_switch_load_beside_it(self):
        """**A third finding**, from the review of #1077, and the worst.

        With the first switch past its last check and loading,
        `cancel-switch` removes its file; a second `mecha model use` then
        links its own, waits on an empty holds directory, and loads beside
        the first: two loads on one router at once. `Switching`'s doc
        comment describes this as the failure its identity check ended.
        """
        trace = self.breaks("two-switches-cancel", one_switch_at_a_time,
                            "cancel-switch removes the switch file",
                            "switch B starts replacing the model")
        self.assertLessEqual(len(trace), 12)

    def test_finding_a_finished_switch_can_remove_the_next_ones_file(self):
        """**A second finding.**

        `Drop for Switching` reads "still mine?" and then removes by path.
        A cancel and a new switch between the two leave the new switch's
        file deleted by the old one. The window is two system calls wide.
        """
        self.breaks("two-switches-cancel", a_switch_removes_only_its_own_file,
                    "by now it is switch")

    def test_a_cancel_that_checks_and_removes_in_one_step_closes_all_three(self):
        """**About a cancel that does not exist yet**, not about
        `withdraw_all_switches`.

        What holds is a cancel that leaves a switch alone from its last
        check until its file is gone *and* whose check and removal are one
        operation — a removal by the switch's identity, say, with the
        identity in the file's name. Read a marker and then `remove_file`,
        and the look and the removal straddle the last check: all three
        findings come back one step longer (review of #1077, measured
        there). So a fix has to be judged by modelling its own steps here,
        not by this scenario being green.
        """
        self.holds("cancel-guarded")


def replay(m: Model, trace) -> State:
    s = start(m)
    for want in trace:
        s = next(after for what, after in steps(m, s) if what == want)
    return s


def main(argv):
    if "--list" in argv:
        for name, (m, ok) in SCENARIOS.items():
            print(f"{name}\t{'expected to hold' if ok else 'expected to break'}\t{m}")
        return 0
    if "--trace" in argv:
        name = argv[argv.index("--trace") + 1:][:1]
        if not name or name[0] not in SCENARIOS:
            print(f"no such scenario; one of: {', '.join(SCENARIOS)}", file=sys.stderr)
            return 2
        model, expected_to_hold = SCENARIOS[name[0]]
        # Each rule on its own, so one breaking early does not hide another.
        held = True
        for rule in RULES:
            seen, broke = check(model, (rule,))
            if broke is None:
                print(f"{name[0]}: \"{rule.__doc__}\" holds in all {seen} reachable states")
                continue
            held = False
            print(f"{name[0]}: {broke[0]} ({seen} states seen)")
            for n, step in enumerate(broke[1], 1):
                print(f"{n:3}. {step}")
        # Non-zero only for a surprise: a pinned finding printing its
        # schedule is the answer asked for, not a failure.
        return 0 if held == expected_to_hold else 1
    unittest.main()


if __name__ == "__main__":
    sys.exit(main(sys.argv))
