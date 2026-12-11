#!/bin/sh
# Downloads the optional real-hardware reference test suites.
# (Nothing is included in the repository by default.)
set -e
mkdir -p test-assets
cd test-assets
echo "SNES test ROMs live in various community suites; obtain them yourself."
echo "e.g. https://github.com/charcole/snes-tests or the PVSnesLib examples."
echo "Place .sfc files in test-assets/ and reference them from web/e2e/test.mjs."
