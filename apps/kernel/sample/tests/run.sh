#!/bin/sh
# Counts words in a small text and compares with what it should say.
set -e
got=$(printf 'The cat and the hat. The end.' | ./words | sort)
want=$(printf '1 and\n1 cat\n1 end\n1 hat\n3 the')
[ "$got" = "$want" ] && echo "ok: the counts are right" || { echo "not right:"; echo "$got"; exit 1; }
