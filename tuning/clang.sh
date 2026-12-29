#!/bin/sh
# Clang 19 for packaging/windows/build-x64.sh, with whole-program optimisation, guided by a recording of what the
# engine runs most (engine.profdata). README.md tells how that was made.
here=$(dirname "$(realpath "$0")")
for a in "$@"; do
  if [ "$a" = -c ]; then
    exec clang-19 "$@" -flto=thin -fprofile-use="$here/engine.profdata" -Wno-profile-instr-unprofiled -Wno-profile-instr-out-of-date
  fi
done
exec clang-19 "$@" -Wl,-Xlink=-opt:lldltojobs=4 -Wl,-Xlink=-opt:lldlto=3
