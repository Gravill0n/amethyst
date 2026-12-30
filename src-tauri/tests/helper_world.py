"""Invented games for `real_helper.rs`, zipped into its scratch worlds folder."""
from dataclasses import dataclass

from BaseClasses import Item, ItemClassification, Location, Region
from Options import PerGameCommonOptions, Range
from worlds.AutoWorld import World


ITEMS = {"Key": 1, "Bomb": 2}
CHECKS = {"Door": 1, "Chest": 2}


class Base(World):
    def create_item(self, name):
        return Item(name, ItemClassification.progression, ITEMS[name], self.player)

    def add_room(self, name, checks):
        room = Region(name, self.player, self.multiworld)
        room.locations = [Location(self.player, c, CHECKS[c], room) for c in checks]
        self.multiworld.regions.append(room)


class Tiny(Base):
    """Needs no YAML. The Key opens the chest and is the goal, the Bomb breaks its rule."""
    game = "Amethyst Tiny"
    item_name_to_id = ITEMS
    location_name_to_id = CHECKS
    ut_can_gen_without_yaml = True

    @staticmethod
    def interpret_slot_data(slot_data):
        if slot_data.get("unread"):
            raise ValueError("the slot data is broken")
        return {"slot_data": slot_data}

    def generate_early(self):
        slot_data = self.multiworld.re_gen_passthrough[self.game]["slot_data"]
        while slot_data.get("endless"):
            pass
        if slot_data.get("broken"):
            raise ValueError("the options are broken")
        if slot_data.get("refused"):
            from worlds.tracker import TrackerException
            raise TrackerException(message="the options are refused")
        if slot_data.get("exits"):
            raise SystemExit(3)

    def create_regions(self):
        self.add_room("Menu", ["Door", "Chest"])

    def set_rules(self):
        self.get_location("Chest").access_rule = self.chest
        self.multiworld.completion_condition[self.player] = lambda state: state.has("Key", self.player)

    def chest(self, state):
        if state.has("Bomb", self.player):
            raise ValueError("the rule is broken")
        return state.has("Key", self.player)


class Chests(Range):
    range_start = 1
    range_end = 999


@dataclass
class RoomOptions(PerGameCommonOptions):
    chests: Chests


class Yaml(Base):
    """Needs a YAML. Its only region is named after the option."""
    game = "Amethyst Yaml"
    item_name_to_id = ITEMS
    location_name_to_id = CHECKS
    options_dataclass = RoomOptions

    def create_regions(self):
        self.add_room("Menu", [])
        self.add_room(f"Room {self.options.chests.value}", ["Door"])


class Restored(Yaml):
    """Needs a YAML, then is generated again for the slot data."""
    game = "Amethyst Restored"
    item_name_to_id = ITEMS
    location_name_to_id = CHECKS

    def interpret_slot_data(self, slot_data):
        if slot_data.get("unread"):
            raise ValueError("the slot data is broken")
        return slot_data


class Disabled(Base):
    game = "Amethyst Disabled"
    item_name_to_id = ITEMS
    location_name_to_id = CHECKS
    disable_ut = True
