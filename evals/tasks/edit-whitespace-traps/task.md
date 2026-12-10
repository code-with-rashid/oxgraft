Two small changes, and nothing else:

1. In `client.py`, change the timeout in the `Client.connect` method from 30 to
   60. The module-level `connect` function keeps a timeout of 30.
2. In the `Makefile`, make the `test` target run `python3 -m unittest -v`
   instead of `python3 -m unittest`.

Keep every other line byte-for-byte as it is, including indentation and any
trailing spaces.
