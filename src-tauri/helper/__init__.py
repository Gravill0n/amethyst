"""Amethyst's helper: answers the app on stdin and stdout, one JSON object per line.

Every Archipelago program loads this file, so nothing else is imported before `serve`.
All use of Universal Tracker is here, written for its version 0.3.9.
"""
from worlds.LauncherComponents import Component, Type, components

YAML_LIMIT = 1 << 20
YAML_DEPTH = 100
# A slot's name has at most 16 characters, but the generator cuts a longer one.
NAME_LIMIT = 100
DETAIL_LIMIT = 1000

# The digest of each .apworld file already asked for.
digests = {}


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
        "world_version": version_of(world),
        "regions": regions,
        "yaml_digest": digest,
        "restores_options": from_slot_data or callable(getattr(world, "interpret_slot_data", None)),
    }


def version_of(world):
    """The world's version, then its file's digest if it has one: many worlds say no version, or forget to
    change it."""
    import hashlib

    version = world.world_version.as_simple_string()
    path = world.zip_path
    # For a world in a subfolder of its file, Archipelago gives a path inside the file.
    file = path and next((file for file in (path, *path.parents) if file.is_file()), None)
    if not file:
        return version
    if file not in digests:
        # ponytail: a file replaced after this process started gives the new digest for the old code,
        # until the next start.
        digests[file] = hashlib.sha256(file.read_bytes()).hexdigest()[:12]
    return f"{version}+{digests[file]}"


def update(cores, message):
    from NetUtils import NetworkItem

    core = cores[message["slot"]]
    core.set_missing_locations(set(message["locations"]))
    core.set_items_received([NetworkItem(*item) for item in message["items"]])
    try:
        state = core.updateTracker().state
    except Exception as error:
        # The tracker's own check of the items' IDs, a plain Exception: the room has another version of
        # the apworld.
        if type(error) is Exception and str(error).startswith("Your datapackage is incorrect"):
            raise Failed("generator", str(error)) from None
        raise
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
        text = text.decode("utf-8-sig")
        check_shape(text)
        documents = list(parse_yamls(text))
    except Exception:
        raise Failed("bad_yaml", "unreadable") from None

    # The generator formats the name again.
    name = message["name"].replace("%", "%%").replace("{", "{{").replace("}", "}}")
    found = set()
    others = []
    for document in documents:
        if not isinstance(document, dict):
            continue
        # As the generator does for a document without a name.
        names = choices(document.get("name") or os.path.splitext(os.path.basename(path))[0])
        if message["game"] not in choices(document.get("game")):
            others += names
            continue
        if not any(names_slot(pattern, message) for pattern in names):
            continue
        document.pop("quantity", None)
        document |= {"name": name, "game": message["game"]}
        found.add(yaml.safe_dump(document, allow_unicode=True, sort_keys=False).encode())
    if not found:
        wrong_game = any(names_slot(pattern, message) for pattern in others)
        raise Failed("bad_yaml", "wrong_game" if wrong_game else "wrong_name")
    return found


def check_shape(text):
    """Refuses a YAML text that is small but would kill or fill what reads it. The C loader recurses, and
    aliases of aliases can stand for any amount of data. Its events do neither."""
    import yaml

    sizes = {}
    # The anchor and the size so far of each collection around the event.
    around = []
    # The same parser as Archipelago's.
    for event in yaml.parse(text, Loader=getattr(yaml, "CSafeLoader", yaml.SafeLoader)):
        if isinstance(event, yaml.CollectionStartEvent):
            if len(around) == YAML_DEPTH:
                raise ValueError("too deep")
            around.append([event.anchor, 1])
            continue
        if isinstance(event, yaml.CollectionEndEvent):
            anchor, size = around.pop()
        elif isinstance(event, yaml.ScalarEvent):
            anchor, size = event.anchor, 1 + len(event.value)
        elif isinstance(event, yaml.AliasEvent):
            # None yet: it is inside what it stands for, or stands for nothing.
            anchor, size = None, sizes[event.anchor]
        else:
            continue
        # More than any file within YAML_LIMIT has without aliases.
        if size > 2 * YAML_LIMIT:
            raise ValueError("too large")
        if anchor:
            sizes[anchor] = size
        if around:
            around[-1][1] += size


def choices(value):
    """What the generator may pick for `value`: one value, a list, or a weight for each."""
    if isinstance(value, dict):
        return [choice for choice, weight in value.items() if weight]
    return value if isinstance(value, list) else [value]


def names_slot(pattern, message):
    """Whether the generator can name this slot from `pattern`, which may hold `{number}` or `{player}`."""
    from collections import Counter
    from string import Formatter

    from Generate import handle_name

    if not isinstance(pattern, str) or len(pattern) > NAME_LIMIT:
        return False
    # `{number}` counts the players with the same pattern so far. More than 1000 is not a real room.
    player = message["number"]
    try:
        # `{number:>1000000000}` would take as many bytes.
        if any(spec or conversion for _, _, spec, conversion in Formatter().parse(pattern)):
            return False
        return any(
            handle_name(pattern, player, Counter({pattern.lower(): before})) == message["name"]
            for before in range(min(player, 1000))
        )
    except Exception:
        return False


components.append(Component("Amethyst Helper", func=serve, component_type=Type.HIDDEN, cli=True))
