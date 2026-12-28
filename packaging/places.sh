#!/bin/sh
# Makes data/places.tsv: towns of 5,000 people or more (not parts of towns, PPLX) from GeoNames (cities5000, CC BY 4.0,
# https://www.geonames.org), one a line: name, latitude, longitude, country code (ISO 3166-1), population.
# Apertiph finds the nearest one to a picture's GPS position. Downloads one file (about 6 MB).
set -e
cd "$(dirname "$0")/.."
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
curl -sSf -A "Apertiph-build" -o "$tmp/c.zip" https://download.geonames.org/export/dump/cities5000.zip
unzip -q -o "$tmp/c.zip" -d "$tmp"
{
    printf '# Towns from GeoNames (https://www.geonames.org), CC BY 4.0: name, lat, lon, country, population\n'
    awk -F'\t' '$8 != "PPLX" { printf "%s\t%.4f\t%.4f\t%s\t%d\n", $2, $5, $6, $9, $15 }' "$tmp/cities5000.txt"
} >data/places.tsv
wc -l data/places.tsv
