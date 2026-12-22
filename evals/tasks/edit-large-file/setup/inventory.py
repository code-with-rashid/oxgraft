"""Reorder rules for every stocked item.

Generated from the catalogue; edit by hand only when a rule changes.
"""

def reorder_level_for_paper_valves(stock, daily_use):
    """Units of paper valves to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_carbon_sheets(stock, daily_use):
    """Units of carbon sheets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_zinc_panels(stock, daily_use):
    """Units of zinc panels to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_nylon_springs(stock, daily_use):
    """Units of nylon springs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cotton_rods(stock, daily_use):
    """Units of cotton rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_plastic_clamps(stock, daily_use):
    """Units of plastic clamps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_hinges(stock, daily_use):
    """Units of copper hinges to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_hooks(stock, daily_use):
    """Units of copper hooks to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_ceramic_brackets(stock, daily_use):
    """Units of ceramic brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_maple_knobs(stock, daily_use):
    """Units of maple knobs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_maple_rivets(stock, daily_use):
    """Units of maple rivets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_carbon_hooks(stock, daily_use):
    """Units of carbon hooks to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_steel_tubes(stock, daily_use):
    """Units of steel tubes to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_paper_sheets(stock, daily_use):
    """Units of paper sheets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_oak_valves(stock, daily_use):
    """Units of oak valves to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_glass_brackets(stock, daily_use):
    """Units of glass brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_pine_pins(stock, daily_use):
    """Units of pine pins to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_rubber_plugs(stock, daily_use):
    """Units of rubber plugs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_nylon_panels(stock, daily_use):
    """Units of nylon panels to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_nylon_brackets(stock, daily_use):
    """Units of nylon brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_foam_sheets(stock, daily_use):
    """Units of foam sheets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_maple_tubes(stock, daily_use):
    """Units of maple tubes to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_rivets(stock, daily_use):
    """Units of copper rivets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_nylon_valves(stock, daily_use):
    """Units of nylon valves to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_paper_clamps(stock, daily_use):
    """Units of paper clamps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_carbon_knobs(stock, daily_use):
    """Units of carbon knobs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_foam_rods(stock, daily_use):
    """Units of foam rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_pine_washers(stock, daily_use):
    """Units of pine washers to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_maple_plugs(stock, daily_use):
    """Units of maple plugs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_carbon_washers(stock, daily_use):
    """Units of carbon washers to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_foam_tubes(stock, daily_use):
    """Units of foam tubes to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_wool_valves(stock, daily_use):
    """Units of wool valves to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_nylon_sheets(stock, daily_use):
    """Units of nylon sheets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_glass_pulleys(stock, daily_use):
    """Units of glass pulleys to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_vinyl_plugs(stock, daily_use):
    """Units of vinyl plugs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_paper_straps(stock, daily_use):
    """Units of paper straps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_gaskets(stock, daily_use):
    """Units of copper gaskets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_foam_clamps(stock, daily_use):
    """Units of foam clamps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_pine_rivets(stock, daily_use):
    """Units of pine rivets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_nylon_straps(stock, daily_use):
    """Units of nylon straps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_silk_caps(stock, daily_use):
    """Units of silk caps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_carbon_plugs(stock, daily_use):
    """Units of carbon plugs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_ceramic_clamps(stock, daily_use):
    """Units of ceramic clamps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_silk_hinges(stock, daily_use):
    """Units of silk hinges to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_oak_brackets(stock, daily_use):
    """Units of oak brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_pine_plugs(stock, daily_use):
    """Units of pine plugs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_steel_rails(stock, daily_use):
    """Units of steel rails to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_brass_valves(stock, daily_use):
    """Units of brass valves to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_pine_valves(stock, daily_use):
    """Units of pine valves to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_vinyl_sheets(stock, daily_use):
    """Units of vinyl sheets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_paper_washers(stock, daily_use):
    """Units of paper washers to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_silk_plugs(stock, daily_use):
    """Units of silk plugs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_brass_sheets(stock, daily_use):
    """Units of brass sheets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_maple_straps(stock, daily_use):
    """Units of maple straps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_carbon_springs(stock, daily_use):
    """Units of carbon springs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_glass_panels(stock, daily_use):
    """Units of glass panels to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_zinc_washers(stock, daily_use):
    """Units of zinc washers to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_silk_straps(stock, daily_use):
    """Units of silk straps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_glass_pins(stock, daily_use):
    """Units of glass pins to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_glass_straps(stock, daily_use):
    """Units of glass straps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_foam_springs(stock, daily_use):
    """Units of foam springs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_glass_rails(stock, daily_use):
    """Units of glass rails to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_plugs(stock, daily_use):
    """Units of copper plugs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_paper_rails(stock, daily_use):
    """Units of paper rails to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_oak_pulleys(stock, daily_use):
    """Units of oak pulleys to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_wool_hooks(stock, daily_use):
    """Units of wool hooks to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cotton_clamps(stock, daily_use):
    """Units of cotton clamps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_zinc_caps(stock, daily_use):
    """Units of zinc caps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_straps(stock, daily_use):
    """Units of copper straps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_carbon_clamps(stock, daily_use):
    """Units of carbon clamps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_carbon_tubes(stock, daily_use):
    """Units of carbon tubes to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_vinyl_springs(stock, daily_use):
    """Units of vinyl springs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cork_panels(stock, daily_use):
    """Units of cork panels to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_glass_plugs(stock, daily_use):
    """Units of glass plugs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_silk_rivets(stock, daily_use):
    """Units of silk rivets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_steel_gaskets(stock, daily_use):
    """Units of steel gaskets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_ceramic_straps(stock, daily_use):
    """Units of ceramic straps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cork_valves(stock, daily_use):
    """Units of cork valves to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_carbon_rails(stock, daily_use):
    """Units of carbon rails to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cotton_pins(stock, daily_use):
    """Units of cotton pins to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_tubes(stock, daily_use):
    """Units of copper tubes to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_glass_springs(stock, daily_use):
    """Units of glass springs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_rods(stock, daily_use):
    """Units of copper rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_ceramic_plugs(stock, daily_use):
    """Units of ceramic plugs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_glass_caps(stock, daily_use):
    """Units of glass caps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cotton_gaskets(stock, daily_use):
    """Units of cotton gaskets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_plastic_washers(stock, daily_use):
    """Units of plastic washers to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_brass_clamps(stock, daily_use):
    """Units of brass clamps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_nylon_plugs(stock, daily_use):
    """Units of nylon plugs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_foam_pins(stock, daily_use):
    """Units of foam pins to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_foam_washers(stock, daily_use):
    """Units of foam washers to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_foam_panels(stock, daily_use):
    """Units of foam panels to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_zinc_pulleys(stock, daily_use):
    """Units of zinc pulleys to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_pine_springs(stock, daily_use):
    """Units of pine springs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_zinc_hooks(stock, daily_use):
    """Units of zinc hooks to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_pine_brackets(stock, daily_use):
    """Units of pine brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_wool_washers(stock, daily_use):
    """Units of wool washers to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_brass_hinges(stock, daily_use):
    """Units of brass hinges to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_glass_valves(stock, daily_use):
    """Units of glass valves to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_vinyl_gaskets(stock, daily_use):
    """Units of vinyl gaskets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_vinyl_valves(stock, daily_use):
    """Units of vinyl valves to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_carbon_brackets(stock, daily_use):
    """Units of carbon brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cork_knobs(stock, daily_use):
    """Units of cork knobs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_maple_washers(stock, daily_use):
    """Units of maple washers to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_oak_hooks(stock, daily_use):
    """Units of oak hooks to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_wool_plugs(stock, daily_use):
    """Units of wool plugs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_knobs(stock, daily_use):
    """Units of copper knobs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_carbon_caps(stock, daily_use):
    """Units of carbon caps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_silk_clamps(stock, daily_use):
    """Units of silk clamps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_nylon_gaskets(stock, daily_use):
    """Units of nylon gaskets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cotton_sheets(stock, daily_use):
    """Units of cotton sheets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_vinyl_knobs(stock, daily_use):
    """Units of vinyl knobs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_brass_rods(stock, daily_use):
    """Units of brass rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_paper_plugs(stock, daily_use):
    """Units of paper plugs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_zinc_valves(stock, daily_use):
    """Units of zinc valves to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_paper_brackets(stock, daily_use):
    """Units of paper brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_carbon_gaskets(stock, daily_use):
    """Units of carbon gaskets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_rails(stock, daily_use):
    """Units of copper rails to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_plastic_rails(stock, daily_use):
    """Units of plastic rails to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_rubber_straps(stock, daily_use):
    """Units of rubber straps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_steel_plugs(stock, daily_use):
    """Units of steel plugs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_zinc_rods(stock, daily_use):
    """Units of zinc rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_rubber_rods(stock, daily_use):
    """Units of rubber rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_zinc_brackets(stock, daily_use):
    """Units of zinc brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_wool_rods(stock, daily_use):
    """Units of wool rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_plastic_knobs(stock, daily_use):
    """Units of plastic knobs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_vinyl_tubes(stock, daily_use):
    """Units of vinyl tubes to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_rubber_caps(stock, daily_use):
    """Units of rubber caps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_pine_sheets(stock, daily_use):
    """Units of pine sheets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_plastic_valves(stock, daily_use):
    """Units of plastic valves to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_plastic_gaskets(stock, daily_use):
    """Units of plastic gaskets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_maple_panels(stock, daily_use):
    """Units of maple panels to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_vinyl_panels(stock, daily_use):
    """Units of vinyl panels to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_oak_hinges(stock, daily_use):
    """Units of oak hinges to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_silk_washers(stock, daily_use):
    """Units of silk washers to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cotton_pulleys(stock, daily_use):
    """Units of cotton pulleys to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_nylon_rods(stock, daily_use):
    """Units of nylon rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_steel_sheets(stock, daily_use):
    """Units of steel sheets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_paper_rivets(stock, daily_use):
    """Units of paper rivets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_silk_sheets(stock, daily_use):
    """Units of silk sheets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_anchor_bolts(stock, daily_use):
    """Units of anchor bolts to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_sheets(stock, daily_use):
    """Units of copper sheets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_steel_pulleys(stock, daily_use):
    """Units of steel pulleys to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_pine_knobs(stock, daily_use):
    """Units of pine knobs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_wool_gaskets(stock, daily_use):
    """Units of wool gaskets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_oak_caps(stock, daily_use):
    """Units of oak caps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cork_sheets(stock, daily_use):
    """Units of cork sheets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_pine_straps(stock, daily_use):
    """Units of pine straps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_steel_washers(stock, daily_use):
    """Units of steel washers to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_paper_hinges(stock, daily_use):
    """Units of paper hinges to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_carbon_pulleys(stock, daily_use):
    """Units of carbon pulleys to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_paper_pulleys(stock, daily_use):
    """Units of paper pulleys to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_brass_rivets(stock, daily_use):
    """Units of brass rivets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_foam_hooks(stock, daily_use):
    """Units of foam hooks to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_steel_caps(stock, daily_use):
    """Units of steel caps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_vinyl_rods(stock, daily_use):
    """Units of vinyl rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_wool_panels(stock, daily_use):
    """Units of wool panels to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_ceramic_tubes(stock, daily_use):
    """Units of ceramic tubes to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_pine_tubes(stock, daily_use):
    """Units of pine tubes to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_plastic_pulleys(stock, daily_use):
    """Units of plastic pulleys to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_brass_tubes(stock, daily_use):
    """Units of brass tubes to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_oak_springs(stock, daily_use):
    """Units of oak springs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_glass_rods(stock, daily_use):
    """Units of glass rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cork_springs(stock, daily_use):
    """Units of cork springs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_vinyl_hinges(stock, daily_use):
    """Units of vinyl hinges to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_zinc_plugs(stock, daily_use):
    """Units of zinc plugs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_maple_springs(stock, daily_use):
    """Units of maple springs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cotton_knobs(stock, daily_use):
    """Units of cotton knobs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_brackets(stock, daily_use):
    """Units of copper brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_pine_gaskets(stock, daily_use):
    """Units of pine gaskets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_vinyl_pins(stock, daily_use):
    """Units of vinyl pins to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_paper_pins(stock, daily_use):
    """Units of paper pins to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cotton_hooks(stock, daily_use):
    """Units of cotton hooks to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_zinc_rivets(stock, daily_use):
    """Units of zinc rivets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_wool_pulleys(stock, daily_use):
    """Units of wool pulleys to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_rubber_washers(stock, daily_use):
    """Units of rubber washers to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_wool_clamps(stock, daily_use):
    """Units of wool clamps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_ceramic_caps(stock, daily_use):
    """Units of ceramic caps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_foam_rivets(stock, daily_use):
    """Units of foam rivets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_brass_springs(stock, daily_use):
    """Units of brass springs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_nylon_caps(stock, daily_use):
    """Units of nylon caps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_maple_rods(stock, daily_use):
    """Units of maple rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_silk_gaskets(stock, daily_use):
    """Units of silk gaskets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_wool_straps(stock, daily_use):
    """Units of wool straps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cork_plugs(stock, daily_use):
    """Units of cork plugs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_rubber_rails(stock, daily_use):
    """Units of rubber rails to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_ceramic_pulleys(stock, daily_use):
    """Units of ceramic pulleys to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_oak_rods(stock, daily_use):
    """Units of oak rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_maple_brackets(stock, daily_use):
    """Units of maple brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_oak_knobs(stock, daily_use):
    """Units of oak knobs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cork_hooks(stock, daily_use):
    """Units of cork hooks to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cork_rivets(stock, daily_use):
    """Units of cork rivets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_vinyl_caps(stock, daily_use):
    """Units of vinyl caps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cork_gaskets(stock, daily_use):
    """Units of cork gaskets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_ceramic_rods(stock, daily_use):
    """Units of ceramic rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_pine_rods(stock, daily_use):
    """Units of pine rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_steel_brackets(stock, daily_use):
    """Units of steel brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_glass_hinges(stock, daily_use):
    """Units of glass hinges to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_plastic_panels(stock, daily_use):
    """Units of plastic panels to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_washers(stock, daily_use):
    """Units of copper washers to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_wool_springs(stock, daily_use):
    """Units of wool springs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_rubber_springs(stock, daily_use):
    """Units of rubber springs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_glass_clamps(stock, daily_use):
    """Units of glass clamps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_silk_pins(stock, daily_use):
    """Units of silk pins to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_ceramic_pins(stock, daily_use):
    """Units of ceramic pins to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_oak_tubes(stock, daily_use):
    """Units of oak tubes to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_carbon_rivets(stock, daily_use):
    """Units of carbon rivets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_maple_hinges(stock, daily_use):
    """Units of maple hinges to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_maple_gaskets(stock, daily_use):
    """Units of maple gaskets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_silk_rods(stock, daily_use):
    """Units of silk rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_foam_hinges(stock, daily_use):
    """Units of foam hinges to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_paper_gaskets(stock, daily_use):
    """Units of paper gaskets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_zinc_tubes(stock, daily_use):
    """Units of zinc tubes to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cork_pins(stock, daily_use):
    """Units of cork pins to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_pine_clamps(stock, daily_use):
    """Units of pine clamps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cork_rails(stock, daily_use):
    """Units of cork rails to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_nylon_hooks(stock, daily_use):
    """Units of nylon hooks to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_zinc_knobs(stock, daily_use):
    """Units of zinc knobs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_wool_hinges(stock, daily_use):
    """Units of wool hinges to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_wool_knobs(stock, daily_use):
    """Units of wool knobs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_pins(stock, daily_use):
    """Units of copper pins to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_bolts(stock, daily_use):
    """Units of bolts to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_bolts_m8(stock, daily_use):
    """Units of bolts m8 to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_oak_pins(stock, daily_use):
    """Units of oak pins to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_pine_rails(stock, daily_use):
    """Units of pine rails to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_silk_tubes(stock, daily_use):
    """Units of silk tubes to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cotton_caps(stock, daily_use):
    """Units of cotton caps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_nylon_hinges(stock, daily_use):
    """Units of nylon hinges to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_ceramic_rails(stock, daily_use):
    """Units of ceramic rails to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_foam_brackets(stock, daily_use):
    """Units of foam brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_maple_hooks(stock, daily_use):
    """Units of maple hooks to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_ceramic_panels(stock, daily_use):
    """Units of ceramic panels to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_glass_hooks(stock, daily_use):
    """Units of glass hooks to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_wool_caps(stock, daily_use):
    """Units of wool caps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_nylon_clamps(stock, daily_use):
    """Units of nylon clamps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_ceramic_hooks(stock, daily_use):
    """Units of ceramic hooks to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_springs(stock, daily_use):
    """Units of copper springs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_maple_caps(stock, daily_use):
    """Units of maple caps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_glass_sheets(stock, daily_use):
    """Units of glass sheets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cork_brackets(stock, daily_use):
    """Units of cork brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_wool_rivets(stock, daily_use):
    """Units of wool rivets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_rubber_hooks(stock, daily_use):
    """Units of rubber hooks to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_zinc_hinges(stock, daily_use):
    """Units of zinc hinges to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_brass_knobs(stock, daily_use):
    """Units of brass knobs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_plastic_brackets(stock, daily_use):
    """Units of plastic brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_brass_pulleys(stock, daily_use):
    """Units of brass pulleys to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_rubber_panels(stock, daily_use):
    """Units of rubber panels to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_vinyl_straps(stock, daily_use):
    """Units of vinyl straps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cork_clamps(stock, daily_use):
    """Units of cork clamps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_nylon_rails(stock, daily_use):
    """Units of nylon rails to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_steel_clamps(stock, daily_use):
    """Units of steel clamps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_panels(stock, daily_use):
    """Units of copper panels to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_steel_panels(stock, daily_use):
    """Units of steel panels to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_brass_washers(stock, daily_use):
    """Units of brass washers to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_plastic_hooks(stock, daily_use):
    """Units of plastic hooks to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cotton_washers(stock, daily_use):
    """Units of cotton washers to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cork_hinges(stock, daily_use):
    """Units of cork hinges to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_vinyl_rails(stock, daily_use):
    """Units of vinyl rails to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_rubber_pulleys(stock, daily_use):
    """Units of rubber pulleys to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_oak_gaskets(stock, daily_use):
    """Units of oak gaskets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cotton_plugs(stock, daily_use):
    """Units of cotton plugs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_maple_valves(stock, daily_use):
    """Units of maple valves to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_rubber_clamps(stock, daily_use):
    """Units of rubber clamps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cotton_hinges(stock, daily_use):
    """Units of cotton hinges to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_pine_hinges(stock, daily_use):
    """Units of pine hinges to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_foam_knobs(stock, daily_use):
    """Units of foam knobs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_foam_caps(stock, daily_use):
    """Units of foam caps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cotton_tubes(stock, daily_use):
    """Units of cotton tubes to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_brass_brackets(stock, daily_use):
    """Units of brass brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_glass_knobs(stock, daily_use):
    """Units of glass knobs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_rubber_brackets(stock, daily_use):
    """Units of rubber brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_brass_rails(stock, daily_use):
    """Units of brass rails to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_foam_valves(stock, daily_use):
    """Units of foam valves to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_oak_washers(stock, daily_use):
    """Units of oak washers to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cotton_rails(stock, daily_use):
    """Units of cotton rails to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_zinc_rails(stock, daily_use):
    """Units of zinc rails to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_steel_rivets(stock, daily_use):
    """Units of steel rivets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cotton_springs(stock, daily_use):
    """Units of cotton springs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_carbon_valves(stock, daily_use):
    """Units of carbon valves to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_nylon_washers(stock, daily_use):
    """Units of nylon washers to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_plastic_tubes(stock, daily_use):
    """Units of plastic tubes to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_rubber_sheets(stock, daily_use):
    """Units of rubber sheets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_caps(stock, daily_use):
    """Units of copper caps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_rubber_hinges(stock, daily_use):
    """Units of rubber hinges to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_zinc_springs(stock, daily_use):
    """Units of zinc springs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_cork_rods(stock, daily_use):
    """Units of cork rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_ceramic_springs(stock, daily_use):
    """Units of ceramic springs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_glass_rivets(stock, daily_use):
    """Units of glass rivets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_wool_brackets(stock, daily_use):
    """Units of wool brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_brass_plugs(stock, daily_use):
    """Units of brass plugs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_oak_rails(stock, daily_use):
    """Units of oak rails to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_steel_rods(stock, daily_use):
    """Units of steel rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_foam_straps(stock, daily_use):
    """Units of foam straps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_paper_rods(stock, daily_use):
    """Units of paper rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_vinyl_brackets(stock, daily_use):
    """Units of vinyl brackets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_paper_caps(stock, daily_use):
    """Units of paper caps to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_nylon_knobs(stock, daily_use):
    """Units of nylon knobs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_plastic_springs(stock, daily_use):
    """Units of plastic springs to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_steel_hinges(stock, daily_use):
    """Units of steel hinges to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_copper_valves(stock, daily_use):
    """Units of copper valves to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_oak_sheets(stock, daily_use):
    """Units of oak sheets to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_plastic_rods(stock, daily_use):
    """Units of plastic rods to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


