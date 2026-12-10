Tidy up `report.py`:

1. Add `import os` on the line after `import json`.
2. Change `LIMIT` from 100 to 50.
3. Delete the deprecated `legacy_total` function entirely.
4. Add a function `count(rows)` at the end of the file that returns the
   number of rows.

Leave `load`, `total` and `top` exactly as they are.
