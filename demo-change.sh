#!/bin/sh
# Changes `factorial` after ./demo.sh: a new body, the same name.
# Nothing is edited or deleted. The old function stays and still runs.
set -eu

DEVON=${DEVON:-target/debug/devon}
STORE=${DEVON_STORE:-.devon/db}
devon() { "$DEVON" --store "$STORE" "$@"; }
node() { devon add-node "$1"; }
hash() { devon deps "$1" --depth 0 | cut -d' ' -f1; }

old=$(hash factorial)

# Something that uses the old function by its hash: six = factorial(3).
three=$(node '{"kind": "Int", "value": 3}')
call=$(node "{\"kind\": \"Call\", \"inputs\": [\"$old\", \"$three\"]}")
devon name six "$call"

# The new body multiplies the other way round: (step + 1) * value.
# These nodes are in the store already, so they get the same hashes.
p0=$(node '{"kind": "Param", "depth": 0, "index": 0, "type": "Int"}')
p1=$(node '{"kind": "Param", "depth": 0, "index": 1, "type": "Int"}')
one=$(node '{"kind": "Int", "value": 1}')
int1=$(node '{"kind": "Signature", "params": ["Int"], "result": "Int"}')
int2=$(node '{"kind": "Signature", "params": ["Int", "Int"], "result": "Int"}')
next=$(node "{\"kind\": \"Add\", \"inputs\": [\"$p1\", \"$one\"]}")
body=$(node "{\"kind\": \"Mul\", \"inputs\": [\"$next\", \"$p0\"]}")
step=$(node "{\"kind\": \"Fn\", \"inputs\": [\"$int2\", \"$body\"]}")
loop=$(node "{\"kind\": \"Loop\", \"inputs\": [\"$p0\", \"$one\", \"$step\"]}")
new=$(node "{\"kind\": \"Fn\", \"inputs\": [\"$int1\", \"$loop\"]}")

echo "Preview of the change:"
devon replace "$old" "$new"

devon name factorial "$new" --params n
echo "old = $old"
echo "new = $(hash factorial)"
echo "new factorial(5) = $(devon run factorial 5)"
echo "old factorial(5) = $(devon run "$old" 5)"
echo "six = $(devon run six)"
echo "Still using the old function:"
devon dependents "$old"