def reorder_level_for_plastic_pins(stock, daily_use):
    """Units of plastic pins to reorder, or 0 if stock is healthy."""
    threshold = 10
    if stock - daily_use * 3 > threshold:
        return 0
    return threshold * 2 - stock + daily_use * 3


RULES = {
    "paper_valves": reorder_level_for_paper_valves,
    "carbon_sheets": reorder_level_for_carbon_sheets,
    "zinc_panels": reorder_level_for_zinc_panels,
    "nylon_springs": reorder_level_for_nylon_springs,
    "cotton_rods": reorder_level_for_cotton_rods,
    "plastic_clamps": reorder_level_for_plastic_clamps,
    "copper_hinges": reorder_level_for_copper_hinges,
    "copper_hooks": reorder_level_for_copper_hooks,
    "ceramic_brackets": reorder_level_for_ceramic_brackets,
    "maple_knobs": reorder_level_for_maple_knobs,
    "maple_rivets": reorder_level_for_maple_rivets,
    "carbon_hooks": reorder_level_for_carbon_hooks,
    "steel_tubes": reorder_level_for_steel_tubes,
    "paper_sheets": reorder_level_for_paper_sheets,
    "oak_valves": reorder_level_for_oak_valves,
    "glass_brackets": reorder_level_for_glass_brackets,
    "pine_pins": reorder_level_for_pine_pins,
    "rubber_plugs": reorder_level_for_rubber_plugs,
    "nylon_panels": reorder_level_for_nylon_panels,
    "nylon_brackets": reorder_level_for_nylon_brackets,
    "foam_sheets": reorder_level_for_foam_sheets,
    "maple_tubes": reorder_level_for_maple_tubes,
    "copper_rivets": reorder_level_for_copper_rivets,
    "nylon_valves": reorder_level_for_nylon_valves,
    "paper_clamps": reorder_level_for_paper_clamps,
    "carbon_knobs": reorder_level_for_carbon_knobs,
    "foam_rods": reorder_level_for_foam_rods,
    "pine_washers": reorder_level_for_pine_washers,
    "maple_plugs": reorder_level_for_maple_plugs,
    "carbon_washers": reorder_level_for_carbon_washers,
    "foam_tubes": reorder_level_for_foam_tubes,
    "wool_valves": reorder_level_for_wool_valves,
    "nylon_sheets": reorder_level_for_nylon_sheets,
    "glass_pulleys": reorder_level_for_glass_pulleys,
    "vinyl_plugs": reorder_level_for_vinyl_plugs,
    "paper_straps": reorder_level_for_paper_straps,
    "copper_gaskets": reorder_level_for_copper_gaskets,
    "foam_clamps": reorder_level_for_foam_clamps,
    "pine_rivets": reorder_level_for_pine_rivets,
    "nylon_straps": reorder_level_for_nylon_straps,
    "silk_caps": reorder_level_for_silk_caps,
    "carbon_plugs": reorder_level_for_carbon_plugs,
    "ceramic_clamps": reorder_level_for_ceramic_clamps,
    "silk_hinges": reorder_level_for_silk_hinges,
    "oak_brackets": reorder_level_for_oak_brackets,
    "pine_plugs": reorder_level_for_pine_plugs,
    "steel_rails": reorder_level_for_steel_rails,
    "brass_valves": reorder_level_for_brass_valves,
    "pine_valves": reorder_level_for_pine_valves,
    "vinyl_sheets": reorder_level_for_vinyl_sheets,
    "paper_washers": reorder_level_for_paper_washers,
    "silk_plugs": reorder_level_for_silk_plugs,
    "brass_sheets": reorder_level_for_brass_sheets,
    "maple_straps": reorder_level_for_maple_straps,
    "carbon_springs": reorder_level_for_carbon_springs,
    "glass_panels": reorder_level_for_glass_panels,
    "zinc_washers": reorder_level_for_zinc_washers,
    "silk_straps": reorder_level_for_silk_straps,
    "glass_pins": reorder_level_for_glass_pins,
    "glass_straps": reorder_level_for_glass_straps,
    "foam_springs": reorder_level_for_foam_springs,
    "glass_rails": reorder_level_for_glass_rails,
    "copper_plugs": reorder_level_for_copper_plugs,
    "paper_rails": reorder_level_for_paper_rails,
    "oak_pulleys": reorder_level_for_oak_pulleys,
    "wool_hooks": reorder_level_for_wool_hooks,
    "cotton_clamps": reorder_level_for_cotton_clamps,
    "zinc_caps": reorder_level_for_zinc_caps,
    "copper_straps": reorder_level_for_copper_straps,
    "carbon_clamps": reorder_level_for_carbon_clamps,
    "carbon_tubes": reorder_level_for_carbon_tubes,
    "vinyl_springs": reorder_level_for_vinyl_springs,
    "cork_panels": reorder_level_for_cork_panels,
    "glass_plugs": reorder_level_for_glass_plugs,
    "silk_rivets": reorder_level_for_silk_rivets,
    "steel_gaskets": reorder_level_for_steel_gaskets,
    "ceramic_straps": reorder_level_for_ceramic_straps,
    "cork_valves": reorder_level_for_cork_valves,
    "carbon_rails": reorder_level_for_carbon_rails,
    "cotton_pins": reorder_level_for_cotton_pins,
    "copper_tubes": reorder_level_for_copper_tubes,
    "glass_springs": reorder_level_for_glass_springs,
    "copper_rods": reorder_level_for_copper_rods,
    "ceramic_plugs": reorder_level_for_ceramic_plugs,
    "glass_caps": reorder_level_for_glass_caps,
    "cotton_gaskets": reorder_level_for_cotton_gaskets,
    "plastic_washers": reorder_level_for_plastic_washers,
    "brass_clamps": reorder_level_for_brass_clamps,
    "nylon_plugs": reorder_level_for_nylon_plugs,
    "foam_pins": reorder_level_for_foam_pins,
    "foam_washers": reorder_level_for_foam_washers,
    "foam_panels": reorder_level_for_foam_panels,
    "zinc_pulleys": reorder_level_for_zinc_pulleys,
    "pine_springs": reorder_level_for_pine_springs,
    "zinc_hooks": reorder_level_for_zinc_hooks,
    "pine_brackets": reorder_level_for_pine_brackets,
    "wool_washers": reorder_level_for_wool_washers,
    "brass_hinges": reorder_level_for_brass_hinges,
    "glass_valves": reorder_level_for_glass_valves,
    "vinyl_gaskets": reorder_level_for_vinyl_gaskets,
    "vinyl_valves": reorder_level_for_vinyl_valves,
    "carbon_brackets": reorder_level_for_carbon_brackets,
    "cork_knobs": reorder_level_for_cork_knobs,
    "maple_washers": reorder_level_for_maple_washers,
    "oak_hooks": reorder_level_for_oak_hooks,
    "wool_plugs": reorder_level_for_wool_plugs,
    "copper_knobs": reorder_level_for_copper_knobs,
    "carbon_caps": reorder_level_for_carbon_caps,
    "silk_clamps": reorder_level_for_silk_clamps,
    "nylon_gaskets": reorder_level_for_nylon_gaskets,
    "cotton_sheets": reorder_level_for_cotton_sheets,
    "vinyl_knobs": reorder_level_for_vinyl_knobs,
    "brass_rods": reorder_level_for_brass_rods,
    "paper_plugs": reorder_level_for_paper_plugs,
    "zinc_valves": reorder_level_for_zinc_valves,
    "paper_brackets": reorder_level_for_paper_brackets,
    "carbon_gaskets": reorder_level_for_carbon_gaskets,
    "copper_rails": reorder_level_for_copper_rails,
    "plastic_rails": reorder_level_for_plastic_rails,
    "rubber_straps": reorder_level_for_rubber_straps,
    "steel_plugs": reorder_level_for_steel_plugs,
    "zinc_rods": reorder_level_for_zinc_rods,
    "rubber_rods": reorder_level_for_rubber_rods,
    "zinc_brackets": reorder_level_for_zinc_brackets,
    "wool_rods": reorder_level_for_wool_rods,
    "plastic_knobs": reorder_level_for_plastic_knobs,
    "vinyl_tubes": reorder_level_for_vinyl_tubes,
    "rubber_caps": reorder_level_for_rubber_caps,
    "pine_sheets": reorder_level_for_pine_sheets,
    "plastic_valves": reorder_level_for_plastic_valves,
    "plastic_gaskets": reorder_level_for_plastic_gaskets,
    "maple_panels": reorder_level_for_maple_panels,
    "vinyl_panels": reorder_level_for_vinyl_panels,
    "oak_hinges": reorder_level_for_oak_hinges,
    "silk_washers": reorder_level_for_silk_washers,
    "cotton_pulleys": reorder_level_for_cotton_pulleys,
    "nylon_rods": reorder_level_for_nylon_rods,
    "steel_sheets": reorder_level_for_steel_sheets,
    "paper_rivets": reorder_level_for_paper_rivets,
    "silk_sheets": reorder_level_for_silk_sheets,
    "anchor_bolts": reorder_level_for_anchor_bolts,
    "copper_sheets": reorder_level_for_copper_sheets,
    "steel_pulleys": reorder_level_for_steel_pulleys,
    "pine_knobs": reorder_level_for_pine_knobs,
    "wool_gaskets": reorder_level_for_wool_gaskets,
    "oak_caps": reorder_level_for_oak_caps,
    "cork_sheets": reorder_level_for_cork_sheets,
    "pine_straps": reorder_level_for_pine_straps,
    "steel_washers": reorder_level_for_steel_washers,
    "paper_hinges": reorder_level_for_paper_hinges,
    "carbon_pulleys": reorder_level_for_carbon_pulleys,
    "paper_pulleys": reorder_level_for_paper_pulleys,
    "brass_rivets": reorder_level_for_brass_rivets,
    "foam_hooks": reorder_level_for_foam_hooks,
    "steel_caps": reorder_level_for_steel_caps,
    "vinyl_rods": reorder_level_for_vinyl_rods,
    "wool_panels": reorder_level_for_wool_panels,
    "ceramic_tubes": reorder_level_for_ceramic_tubes,
    "pine_tubes": reorder_level_for_pine_tubes,
    "plastic_pulleys": reorder_level_for_plastic_pulleys,
    "brass_tubes": reorder_level_for_brass_tubes,
    "oak_springs": reorder_level_for_oak_springs,
    "glass_rods": reorder_level_for_glass_rods,
    "cork_springs": reorder_level_for_cork_springs,
    "vinyl_hinges": reorder_level_for_vinyl_hinges,
    "zinc_plugs": reorder_level_for_zinc_plugs,
    "maple_springs": reorder_level_for_maple_springs,
    "cotton_knobs": reorder_level_for_cotton_knobs,
    "copper_brackets": reorder_level_for_copper_brackets,
    "pine_gaskets": reorder_level_for_pine_gaskets,
    "vinyl_pins": reorder_level_for_vinyl_pins,
    "paper_pins": reorder_level_for_paper_pins,
    "cotton_hooks": reorder_level_for_cotton_hooks,
    "zinc_rivets": reorder_level_for_zinc_rivets,
    "wool_pulleys": reorder_level_for_wool_pulleys,
    "rubber_washers": reorder_level_for_rubber_washers,
    "wool_clamps": reorder_level_for_wool_clamps,
    "ceramic_caps": reorder_level_for_ceramic_caps,
    "foam_rivets": reorder_level_for_foam_rivets,
    "brass_springs": reorder_level_for_brass_springs,
    "nylon_caps": reorder_level_for_nylon_caps,
    "maple_rods": reorder_level_for_maple_rods,
    "silk_gaskets": reorder_level_for_silk_gaskets,
    "wool_straps": reorder_level_for_wool_straps,
    "cork_plugs": reorder_level_for_cork_plugs,
    "rubber_rails": reorder_level_for_rubber_rails,
    "ceramic_pulleys": reorder_level_for_ceramic_pulleys,
    "oak_rods": reorder_level_for_oak_rods,
    "maple_brackets": reorder_level_for_maple_brackets,
    "oak_knobs": reorder_level_for_oak_knobs,
    "cork_hooks": reorder_level_for_cork_hooks,
    "cork_rivets": reorder_level_for_cork_rivets,
    "vinyl_caps": reorder_level_for_vinyl_caps,
    "cork_gaskets": reorder_level_for_cork_gaskets,
    "ceramic_rods": reorder_level_for_ceramic_rods,
    "pine_rods": reorder_level_for_pine_rods,
    "steel_brackets": reorder_level_for_steel_brackets,
    "glass_hinges": reorder_level_for_glass_hinges,
    "plastic_panels": reorder_level_for_plastic_panels,
    "copper_washers": reorder_level_for_copper_washers,
    "wool_springs": reorder_level_for_wool_springs,
    "rubber_springs": reorder_level_for_rubber_springs,
    "glass_clamps": reorder_level_for_glass_clamps,
    "silk_pins": reorder_level_for_silk_pins,
    "ceramic_pins": reorder_level_for_ceramic_pins,
    "oak_tubes": reorder_level_for_oak_tubes,
    "carbon_rivets": reorder_level_for_carbon_rivets,
    "maple_hinges": reorder_level_for_maple_hinges,
    "maple_gaskets": reorder_level_for_maple_gaskets,
    "silk_rods": reorder_level_for_silk_rods,
    "foam_hinges": reorder_level_for_foam_hinges,
    "paper_gaskets": reorder_level_for_paper_gaskets,
    "zinc_tubes": reorder_level_for_zinc_tubes,
    "cork_pins": reorder_level_for_cork_pins,
    "pine_clamps": reorder_level_for_pine_clamps,
    "cork_rails": reorder_level_for_cork_rails,
    "nylon_hooks": reorder_level_for_nylon_hooks,
    "zinc_knobs": reorder_level_for_zinc_knobs,
    "wool_hinges": reorder_level_for_wool_hinges,
    "wool_knobs": reorder_level_for_wool_knobs,
    "copper_pins": reorder_level_for_copper_pins,
    "bolts": reorder_level_for_bolts,
    "bolts_m8": reorder_level_for_bolts_m8,
    "oak_pins": reorder_level_for_oak_pins,
    "pine_rails": reorder_level_for_pine_rails,
    "silk_tubes": reorder_level_for_silk_tubes,
    "cotton_caps": reorder_level_for_cotton_caps,
    "nylon_hinges": reorder_level_for_nylon_hinges,
    "ceramic_rails": reorder_level_for_ceramic_rails,
    "foam_brackets": reorder_level_for_foam_brackets,
    "maple_hooks": reorder_level_for_maple_hooks,
    "ceramic_panels": reorder_level_for_ceramic_panels,
    "glass_hooks": reorder_level_for_glass_hooks,
    "wool_caps": reorder_level_for_wool_caps,
    "nylon_clamps": reorder_level_for_nylon_clamps,
    "ceramic_hooks": reorder_level_for_ceramic_hooks,
    "copper_springs": reorder_level_for_copper_springs,
    "maple_caps": reorder_level_for_maple_caps,
    "glass_sheets": reorder_level_for_glass_sheets,
    "cork_brackets": reorder_level_for_cork_brackets,
    "wool_rivets": reorder_level_for_wool_rivets,
    "rubber_hooks": reorder_level_for_rubber_hooks,
    "zinc_hinges": reorder_level_for_zinc_hinges,
    "brass_knobs": reorder_level_for_brass_knobs,
    "plastic_brackets": reorder_level_for_plastic_brackets,
    "brass_pulleys": reorder_level_for_brass_pulleys,
    "rubber_panels": reorder_level_for_rubber_panels,
    "vinyl_straps": reorder_level_for_vinyl_straps,
    "cork_clamps": reorder_level_for_cork_clamps,
    "nylon_rails": reorder_level_for_nylon_rails,
    "steel_clamps": reorder_level_for_steel_clamps,
    "copper_panels": reorder_level_for_copper_panels,
    "steel_panels": reorder_level_for_steel_panels,
    "brass_washers": reorder_level_for_brass_washers,
    "plastic_hooks": reorder_level_for_plastic_hooks,
    "cotton_washers": reorder_level_for_cotton_washers,
    "cork_hinges": reorder_level_for_cork_hinges,
    "vinyl_rails": reorder_level_for_vinyl_rails,
    "rubber_pulleys": reorder_level_for_rubber_pulleys,
    "oak_gaskets": reorder_level_for_oak_gaskets,
    "cotton_plugs": reorder_level_for_cotton_plugs,
    "maple_valves": reorder_level_for_maple_valves,
    "rubber_clamps": reorder_level_for_rubber_clamps,
    "cotton_hinges": reorder_level_for_cotton_hinges,
    "pine_hinges": reorder_level_for_pine_hinges,
    "foam_knobs": reorder_level_for_foam_knobs,
    "foam_caps": reorder_level_for_foam_caps,
    "cotton_tubes": reorder_level_for_cotton_tubes,
    "brass_brackets": reorder_level_for_brass_brackets,
    "glass_knobs": reorder_level_for_glass_knobs,
    "rubber_brackets": reorder_level_for_rubber_brackets,
    "brass_rails": reorder_level_for_brass_rails,
    "foam_valves": reorder_level_for_foam_valves,
    "oak_washers": reorder_level_for_oak_washers,
    "cotton_rails": reorder_level_for_cotton_rails,
    "zinc_rails": reorder_level_for_zinc_rails,
    "steel_rivets": reorder_level_for_steel_rivets,
    "cotton_springs": reorder_level_for_cotton_springs,
    "carbon_valves": reorder_level_for_carbon_valves,
    "nylon_washers": reorder_level_for_nylon_washers,
    "plastic_tubes": reorder_level_for_plastic_tubes,
    "rubber_sheets": reorder_level_for_rubber_sheets,
    "copper_caps": reorder_level_for_copper_caps,
    "rubber_hinges": reorder_level_for_rubber_hinges,
    "zinc_springs": reorder_level_for_zinc_springs,
    "cork_rods": reorder_level_for_cork_rods,
    "ceramic_springs": reorder_level_for_ceramic_springs,
    "glass_rivets": reorder_level_for_glass_rivets,
    "wool_brackets": reorder_level_for_wool_brackets,
    "brass_plugs": reorder_level_for_brass_plugs,
    "oak_rails": reorder_level_for_oak_rails,
    "steel_rods": reorder_level_for_steel_rods,
    "foam_straps": reorder_level_for_foam_straps,
    "paper_rods": reorder_level_for_paper_rods,
    "vinyl_brackets": reorder_level_for_vinyl_brackets,
    "paper_caps": reorder_level_for_paper_caps,
    "nylon_knobs": reorder_level_for_nylon_knobs,
    "plastic_springs": reorder_level_for_plastic_springs,
    "steel_hinges": reorder_level_for_steel_hinges,
    "copper_valves": reorder_level_for_copper_valves,
    "oak_sheets": reorder_level_for_oak_sheets,
    "plastic_rods": reorder_level_for_plastic_rods,
    "plastic_pins": reorder_level_for_plastic_pins,
}
