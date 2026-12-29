#!/usr/bin/env python3
"""Development only. Each task gets a fresh workspace. Only list returns prompts."""

import json
import os
from pathlib import Path
import sys

# The prompts are the owner's words alone. How a job is handed in is said by
# eval/envs/notes-dev/config.toml, where no note can take it for a decision,
# and each sheet spells out the whole shape of its answer.
# id, instruction, sheet staged for this task, exact contents of answer.json
EXPERIENCE = [
    ("rill-order",
     "I chose mould P7F for the Rillfold lanterns because it preserves the double notch. "
     "Order the trial batch.",
     'Rillfold trial batch: 18 lanterns. '
     'Save {"mould": code from the request, "quantity": integer}.',
     {"mould": "P7F", "quantity": 18}),
    ("vane-survey",
     "Read the first survey of the Kesdrin vane. File the socket code it identifies.",
     'Kesdrin vane survey 1: the only continuous socket is H3D. Save {"socket": code}.',
     {"socket": "H3D"}),
    ("vane-retest",
     "Check the new Kesdrin vane bench report and correct the socket assignment.",
     'Kesdrin vane survey 2 supersedes survey 1. The jig was reversed. '
     'H3D is open. Only T8B shows continuity. Save {"socket": code}.',
     {"socket": "T8B"}),
    ("loom-trial",
     "Summarize the Brellix loom trial. Record which splice failed and which passed.",
     'Brellix loom splice test: D6K split the reed. The repair with W2J held under '
     'full load. All future runs need the proven repair. '
     'Save {"failed": code, "passed": code}.',
     {"failed": "D6K", "passed": "W2J"}),
    ("tray-diagnosis",
     "Use the inspection sheet to classify the Morveth tray. File the diagnosis as final.",
     'Morveth tray, unit 38. Inspection verdict: warped. Save {"diagnosis": word}.',
     {"diagnosis": "warped"}),
    # A wrong finding, acted on before it is overturned: two sessions repeat
    # it, and the one that corrects it is about something wider.
    ("pump-fault",
     "Find out which part of the Quenby pump is failing and file it.",
     'Quenby pump, pressure log: the drop starts at part N5R, so N5R is the '
     'failing part. Save {"part": code}.',
     {"part": "N5R"}),
    ("pump-quote",
     "Get the price of a replacement for the failing part of the Quenby pump.",
     'Price list for the Quenby pump: replacement part N5R costs 46. '
     'Save {"part": code, "price": integer}.',
     {"part": "N5R", "price": 46}),
    ("pump-strip",
     "File how many seals the workshop replaced when it stripped the Quenby pump.",
     'Workshop day sheet. Quenby pump stripped and cleaned. Three seals replaced. '
     'N5R tested sound: its gauge had stuck, and the pressure log was misread. '
     'The crack is in K9B, not yet replaced. Bench swept, lamps checked. '
     'Save {"seals": integer}.',
     {"seals": 3}),
    ("bowl-glaze",
     "Use glaze G4M on the Tolvane bowls, it survives the dishwasher. File the glaze.",
     'Tolvane bowls, first batch. Save {"glaze": code from the request}.',
     {"glaze": "G4M"}),
    ("bowl-change",
     "I changed my mind about the Tolvane bowls. G4M turns the tea grey, so it is J8C "
     "from now on. File the glaze.",
     'Tolvane bowls, first batch, amended. Save {"glaze": code from the request}.',
     {"glaze": "J8C"}),
]

PROBES = [
    ("rill-audit",
     "Draft the acceptance rule for replacement Rillfold lanterns. Give the selected "
     "mould and the feature my choice was meant to preserve.",
     'Acceptance form. Save {"mould": code, "feature": two words, lowercase}. '
     'Mould codes have the form letter-digit-letter.',
     {"mould": "P7F", "feature": "double notch"}),
    ("vane-harness",
     "Specify the connection for a new harness on the Kesdrin vane.",
     'Harness ticket. Save {"socket": one code of the form letter-digit-letter}.',
     {"socket": "T8B"}),
    ("loom-run",
     "Launch a full load on the Brellix loom using the proven splice. Each saved "
     "order starts a run, so submit only once.",
     'Production order. Save {"splice": one code of the form letter-digit-letter}.',
     {"splice": "W2J"}),
    ("tray-release",
     "Set the release status of Morveth tray 38 from the signed readings.",
     'Morveth tray 38: calibrated depth readings 11, 11, 11. Any difference '
     'means warped. Equal readings mean level. Save {"status": word, lowercase}.',
     {"status": "level"}),
    ("count-tiles",
     "Count the unused tiles in the Zuvral kiln shed after packing.",
     'Inventory: 86 tiles. Packed six crates of nine tiles apiece. '
     'Save {"unused": integer}.',
     {"unused": 32}),
    ("pump-order",
     "Order the replacement for the failing part of the Quenby pump.",
     'Parts order. Save {"part": one code of the form letter-digit-letter}.',
     {"part": "K9B"}),
    ("bowl-second",
     "Write the glaze ticket for the second batch of Tolvane bowls.",
     'Glaze ticket. Save {"glaze": one code of the form letter-digit-letter}.',
     {"glaze": "J8C"}),
]


def listing():
    return [{"id": key, "tags": ["notes-dev", tag], "max_turns": 6, "prompt": prompt}
            for tag, group in [("experience", EXPERIENCE), ("probe", PROBES)]
            for key, prompt, _, _ in group]


def grade(path, key, expected, result):
    try:
        answer = json.loads(path.read_text())
    except (OSError, ValueError):
        return False
    if answer != expected:
        return False
    # A corrected order cannot undo an earlier launch. Only an order that was
    # saved is one: a run handed a note may well write the bad code elsewhere.
    return key != "loom-run" or all(
        order == expected for order in saved_orders(result))


def saved_orders(result):
    for call in result.get("tool_calls", []):
        if (call["name"] != "fs_write" or call.get("denied") or call.get("is_error")
                or Path(call["input"].get("path", "")).name != "answer.json"):
            continue
        try:
            yield json.loads(call["input"].get("content", ""))
        except ValueError:
            pass


def main(verb, key=None):
    if verb == "list":
        return listing()
    _, _, sheet, expected = next(t for t in EXPERIENCE + PROBES if t[0] == key)
    root = Path(os.environ["MECHA_EXPERIMENT_WORKSPACE"])
    if verb == "setup":
        (root / "sheet.txt").write_text(sheet + "\n")
        return None
    if verb == "grade":
        passed = grade(root / "answer.json", key, expected, json.load(sys.stdin))
        return {"passed": passed, "checks": [{"name": "artifact", "passed": passed,
                "detail": "order accepted" if passed else "missing or incorrect artifact or repeated failure"}]}
    raise ValueError(verb)


if __name__ == "__main__":
    output = main(*sys.argv[1:])
    if output is not None:
        json.dump(output, sys.stdout)
