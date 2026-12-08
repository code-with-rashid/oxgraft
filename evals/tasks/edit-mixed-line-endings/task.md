In `settings.ini`, change `timeout` in the `[network]` section from 30 to 45.
The `[cache]` and `[plugins]` sections keep a timeout of 30.

The file mixes line endings: the sections written by the Windows installer
end their lines with CRLF, the `[plugins]` section appended on Linux uses LF.
Keep every line's ending exactly as it is and change nothing else.
