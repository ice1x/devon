#!/bin/sh
# Builds the demo programs with the `devon` tool and runs them.
# Use: cargo build && ./demo.sh
# It is safe to run again: the same node always has the same hash.
set -eu

DEVON=${DEVON:-target/debug/devon}
STORE=${DEVON_STORE:-.devon/db}
devon() { "$DEVON" --store "$STORE" "$@"; }
node() { devon add-node "$1"; }

# Shared pieces. Parameter 0 and 1 of the nearest function, and two signatures.
p0=$(node '{"kind": "Param", "depth": 0, "index": 0, "type": "Int"}')
p1=$(node '{"kind": "Param", "depth": 0, "index": 1, "type": "Int"}')
one=$(node '{"kind": "Int", "value": 1}')
zero=$(node '{"kind": "Int", "value": 0}')
int1=$(node '{"kind": "Signature", "params": ["Int"], "result": "Int"}')
int2=$(node '{"kind": "Signature", "params": ["Int", "Int"], "result": "Int"}')

# add(a, b) = a + b
body=$(node "{\"kind\": \"Add\", \"inputs\": [\"$p0\", \"$p1\"]}")
add=$(node "{\"kind\": \"Fn\", \"inputs\": [\"$int2\", \"$body\"]}")
devon name add "$add" --params a,b

# max(a, b) = if a < b then b else a
less=$(node "{\"kind\": \"Less\", \"inputs\": [\"$p0\", \"$p1\"]}")
body=$(node "{\"kind\": \"If\", \"inputs\": [\"$less\", \"$p1\", \"$p0\"]}")
max=$(node "{\"kind\": \"Fn\", \"inputs\": [\"$int2\", \"$body\"]}")
devon name max "$max" --params a,b

# A loop body gets the value so far and the step number, from 0.
next=$(node "{\"kind\": \"Add\", \"inputs\": [\"$p1\", \"$one\"]}")

# factorial(n) = loop n times from 1: value * (step + 1)
body=$(node "{\"kind\": \"Mul\", \"inputs\": [\"$p0\", \"$next\"]}")
step=$(node "{\"kind\": \"Fn\", \"inputs\": [\"$int2\", \"$body\"]}")
loop=$(node "{\"kind\": \"Loop\", \"inputs\": [\"$p0\", \"$one\", \"$step\"]}")
factorial=$(node "{\"kind\": \"Fn\", \"inputs\": [\"$int1\", \"$loop\"]}")
devon name factorial "$factorial" --params n

# sum_to(n) = loop n times from 0: value + (step + 1)
body=$(node "{\"kind\": \"Add\", \"inputs\": [\"$p0\", \"$next\"]}")
step=$(node "{\"kind\": \"Fn\", \"inputs\": [\"$int2\", \"$body\"]}")
loop=$(node "{\"kind\": \"Loop\", \"inputs\": [\"$p0\", \"$zero\", \"$step\"]}")
sum_to=$(node "{\"kind\": \"Fn\", \"inputs\": [\"$int1\", \"$loop\"]}")
devon name sum_to "$sum_to" --params n

# A call is a node too: add(2, 3).
two=$(node '{"kind": "Int", "value": 2}')
three=$(node '{"kind": "Int", "value": 3}')
call=$(node "{\"kind\": \"Call\", \"inputs\": [\"add\", \"$two\", \"$three\"]}")
devon name five "$call"

echo "five = $(devon run five)"
echo "add(2, 3) = $(devon run add 2 3)"
echo "max(7, 4) = $(devon run max 7 4)"
echo "factorial(5) = $(devon run factorial 5)"
echo "sum_to(100) = $(devon run sum_to 100)"
