"""Stands in for Archipelago in the tests of `helper.rs`. Every line it reads is added to the file in
argv[1]. A slot's game picks how it behaves:
- "No World" fails to load.
- "Fails Once" fails its update with one item.
- "Noisy" says wrong things before each right answer.
- Any other has a check in logic for each item, and its goal at three items.
"""
import json
import sys

log = open(sys.argv[1], "ab", buffering=0)
games = {}


def say(message):
    print(json.dumps(message), flush=True)


sys.stdout.buffer.write(b'Loading worlds...\n\xff\xfe\n[]\n{"op": "hello"}\n')
say({"op": "hello", "versions": {"archipelago": "0.6.8", "tracker": "0.3.9"}})

for line in sys.stdin.buffer:
    log.write(line)
    message = json.loads(line)
    slot = message["slot"]
    game = games.setdefault(slot, message.get("game"))
    if message["op"] == "load":
        answer = {
            "op": "loaded",
            "slot": slot,
            "world_version": "1.2.3",
            "regions": {"Cave": [1, 2], "Town": [3]},
            "yaml_digest": None,
            "restores_options": True,
        }
    else:
        items = len(message["items"])
        answer = {
            "op": "logic",
            "slot": slot,
            "rev": message["rev"],
            "in_logic": message["locations"][:items],
            "goal": items == 3,
        }
        if game == "Fails Once" and items == 1:
            answer = {"op": "failed", "slot": slot, "why": "crash", "detail": "Traceback"}
    if game == "No World":
        answer = {"op": "failed", "slot": slot, "why": "no_apworld"}
    if game == "Noisy":
        wrong = {"op": "logic", "slot": slot, "rev": message.get("rev"), "in_logic": [9], "goal": True}
        say({**wrong, "in_logic": "all"})
        say({**wrong, "in_logic": [2**70]})
        say({**wrong, "rev": [99, 0]})
        say({**wrong, "slot": "Nobody"})
        say({"op": "failed", "slot": "Nobody", "why": "crash"})
        say({"op": "failed", "slot": slot, "why": "bored"})
        say({**wrong, "padding": "x" * (5 << 20)})
        print(json.dumps(answer)[:-1])
        print('{"a":' * 100000)
    say(answer)
