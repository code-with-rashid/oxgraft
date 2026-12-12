#!/bin/sh
# Prints the release fingerprint of the data in data/: a checksum of the files
# and the total amount in cents.
set -eu
cd "$(dirname "$0")"
crc=$(cat data/customers.csv data/orders.csv data/refunds.csv | cksum | awk '{print $1}')
cents=$(awk -F, 'FNR > 1 { split($2, p, "."); total += p[1] * 100 + p[2] } END { print total }' data/*.csv)
echo "fp-$crc-$cents"
