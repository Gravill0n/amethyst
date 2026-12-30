"""Stands in for Archipelago in the tests of `helper.rs`. Every line it reads is added to the file in
argv[1], and "end" when it ends by itself. A slot's game picks how it behaves:
- "No World" fails to load, and "No Yaml" too without a YAML.
- "Fails Once" fails its update with one item.
- "Noisy" says wrong things before each right answer.
- "Hangs" gets no answer without a YAML.
- "Dies 1 4" kills the helper at the slot's first and fourth lines, counted over all processes.
- Any other has a check in logic for each item, and its goal at three items.

A slot's YAML holds a number of further checks in logic, which is its digest too, and is kept like the
real helper does. "bad <detail>" is refused, and "hangs" gets no answer.

argv[2], if any, picks how the whole helper behaves:
- "broken" ends before hello.
- "silent" never says hello.
- "deaf" never reads.
- "stubborn" stays after the end of stdin, with a child that has its pipes too.
- "0.6.9" says that this is Archipelago's version.
"""
import json
import os
import signal
import sys
import time

log = open(sys.argv[1], "ab", buffering=0)
mode = sys.argv[2] if len(sys.argv) > 2 else None
games = {}
yamls = {}


def prepare_yaml(message):
    """Keeps the picked file, if any, or says why not. The slot's YAML is then in `yamls`."""
    copy = os.path.join(message["yaml_dir"], "slot.yaml")
    if picked := message.get("yaml"):
        try:
            with open(picked, encoding="utf-8") as file:
                text = file.read()
        except OSError:
            return "unreadable"
        if text == "hangs":
            time.sleep(60)
        if text.startswith("bad "):
            return text.removeprefix("bad ")
        os.makedirs(message["yaml_dir"], exist_ok=True)
        with open(copy, "w", encoding="utf-8") as file:
            file.write(text)
    if os.path.exists(copy):
        with open(copy, encoding="utf-8") as file:
            yamls[message["slot"]] = file.read()
    return None


def say(message):
    print(json.dumps(message), flush=True)


if mode == "broken":
    sys.exit("x" * 200000 + "\nno fuse here\n")
if mode == "silent":
    time.sleep(60)
if mode == "stubborn" and os.fork() == 0:
    time.sleep(60)
    os._exit(0)
sys.stdout.buffer.write(b'Loading worlds...\n\xff\xfe\n[]\n{"op": "hello"}\n')
say({"op": "hello", "versions": {"archipelago": mode if mode == "0.6.9" else "0.6.8", "tracker": "0.3.9"}})
if mode == "deaf":
    time.sleep(60)

for line in sys.stdin.buffer:
    log.write(line)
    message = json.loads(line)
    slot = message["slot"]
    game = games.setdefault(slot, message.get("game"))
    refused = prepare_yaml(message) if message["op"] == "load" else None
    if game == "Hangs" and slot not in yamls and not refused:
        time.sleep(60)
    if game.startswith("Dies "):
        with open(sys.argv[1], encoding="utf-8") as lines:
            count = sum(json.loads(line)["slot"] == slot for line in lines)
            if str(count) in game.split():
                os.kill(os.getpid(), signal.SIGKILL)
    if message["op"] == "load":
        answer = {
            "op": "loaded",
            "slot": slot,
            "world_version": "1.2.3",
            "regions": {"Cave": [1, 2], "Town": [3]},
            "yaml_digest": yamls.get(slot),
            "restores_options": True,
        }
    else:
        items = len(message["items"])
        answer = {
            "op": "logic",
            "slot": slot,
            "rev": message["rev"],
            "in_logic": message["locations"][:items + int(yamls.get(slot, 0))],
            "goal": items == 3,
        }
        if game == "Fails Once" and items == 1:
            answer = {"op": "failed", "slot": slot, "why": "crash", "detail": "Traceback"}
    if game == "No World":
        answer = {"op": "failed", "slot": slot, "why": "no_apworld"}
    if game == "No Yaml" and slot not in yamls:
        answer = {"op": "failed", "slot": slot, "why": "needs_yaml", "detail": "several"}
    if refused:
        answer = {"op": "failed", "slot": slot, "why": "bad_yaml", "detail": refused}
    if game == "Noisy":
        wrong = {"op": "logic", "slot": slot, "rev": message.get("rev"), "in_logic": [9], "goal": True}
        say({**wrong, "in_logic": "all"})
        say({**wrong, "in_logic": [2**70]})
        say({**wrong, "rev": [99, 0]})
        say({**wrong, "slot": "Nobody"})
        say({"op": "failed", "slot": "Nobody", "why": "crash"})
        say({"op": "failed", "slot": slot, "why": "bored"})
        say({**wrong, "padding": "x" * (5 << 20)})
        print("x" * 200000, file=sys.stderr, flush=True)
        print(json.dumps(answer)[:-1])
        print('{"a":' * 100000)
    say(answer)

if mode == "stubborn":
    time.sleep(60)
time.sleep(0.2)
log.write(b'{"op": "end", "slot": "-"}\n')
