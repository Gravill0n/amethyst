"""Amethyst's helper: answers the app on stdin and stdout, one JSON object per line.

Every Archipelago program loads this file, so nothing else is imported before `serve`.
All use of Universal Tracker is here, written for its version 0.3.9.
"""
from worlds.LauncherComponents import Component, Type, components

YAML_LIMIT = 1 << 20
DETAIL_LIMIT = 1000


class Failed(Exception):
    """A slot has no logic: the `why` and `detail` of `failed`."""

    def __init__(self, why, detail=None):
        super().__init__(why)
        self.why = why
        self.detail = detail


def serve(*_args):
    import json
    import os
    import sys
    import threading
    import time
    import traceback
    from queue import SimpleQueue

    from Utils import __version__

    # Our own copy of stdout: anything a world prints goes to stderr instead.
    out = os.fdopen(os.dup(1), "w", encoding="utf-8")
    os.dup2(2, 1)

    def say(message):
        print(json.dumps(message), file=out, flush=True)

    lines = SimpleQueue()
    ended = threading.Event()

    def read():
        for line in sys.stdin.buffer:
            lines.put(line)
        ended.set()
        lines.put(b"")
        # Normally the launcher has ended before this, and removed its temp files.
        time.sleep(2)
        os._exit(1)

    threading.Thread(target=read, daemon=True).start()

    try:
        from worlds.tracker import UT_VERSION as tracker
    except ImportError:
        tracker = None
    say({"op": "hello", "versions": {"archipelago": __version__, "tracker": tracker}})

    cores = {}
    while (line := lines.get()) and not ended.is_set():
        try:
            message = json.loads(line)
            slot = message["slot"]
            answer = {"load": load, "update": update}[message["op"]]
        except Exception as error:
            print("Amethyst Helper: ignored a message:", repr(error), file=sys.stderr)
            continue
        try:
            say({"slot": slot, **answer(cores, message)})
        except (Exception, SystemExit) as error:
            if isinstance(error, Failed):
                why, detail = error.why, error.detail
            else:
                why, detail = "crash", traceback.format_exc()
            failed = {"op": "failed", "slot": slot, "why": why}
            if detail:
                failed["detail"] = detail[-DETAIL_LIMIT:]
            say(failed)


def load(cores, message):
    import logging

    import worlds.tracker.TrackerCore as ut
    from worlds import AutoWorldRegister, failed_world_loads

    cores.pop(message["slot"], None)
    game = message["game"]
    world = AutoWorldRegister.world_types.get(game)
    if world is None:
        raise Failed("no_apworld", failed_world_loads.get(game))
    # The tracker itself fails on these.
    if getattr(world, "disable_ut", False):
        raise Failed("disabled")

    ut.mystery_argparse = seeded_args
    # Shared by all cores and compared by slot data only: a new YAML would be ignored.
    ut.TrackerCore.cached_multiworlds.clear()
    ut.TrackerCore.cached_slot_data.clear()
    core = ut.TrackerCore(logging.getLogger("Amethyst Helper"), False, False)
    core.set_slot_params(game, message["number"], message["name"], message["team"])
    # The user's settings for the tracker's own window must not change the logic: this one and
    # `hide_excluded` below.
    core.enforce_deferred_connections = ut.DeferredEntranceMode.default

    from_slot_data = getattr(world, "ut_can_gen_without_yaml", False)
    digest = None if from_slot_data else prepare_yaml(message)
    try:
        if not from_slot_data:
            core.player_folder_override = message["yaml_dir"]
            core.run_generator()
        core.initalize_tracker_core(world, message["slot_data"])
    except Exception:
        # The tracker can fail while it reports an earlier error.
        if not core.gen_error:
            raise
    if core.get_current_world() is None or core.gen_error:
        raise Failed("generator", core.gen_error)
    core.hide_excluded = False
    cores[message["slot"]] = core

    regions = {}
    for location in core.multiworld.get_locations(core.player_id):
        if isinstance(location.address, int) and location.parent_region:
            regions.setdefault(location.parent_region.name, []).append(location.address)
    return {
        "op": "loaded",
        "world_version": world.world_version.as_simple_string(),
        "regions": regions,
        "yaml_digest": digest,
        "restores_options": from_slot_data or callable(getattr(world, "interpret_slot_data", None)),
    }


