"""Amethyst's helper: answers the app on stdin and stdout, one JSON object per line.

Every Archipelago program loads this file, so nothing else is imported before `serve`.
"""
from worlds.LauncherComponents import Component, Type, components


def serve(*_args):
    import json
    import os
    import sys

    from Utils import __version__

    # Our own copy of stdout: anything a world prints goes to stderr instead.
    out = os.fdopen(os.dup(1), "w", encoding="utf-8")
    os.dup2(2, 1)

    try:
        from worlds.tracker import UT_VERSION as tracker
    except ImportError:
        tracker = None
    hello = {"op": "hello", "versions": {"archipelago": __version__, "tracker": tracker}}
    print(json.dumps(hello), file=out, flush=True)

    # Returning ends the launcher, which removes its temp files.
    for _ in sys.stdin:
        pass


components.append(Component("Amethyst Helper", func=serve, component_type=Type.HIDDEN, cli=True))
