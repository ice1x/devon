#!/bin/sh
# One price rule, written once, run in the interpreter, Python, Go and
# TypeScript. Every run prints the same cents.
# Use: cargo build && ./demo-money.sh
# It needs python3, go and node. It is safe to run again.
set -eu

DEVON=${DEVON:-target/debug/devon}
STORE=${DEVON_STORE:-.devon/db}
devon() { "$DEVON" --store "$STORE" "$@"; }

# The total of `count` items at the `net` price, with `tax` on top,
# rounded to cents. A half cent goes to the even cent (half_even).
file=$(mktemp)
echo 'fn total(net: Decimal, count: Int, tax: Decimal) -> Money = Round[2, half_even](Money[EUR](net * ToDecimal(count)) * (Decimal[1] + tax))' > "$file"
devon add "$file" > /dev/null
rm "$file"

for case in "19.99 3 0.19" "0.125 1 0" "0.135 1 0"; do
    line="total $case:"
    for target in interpreter python go typescript; do
        if [ "$target" = interpreter ]; then
            result=$(devon run total $case)
        else
            result=$(devon run --target "$target" total $case)
        fi
        line="$line $target $result,"
    done
    echo "${line%,}"
done