def update(cores, message):
    from NetUtils import NetworkItem

    core = cores[message["slot"]]
    core.set_missing_locations(set(message["locations"]))
    core.set_items_received([NetworkItem(*item) for item in message["items"]])
    state = core.updateTracker().state
    return {
        "op": "logic",
        "rev": message["rev"],
        "in_logic": sorted(set(core.locations_available)),
        "goal": bool(core.multiworld.completion_condition[core.player_id](state)),
    }


def seeded_args():
    """The generator's arguments with a fixed seed: else what a world or a YAML leaves to chance
    changes at each start."""
    from Generate import mystery_argparse

    args = mystery_argparse()
    args.seed = 1
    return args


def prepare_yaml(message):
    """Leaves the slot's YAML alone in `yaml_dir`, because the tracker generates every file it finds,
    and returns its digest. It is the picked file, else the copy already there, else the one in `Players`.
    """
    import glob
    import hashlib
    import os

    from Utils import user_path

    copy = os.path.join(message["yaml_dir"], "slot.yaml")
    picked = message.get("yaml")
    found = set()
    if picked:
        found = matching(picked, message)
        if len(found) > 1:
            raise Failed("bad_yaml", "several")
    elif not os.path.exists(copy):
        for path in glob.iglob(os.path.join(glob.escape(user_path("Players")), "*")):
            try:
                found |= matching(path, message)
            except Failed:
                pass
        if len(found) != 1:
            raise Failed("needs_yaml", "several" if found else None)
    for text in found:
        # The generator skips names that start with a dot.
        new = os.path.join(message["yaml_dir"], ".new")
        try:
            os.makedirs(message["yaml_dir"], exist_ok=True)
            with open(new, "wb") as file:
                file.write(text)
                file.flush()
                os.fsync(file.fileno())
            os.replace(new, copy)
        except OSError:
            raise Failed("bad_yaml", "not_saved") from None
    with open(copy, "rb") as file:
        return hashlib.sha256(file.read()).hexdigest()


def matching(path, message):
    """The documents of a YAML file that are for this slot, each as the text of a file of its own, with
    the slot's exact name and game."""
    import os

    import yaml
    from Utils import parse_yamls

    # Opening a pipe would wait for its writer.
    if not os.path.isfile(path):
        raise Failed("bad_yaml", "unreadable")
    try:
        with open(path, "rb") as file:
            text = file.read(YAML_LIMIT + 1)
    except OSError:
        raise Failed("bad_yaml", "unreadable") from None
    if len(text) > YAML_LIMIT:
        raise Failed("bad_yaml", "too_large")
    try:
        documents = list(parse_yamls(text.decode("utf-8-sig")))
    except Exception:
        raise Failed("bad_yaml", "unreadable") from None

    # The generator formats the name again.
    name = message["name"].replace("%", "%%").replace("{", "{{").replace("}", "}}")
    detail = "wrong_name"
    found = set()
    for document in documents:
        if not isinstance(document, dict):
            continue
        # As the generator does for a document without a name.
        names = choices(document.get("name") or os.path.splitext(os.path.basename(path))[0])
        if not any(names_slot(pattern, message) for pattern in names):
            continue
        if message["game"] not in choices(document.get("game")):
            detail = "wrong_game"
            continue
        document.pop("quantity", None)
        document |= {"name": name, "game": message["game"]}
        found.add(yaml.safe_dump(document, allow_unicode=True, sort_keys=False).encode())
    if not found:
        raise Failed("bad_yaml", detail)
    return found


def choices(value):
    """What the generator may pick for `value`: one value, a list, or a weight for each."""
    if isinstance(value, dict):
        return [choice for choice, weight in value.items() if weight]
    return value if isinstance(value, list) else [value]


def names_slot(pattern, message):
    """Whether the generator can name this slot from `pattern`, which may hold `{number}` or `{player}`."""
    from collections import Counter

    from Generate import handle_name

    if not isinstance(pattern, str):
        return False
    # `{number}` counts the players with the same pattern so far. More than 1000 is not a real room.
    player = message["number"]
    try:
        return any(
            handle_name(pattern, player, Counter({pattern.lower(): before})) == message["name"]
            for before in range(min(player, 1000))
        )
    except Exception:
        return False


components.append(Component("Amethyst Helper", func=serve, component_type=Type.HIDDEN, cli=True))
