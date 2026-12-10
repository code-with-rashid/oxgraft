"""Monthly report helpers."""
import json

LIMIT = 100


def load(path):
    with open(path) as f:
        return json.load(f)


def legacy_total(rows):
    # Deprecated: use total().
    s = 0
    for r in rows:
        s += r["amount"]
    return s


def total(rows):
    return sum(r["amount"] for r in rows)


def top(rows, n=LIMIT):
    return sorted(rows, key=lambda r: r["amount"], reverse=True)[:n]
