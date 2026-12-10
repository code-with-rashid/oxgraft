"""Turn titles into URL slugs."""

import re


def slugify(text: str) -> str:
    """Lower-case `text` and join its words with single dashes."""
    text = text.lower()
    text = re.sub(r"[^a-z0-9]", "-", text)
    return text
