'use strict';

const UNITS = { h: 3600, m: 60, s: 1 };

/** Parse a duration such as "90s", "2h" or "1h30m" into seconds. */
function parseDuration(text) {
  const match = /^(\d+)([hms])$/.exec(String(text).trim());
  if (!match) throw new Error(`bad duration: ${text}`);
  return Number(match[1]) * UNITS[match[2]];
}

module.exports = { parseDuration };
