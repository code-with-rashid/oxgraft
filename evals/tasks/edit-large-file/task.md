In `inventory.py`, the function `reorder_level_for_bolts` uses a threshold of 10.
Change that threshold to 25.

Only that function changes. Other functions (including
`reorder_level_for_bolts_m8` and `reorder_level_for_anchor_bolts`) keep a
threshold of 10, and nothing else in the file may change.
