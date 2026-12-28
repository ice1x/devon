# Devon

A language where a program is a graph of pure nodes. Each node is found by the hash of its content, like in Unison. The runtime is written in Rust.

This file is the only source of truth for the design and the tasks. Code rules are in [CLAUDE.md](CLAUDE.md).

Name: the first trees appeared in the Devonian period, and drevo means "tree". It also reads as "dev on".

## Quick start

You need [Rust](https://rustup.rs). Other languages are needed only to run code in them (here: Python 3).

```sh
git clone https://github.com/ice1x/devon && cd devon && ./get-drevo.sh && cargo build
echo 'fn price(amount: Decimal, rate: Decimal) -> Money = Round[2, half_even](Money[USD](amount) * rate)' > price.dv
target/debug/devon add price.dv                          # price -> 33d1ba81
target/debug/devon run price 10.555 1.2                  # 12.67 USD
target/debug/devon run --target python price 10.555 1.2  # 12.67 USD
```

The rule is saved once, as a graph in `.devon/db`, and gives the same cents in the interpreter and in Python. Try `devon print price`, `devon draw price > price.drawio` or `devon --help` next.

## Why

- **One business rule, many languages.** Write a price rule once and run it in Rust, Python, Go, TypeScript and eight more languages. A kit of more than 2000 cases checks that money, rounding and dates give the same result in each of them (try `demo-money.sh`).
- **No language lock-in.** Your rules are not tied to Java, Python or Go. Move a service to another language, and its rules come with it, with the same results. The code Devon writes for Python, Go or TypeScript is one plain file with its runtime inside: it runs without Devon.
- **Review of code written by AI.** People own the types and the examples; AI can write the bodies. A review reads only what changed (`devon diff`, `devon draw <old> <new>`) and whether every example passes.
- **Small context for AI agents.** An agent opens one node and sees its types and nearest neighbours. It never needs to read the whole program. This is the main reason for the project.
- **Safe changes.** A node never changes. A change makes a new node with a new hash. Old code keeps working. `devon update` moves a name only if every example of every function above it still passes.
- **Fast feedback.** Types are checked on save. The system knows what a change touches before anything runs.

## Design

### Nodes

- A node has a **kind**, **inputs** (hashes of other nodes) and optional **data** (for example, a number).
- Hash = BLAKE3 of the canonical bytes: format version + kind + inputs + data. The byte format is our own: small, fixed, little-endian.
- Same content gives the same hash and is stored once. Nodes are never edited or deleted.
- An edge is an entry in `inputs`. It points to a hash, never to a name.

### Names

- A name is a label stored outside the nodes: `name -> hash`. Parameter names are labels too.
- Renaming changes no hash. "Updating" a function means moving its name to a new hash.
- A name keeps its history: every hash it had, with the time. `devon history <name>`.
- `devon update <name> <hash>` moves the name, and gives a new hash to every named node that uses the old one, so they use the new code. The types must be the same. The examples of every moved name run first; if one fails, no name moves.

### Records

What changes over time is a record: a kind, a key, and versions by time. Nothing is changed or deleted; a write adds a version. No fields means removed. Names, examples and reviews are records.

- **Example**: a function hash, arguments and the result, in the text forms of their types. `devon example --gives 120 factorial 5` saves it and says `pass` or `fail`. The same arguments again replace the result.
- `devon examples <name>` runs the examples of the current hash and of every older hash of the name. So a new body must give what the old one gave.
- `devon test` does this for every name and fails if one example fails. A result is kept as a record, by the hash of the function and the example. Code is pure, so only changed code runs again; the last line says how many ran and how many were kept.
- `devon import-check <name> -- <old command>` runs every example of a name on the old code and on the graph. The old code is a command that takes the arguments and prints the result, like `-- python3 old.py`. It passes only if both give every expected result; this is the rule "Import of old code".
- `--target T` runs the examples as code of that target, for `examples` and `test`. A result is kept for each target on its own.
- A binding is checked on save: its signature, then the examples of its external node. A binding that breaks an example is not saved.
- **Review**: the status of one hash, `approved` or `rejected`, with a note. A hash with no review is `open`, so every change needs a new review. `devon review <name>` prints what a review looks at: the hash, the hash before and whether the signature changed, the examples, the status.
- `devon diff <old> <new>` walks two nodes side by side and prints only the pairs that differ, with their place (input numbers from the root). Equal hashes are skipped at once, so a review reads the change and not the whole function.
- **Knowledge link**: a name or a hash `IMPLEMENTS` a requirement, is `DOCUMENTED_BY` a text, or was `DECIDED_IN` a decision. The target is free text: `REQ-12`, a URL, `ADR 7`. `devon link factorial implements REQ-12`.
- A link keeps the hash it was made at. When the name moves, the link is stale: `devon links` says `stale: now <hash>`, and `review` counts stale links. Making the link again moves it to the new hash. A link to a hash never becomes stale, because a hash never changes.
- Records should live in rhizodat. Its Rust API cannot do this yet (no light build for one embedded drevo, no list of versions, no list of a type: ice1x/rhizodat#146). Until then they are in the same drevo graph as the nodes, behind the `RecordStore` trait, so the move changes one file.


### Kinds and signatures

- The list of kinds is fixed. Each kind has a typing rule in the type checker. There is no schema registry.
- A **signature** is a node with parameter types and a result type, without names. It is the contract of a function.
- `Fn` points to its signature. The body can change while the signature hash stays the same.
- `devon find "Fn(Int) -> Int"` makes the signature node of that type and lists the named functions that point to its hash. Nothing is type-checked again.
- `devon clones` lists nodes without a name that two or more nodes read, most read first. Equal code has one hash, so a repeat is one node, found from the graph index alone. Leaves (parameters, constants, signatures) are not listed: they are cheap to repeat.
- `devon patterns` lists nodes of known shapes, by the kinds of a node and its inputs: strategy (a `Call` of a function parameter), match (`Switch`), state machine (a `Loop` or `Fold` whose body is a `Switch`), fold (`Fold`) pipeline (three `Call` nodes or more, each an argument of the one before; only the top one is listed), decorator (a `Fn` that takes a function and gives a function), command (a `List`, `Tuple` or `Put` that keeps a function) and template method (a `Fn` whose body calls its own function parameter between fixed steps). It walks the graph through the store traits, so it works on every store.
- `devon match <function>` lists nodes of the shape of the body of a function. Each parameter is a hole: it matches any node of its type, and the same node at each place it is used. So `fn with_tax(price: Decimal) -> Decimal = price * Decimal[1.2]` finds every place that adds this tax, whatever the price is made of.
- `devon draw <name> [--depth N] > f.drawio` prints a function as a [draw.io](https://www.drawio.com) file: one row for each step down, an arrow from each input to the node that reads it, the input place on the arrow. `If` and `Switch` are diamonds, parameters are ovals. A named function inside is one box with its name; `--depth N` opens N names down. Signatures are not drawn. Cell ids are full hashes, so a new export keeps them.
- `devon draw --systems` draws one box for each group of named functions that read each other (a part of the graph of names, if arrows had no direction). `devon draw --system <name>` draws the functions of the group of a name, with an arrow from each function to each one that reads it.
- `devon draw <old> <new>` draws `new` and colors the nodes that `old` does not have: a changed node and every node above it up to the function, as each of them has a new hash.
- `devon optimize <name>` (level O1) computes what is known before a run, then moves the name as `update` does, so the examples must pass. A node that reads no parameters becomes its value (`Int`, `Bool`, `Text` or `Decimal`); `If`, `And` and `Or` with a known first input keep one input. A rule is used only if its value is computed without an error, so an error is never hidden. `Call`, `Loop`, `Fold`, `Switch`, `Match` and the nodes above them are never run, as they could run for ever. Small functions are not put in place: a function may not read an argument that fails, and then the error would be hidden. The result is kept as a record, so a hash is optimized once; optimizing it again changes nothing. A test optimizes every program of the kit and checks the lines are the same.
- A node is checked once, on save. Bad nodes are rejected, so stored code always type-checks.

| Kind | Inputs | Output |
|---|---|---|
| `Int` | data: a number | `Int` |
| `Bool` | data: `true` or `false` | `Bool` |
| `Add`, `Sub`, `Mul` | `a: T`, `b: T` | `T` |
| `Less`, `Equal` | `a: T`, `b: T` | `Bool` |
| `If` | `cond: Bool`, `then: T`, `else: T` | `T` |
| `Not` | `a: Bool` | `Bool` |
| `And`, `Or` | `a: Bool`, `b: Bool` | `Bool` |
| `Loop` | `count: Int`, `init: T`, `body: Fn(T, Int) -> T` | `T` |
| `Call` | `fn`, `args...` | result type of `fn` |
| `Signature` | data: parameter types, result type | |
| `Fn` | signature, body | `Fn(...)` |
| `Param` | data: `depth`, `index`, type | that type |
| `Self` | data: `depth`, function type | that type |

- Types: `Int` (64-bit signed), `Bool`, `Fn(T1, ..., Tn) -> T`, and the business types below.
- `Param` is a position, not a name. `depth` 0 is the nearest `Fn` around it, 1 is the next one out. A `Loop` body reads a value of the outer function with `depth = 1`.
- `Param` also holds its type, so every node has a type on its own. An `Fn` checks that the parameters in its body match its signature.
- A node can be saved before the `Fn` around it exists. `check` and `run` need a whole program: no parameter may point outside every `Fn`.
- `And` runs `b` only if `a` is true; `Or` runs `b` only if `a` is false. So `b` may be a check that fails when `a` decides.
- `Loop` runs its body `count` times. The body gets the value so far and the step number, from 0. A count below 1 runs nothing.
- Arithmetic is checked: a result that does not fit in its type is an error.
- `Self` is the function it is in, `depth` functions out, as a value: so a function can call itself. Its type must be the type of that function. The hash is still the hash of the structure, as `Self` has no hash of its own function inside it.
- At most 1000 calls can be inside each other. One more is the error `the calls go too deep`, at the function that is called, in every target the same.
- **Type parameters**: a signature may use `A`, `B`, ... in place of types, so one function works for any type: `fn first(items: List<A>) -> Option<A>`. A type parameter is a place, like `Param`, so it has no name in the hash.
- Inside the function, `A` is only equal to itself: `Equal`, `Show` and lists work on it, `Add` or `Less` do not. A `Call` of a function that reads nothing from around it puts the types of the inputs in place of its type parameters. A type parameter cannot become a type with a function inside, and the inputs must tell every type parameter of the result.
- A function given as a parameter keeps its type parameters fixed, and a program needs real types: `run` cannot read an argument of type `A`.
- All nodes are pure: no I/O, no shared state.

### Business types

Each type has one exact meaning, in whole numbers only, so every target language can give the same results.

| Type | What it is | Text form |
|---|---|---|
| `Text` | UTF-8 text | as it is |
| `Decimal` | exact number: 128-bit units and up to 38 fraction digits | `12.5` |
| `Money` | a decimal amount and a currency of three capital letters | `12.5 USD` |
| `Date` | a day of the calendar, year 1 to 9999 | `2026-12-18` |
| `DateTime` | a moment in milliseconds, with its offset from UTC | `2026-12-18T09:30:00+03:00` |
| `Duration` | milliseconds | `90s`, `0.25s` |
| `Option<T>` | a value or nothing | `Some(5)`, `None` |
| `List<T>` | values of one type, in order | `[1, 2]` |
| `(T1, ..., Tn)` | a tuple: values read by place | `(1, abc)` |
| `Enum<T1, ..., Tn>` | a variant: one value of one case, cases by place | `1("a")`, `0(5)` |
| `Map<K, V>` | values found by keys, keys in order | `{"a": 1, "b": 2}` |
| `Result<T, E>` | a good value or an error value | `Ok(5)`, `Err(no)` |
| `A`, `B`, ... | a type parameter of a function, by place: `A` is the first | |

| Kind | Inputs | Output |
|---|---|---|
| `Text`, `Decimal`, `Date`, `DateTime`, `Duration` | data: the value | that type |
| `Money` | data: currency; `amount: Decimal` | `Money` |
| `Round` | data: `places`, `mode`; a `Decimal` or `Money` | the same type |
| `Div` | data: `places`, `mode`; `a: T`, `b` | `T` |
| `DateOf` | `DateTime` | `Date` |
| `Year`, `Month`, `Day`, `Weekday` | `Date` | `Int` |
| `AddMonths` | `Date`, months: `Int` | `Date` |
| `Length` | `Text` | `Int` |
| `Slice` | `Text`, `start: Int`, `end: Int` | `Text` |
| `Contains` | `Text`, part: `Text` | `Bool` |
| `Show` | `a: T` | `Text` |
| `Parse` | data: `T`; `Text` | `Option<T>` |
| `List` | data: `T`; items: `T`... | `List<T>` |
| `Size` | `List<T>` | `Int` |
| `Get` | `List<T>`, place: `Int` | `Option<T>` |
| `Append` | `List<T>`, item: `T` | `List<T>` |
| `Sort` | `List<T>` | `List<T>` |
| `Map` | data: `Map<K, V>` | an empty `Map<K, V>` |
| `Put` | `Map<K, V>`, key: `K`, value: `V` | `Map<K, V>` |
| `Lookup` | `Map<K, V>`, key: `K` | `Option<V>` |
| `Keys` | `Map<K, V>` | `List<K>` |
| `Fold` | `List<T>`, `init: R`, `body: Fn(R, T) -> R` | `R` |
| `Tuple` | items: `T1`... `Tn` | `(T1, ..., Tn)` |
| `Field` | data: place; a tuple | the type at that place |
| `Case` | data: place, `Enum` type; a value of the type at that place | that `Enum` type |
| `Switch` | `Enum<T1, ..., Tn>`, then `Fn(T1) -> R`, ..., `Fn(Tn) -> R` | `R` |
| `ToDecimal` | `Int` | `Decimal` |
| `ToInt` | `Decimal` | `Int` |
| `Amount` | `Money` | `Decimal` |
| `Currency` | `Money` | `Text` |
| `Split` | `Text`, separator: `Text` | `List<Text>` |
| `Join` | `List<Text>`, separator: `Text` | `Text` |
| `Some` | `value: T` | `Option<T>` |
| `None` | data: `T` | `Option<T>` |
| `Ok` | data: `E`; `value: T` | `Result<T, E>` |
| `Err` | data: `T`; `error: E` | `Result<T, E>` |
| `Match` | `Option<T>`, `Fn(T) -> R`, `R` | `R` |
| `Match` | `Result<T, E>`, `Fn(T) -> R`, `Fn(E) -> R` | `R` |

- `Add` works on two `Int`, `Decimal`, `Money`, `Duration` or `Text` (it joins text), on `DateTime` + `Duration` and on `Date` + days (`Int`).
- `Sub` works on two `Int`, `Decimal`, `Money` or `Duration`, on `DateTime` - `Duration` and on `Date` - days. `Date` - `Date` gives the days between them (`Int`); `DateTime` - `DateTime` gives the `Duration` between them, whatever their offsets.
- `Mul` works on two `Int` or `Decimal`, and on `Money` * `Decimal`.
- `Div` works on two `Int` or `Decimal`, and on `Money` / `Decimal`. The result keeps `places` fraction digits and is rounded with `mode`, as in `Round`; for `Int`, `places` is 0. Both sides are first made whole numbers of 128 bits; if one does not fit, it is an error. Division by zero is an error.
- `Less` works on two `Int`, `Decimal`, `Money`, `Date`, `DateTime`, `Duration` or `Text`. Text is compared by its UTF-8 bytes, moments by time.
- `Equal` works on two values of any one type but a function. Two moments are equal only with the same offset. Money in two currencies is not equal.
- A decimal has one form: `12.50` is stored as `12.5`. So equal numbers have equal hashes.
- `Add`, `Sub` and `Less` on money in two currencies are an error at run time.
- `Round` keeps `places` fraction digits. Modes: `half_even` (usual for money), `half_up`, `down`.
- A moment always has an offset. Named time zones are not supported: their rules change, so two machines could give two answers.
- `Match` runs only the branch of the case that happened.
- `DateOf` gives the day of a moment in its own offset. `Weekday` is 1 for Monday to 7 for Sunday. `AddMonths` keeps the day of the month; a day the month does not have becomes its last day (2026-01-31 plus 1 month is 2026-02-28).
- Text functions count characters (Unicode code points), not bytes. `Slice` gives the characters from `start` up to `end`, without `end`; a place outside the text moves to its nearest end, and `end` before `start` gives empty text.
- `Get` counts places from 0; a place outside the list gives `None`.
- `ToInt` works only on a whole number: a fraction is an error, so nothing is rounded without a `Round`.
- A tuple has no field names in its hash, like a function has no parameter names. `Field` reads a place from 0; a place outside the tuple is a type error.
- A variant has no case names in its hash either: a case is a place from 0. `Switch` runs only the function of the case, so the other functions may be checks that would fail. Its text form is the place, then the value in brackets: `1("a")`.
- `Split` cuts a text at each separator, so `Join` with the same separator gives the text back. Empty text gives one empty part. An empty separator cuts the text into characters.
- `Sort` works on a list of a type that `Less` works on, in `Less` order. Equal items keep their order, so two equal moments at two offsets stay as they were. Money in two currencies is an error.
- A map key is an `Int`, `Decimal`, `Date`, `Duration` or `Text`: for these, neither less nor more means equal. Keys are in `Less` order. `Put` adds a key or gives a key a new value. `Parse` takes keys only in order and each once, as `Show` writes them.
- `Fold` runs its body on each item, from the first, like `Loop`: the body gets the value so far and the item.
- `Show` and `Parse` work on every type but a function. They use the text forms of the table, the same as for arguments. `Parse` gives `None` if the text is not a value of the type.
- Text inside an `Option`, `Result`, `List`, tuple or map is in quotes, with `\"` and `\\` inside: `["a, b", "say \"hi\""]`. Text alone has no quotes. So every text form can be read back. The form is strict: one space after each comma, no other spaces.
- Any type but a function can be an argument of a program: `devon run count '(["a", "b"], 7)'`. A web route still takes only simple values.

### External nodes

A library thing we use, like an HTTP call, is one `External` node. It is not broken into smaller nodes.

- Input: its signature node. Data: `package`, `version`, `symbol` (the name of the thing in the package) and `lock` (the hash of the lock file).
- It has no body. Its type is its signature, so it is called like any function.
- All of the data is in the hash. A new library version, or a new lock file, gives a new node; `replace` shows what uses the old one.
- The interpreter cannot run it alone: "an external node needs a binding to run".

```json
{"kind": "External", "package": "requests", "version": "2.32.3", "symbol": "get", "lock": "<64 hex>", "inputs": ["<signature>"]}
```

### Bindings

A binding connects an external node to a real function of one target language. Each language has one generic binding runtime: a table from a function name to real code.

- A binding is a node: `Binding` with a `target`, a `function` name, and the external node as its input. It is data, not a value: nothing can read it or run it.
- Only an external node can have a binding. Our own logic cannot hide behind one.
- The active binding of a node is found by the name `bind/<target>/<hash of the external node>`. `devon bind <external> <function> [--target T]` saves the binding and sets that name. A name can move, so a wrong binding is replaced, not deleted.
- A binding is checked on save: the function must exist in the runtime, with the signature of the external node. Bindings for a target that this tool cannot run are saved as they are; that target checks them when it builds. Examples are checked too once examples exist (task 00037).
- The first target is `interpreter`. Its runtime is in `crates/devon-eval/src/host.rs`: `text.length`, `text.upper`, `int.parse`, `decimal.from_int`.
- Inside one run, a call of a bound node with the same inputs runs once, like any node.

```
devon bind length text.length
devon run length "hello"
```

### Web

request -> route -> typed values -> pure handler -> response. The web server is a thin shell (`crates/devon-cli/src/web.rs`, on `tiny_http`); the logic is in the graph.

- A route is a node: `Route` with a `method`, a `path` like `/orders/{}`, `query` keys and a `body` flag. Its input is the handler function. It is data, not a value.
- The route table is the route nodes with a name `route/<METHOD> <path>`. `devon route` saves the node and sets the name. To change a route, run it again: the name moves.
- The values go to the handler parameters in this order: each `{}` of the path, each query key, then the body (as `Text`). Each value is read by the type of its parameter, in the text forms of the business types.
- A route is checked on save: the handler must be a function and take exactly these values, all of simple types.
- Responses: a value is `200` with its text form. `Option`: nothing is `404`. `Result`: an error value is `400`. A value that cannot be read is `400`, no route is `404`, an error inside the program is `500`.

```
devon route GET "/max/{}/{}" max
devon route GET "/tax/{}" with_tax --query rate
devon serve --port 8080
curl "localhost:8080/max/7/40"
```

### AI context

`devon context <name> [--budget 1000]` prints what an agent needs to work on one node, inside a token budget (a token is about 4 characters):

1. the name, its type, the full hash and the review status;
2. its knowledge links;
3. its examples, run now;
4. the nodes that use it;
5. its body, as `deps` prints it.

The most useful parts come first. When the budget is too small, lines are cut from the end and the last line says how many.

**Through drevo-mcp.** drevo-mcp runs Cypher on a drevo server over Bolt. Start a drevo server on a copy of the store (`DREVO_DATA_DIR` holding the store file as `native.wal`, `DREVO_READ_ONLY=true`), and an agent can read the same graph. Each `Node` has `kind` and `data` for people and agents; Devon itself reads only `bytes`.

```
// The hash of a name now.
MATCH (r:Record {kind: 'name', key: $name}) RETURN r.fields[0] ORDER BY r.time DESC LIMIT 1
// What a node reads, in order.
MATCH (n:Node {hash: $hash})-[r:READS]->(i:Node) RETURN r.at, i.kind, i.data, i.hash ORDER BY r.at
// Who uses a node.
MATCH (u:Node)-[:READS]->(n:Node {hash: $hash}) RETURN DISTINCT u.kind, u.hash
```

Nodes saved before this change have no `kind` and `data`.

### Storage

Three roles. Each is a Rust trait with an in-memory version (for tests) and a drevo version (on disk).

| Role | What it does |
|---|---|
| Node store | `put(bytes) -> hash`, `get(hash)`. The source of truth. |
| Graph index | Who uses a node; what a node depends on. Built from the node store. |
| Record store | Records with every version: names, examples, reviews. |

- The graph index can be deleted and built again. It must give the same answers.
- Saving a node twice is safe. No transactions between stores are needed.
- In drevo, a Devon node is a node with the label `Node` and the properties `hash` and `bytes` (hex text), and `kind` and `data` to read by eye. The graph index is `READS` edges from a node to its inputs; the property `at` is the place of the input. One version of a record is a node with the label `Record` and the properties `kind`, `key`, `time` and `fields`. A name is a record of the kind `name`; its fields are the hash and the parameter names.
- The core (nodes, hash, types, interpreter) does not depend on drevo.

### Runtime

- A tree-walking interpreter. Input: a hash or a name, and argument values.
- It keeps results inside one run, so a shared node runs once. A node that reads no parameters has one result for the run. A node that reads parameters has one result for each call it depends on, so a loop does not compute again what stays the same between steps.
- An error shows the hash and kind of the failed node.
- A deep call grows the stack of the thread when it is low (crate `stacker`), so 1000 calls inside each other fit in every thread.

### Compiled mode

`devon run --target rust <program> [args]` makes Rust from the graph, builds it with cargo and runs it. It gives the same results and the same errors as the interpreter.

- Each node becomes one Rust function. Control nodes (`If`, `Match`, `Call`, `Loop`, `Fn`, `Param`, `Self`) become plain Rust code. The rules of all other nodes are one function, `strict`, used by both modes, so the two modes cannot drift apart.
- The generated code keeps the values of the interpreter (one `Value` type), with one exception (level O2): plain rules on `Int` and `Bool` (`Add`, `Sub`, `Mul`, `Less`, `Equal`, `Not`, `And`, `Or`, `If`, constants, and the two parameters of a loop body) also get a typed function on `i64` and `bool`. A `Loop` whose body is all typed runs as a Rust loop. A `Fold` over a `List<Int>` with such a body is an iterator fold, `items.iter().try_fold(...)`, as a person would write it (level O3). When a number does not fit, the rule of the node gives the error, so it is the same as in the interpreter.
- Results are kept like in the interpreter, but only where a node can be asked for again: a node read once in its own frame is not kept.
- Builds are cached by hash. All programs are in one cargo project, `build/` next to the store, one file `src/bin/p<hash>.rs` each. The same program with the same bindings is built once; the runtime is built once for all programs.
- A bound external node calls its host function directly.
- It needs cargo and the Devon source folder the tool was built from.
- Measured: `sum_to 3000000` takes 1.15 s in the interpreter, 0.28 s compiled with `Value`, and less than 0.01 s as a typed Rust loop.

Code: `crates/devon-eval/src/compiled.rs` (generator and runtime), `crates/devon-cli/src/build.rs` (cargo).

### Targets

A target language is data, not code in Devon: a folder with `target.txt` and a runtime file. `target.txt` is a list of templates. A line `== key` starts one; Devon fills in each `{word}` it knows. There is one template for each kind of node that needs its own code, one for the data of a node, one for the file, and the run command. All targets get the same plan as the Rust code: one function for each node, results kept in the same places.

- Rust is built in, as code (see Compiled mode). Python, Go, TypeScript, Unison, C++, Java, C#, Scala, Haskell, C and Zig come with Devon as data, in `targets/`.
- A user target lives in `targets/` next to the store. `devon new-target mine` copies Python there to start from; a folder with the name of a built-in target wins over it, so any target can be tuned. `devon targets` lists them.
- `devon kit <target>` is the test kit every target must pass: more than 1000 small programs (limits, rounding, money, text, dates, options, loops, closures, bad arguments) run in the interpreter and in the target, and every line must be the same. A program prints one line for each case, with `\` and a new line written as two characters. `devon kit rust` runs it as generated Rust.
- `code Switch` gets the code of its functions as `{names1}`, not run: each node name goes through the `ref` template (by default the name itself; Java has `Main::{name}`, Zig `&{name}`).
- A bound function is `path:symbol`. The `import` template is filled for each package and put where the runtime has `{imports}`; `code bound` gets the package as `{package}` (or the `global` template if the name has no path), the rest as `{symbol}` and the whole name as text as `{function}`.
- `devon run --target <name> <program> [args]` writes one file and runs it with the `run` command of the target; a command of more than one line has one word on each line. `devon export app.py [--target T]` writes the routes and their handlers as one web app.

Python is the second target, and WSGI is the second web framework.

- The file has the runtime at the top, so it needs only Python. `app` in a web app is a WSGI app; `python3 app.py 8080` serves it with the standard library.
- Decimal, money and time values are small classes in the runtime with the same integer rules as devon-core.
- A Python binding names a function as `module:name`: `devon bind length builtins:len --target python`. It gives and takes only `Int`, `Bool`, `Text`, `Option` and `Result` (the `plain` template). The runtime checks the result of a bound function on every call. An `Option` is `None` or the value. For a result type `Result<T, Text>`, a raised error becomes `Err(text)`.

Go is the third target, with `net/http` as the web framework.

- A Go file is built with `go build`, then run; `go run` would add a line to the error text. Decimals use `math/big` for 128-bit units.
- `devon export app.go --target go` writes a web app; `go build -o app app.go && ./app 8080` serves it.
- A Go binding names a function as `path:Name`: `devon bind parse strconv:Atoi --target go`. The file imports the package once. The runtime calls the function with `reflect` and checks what it gives on every call, as in Python. A last result of type `error` is an `Err` for `Result<T, Text>`; `(T, bool)` and a nil pointer are an `Option`.

TypeScript is the fourth target, with `node:http` as the web framework.

- Node 22.6 or later runs the `.ts` file as it is, with no build step and no packages. Int values are `bigint`, so they are exact.
- `devon export app.ts --target typescript` writes a web app; `node --experimental-strip-types app.ts 8080` serves it.
- A TypeScript binding names a function as `module:name` (`node:path:basename`), or a global one by its name (`BigInt`, `Math.abs`), from the `global` template. An `Int` goes to the function as a number if it is exact as one. What it gives is checked on every call, as in Python: `null` and `undefined` are `None`, and a thrown error is an `Err` for `Result<T, Text>`.

Unison is the fifth target.

- It needs `ucm` and only its builtins (`builtins.mergeio`), no library to download. Each program is built in a new codebase with a transcript, compiled, and run with `ucm run.compiled`.
- Values are one Unison type `V`; decimal units are the builtin `Integer`. A fault is a user ability `Fail`, so the kit goes on after an error.
- The kit cases are in parts of 100, each its own definition (template `chunk`). As one definition, ucm built an 880 MB program that needed 12 GB to run.
- Unison code is pure, so results are not kept: a node read twice is computed twice.
- A Unison web app is a small HTTP/1.1 server on the socket builtins of ucm, with the same routes and errors as the others. Build `app.u` as `devon run` does (a transcript, `compile main`), then `ucm run.compiled app.u.uc -- 8080`.
- A Unison binding names a builtin (`Int.negate`) or a function in a file (`/path/parse.u:parseInt`); the file is loaded before the program. Unison has types, so the result is not checked on every call: ucm checks the binding when it builds. `Option` is `Optional`, `Result<T, E>` is `Either E T`.
- Typed targets get `{takes}` and `{gives}` in `code bound`: the `take`, `from <Type>` and `to <Type>` templates turn each argument into a value of the language and the result back.
- The code templates also get `{kind}`, `{hash}` and `{data}`, so a target needs no table of nodes.

C++ is the sixth target.

- The file is built with `c++ -std=c++20`, then run. Decimal units are `__int128`.
- `devon export app.cpp --target cpp` writes a web app: a small HTTP/1.1 server on POSIX sockets. Build it with `c++ -std=c++20 -o app app.cpp`, then `./app 8080`.
- A C++ binding names a function as `header:name`: `devon bind parse string:stoll --target cpp`. The file includes the header; the name is found with `using namespace std`. The compiler checks the types when it builds. An exception is an `Err` for `Result<T, Text>`, else an error.

Java is the seventh target.

- The file is run from source with `java` (Java 16 or newer). Decimals use `BigInteger`.
- Java limits the size of a method and of a class, so each node is one method, and each site and each kit case is a small class of its own.
- `devon export app.java --target java` writes a web app on `com.sun.net.httpserver`: `java -Xss256m app.java 8080`. The big stack is for 1000 calls inside each other before the JIT compiles the code (the default stack ran out in the kit).
- A Java binding names a public static method as `Class:name`: `devon bind parse java.lang.Long:parseLong --target java`. A class of `java.lang` may be short: `Math:abs`. What it gives is checked on every call, as in Python: `null` and an empty `Optional` are `None`, and an exception is an `Err` for `Result<T, Text>`.

C# is the eighth target.

- The file is built with `dotnet build` as a file-based app (.NET 10 or newer), then run with `dotnet`. Decimal units are `Int128`, with `checked` sums.
- `devon export app.cs --target csharp` writes a web app: a small HTTP/1.1 server on `TcpListener`. Build and run it as `devon run` does.
- A C# binding names a public static method as `Type:Name`: `devon bind parse Int64:Parse --target csharp`. A type of `System` may be short. What it gives is checked on every call: `null` is `None`, and an exception is an `Err` for `Result<T, Text>`.

Scala is the ninth target.

- The file is run with `scala run` (Scala 3, scala-cli). It has the same plan as Java, for the same limits of the JVM.
- `devon export app.scala --target scala` writes a web app on `com.sun.net.httpserver`: `scala run --java-opt -Xss256m app.scala -- 8080`.
- A Scala binding names a public static JVM method as `Class:name`, as in Java: `devon bind parse java.lang.Long:parseLong --target scala`. What it gives is checked on every call.

Haskell is the tenth target.

- The file is built with `ghc`, then run. It needs only the packages that come with ghc. Decimal units are `Integer`.
- Each node is a function in `IO`, so errors come in the same order as in the interpreter. Results are not kept, as in Unison.
- `devon export app.hs --target haskell` writes a web app: a small HTTP/1.1 server on the C socket calls, as `base` has no sockets. Build `app.hs` with `ghc`, then `./app 8080`.
- A Haskell binding names a function as `Module:name` (`Data.List:reverse`), or a Prelude function by its name (`abs`). ghc checks its type when it builds. `Either String a` is a `Result`; an exception is an `Err` for `Result<T, Text>`, else an error.

C is the eleventh target.

- The file is built with `cc -std=gnu17`, then run. It uses statement expressions, which gcc and clang have. Decimal units are `__int128`.
- C has no closures: a function value is a C function, its node and the frame of its outer function. Inputs go in one list, left to right, so errors come in the same order as in the interpreter. A fault jumps back with `longjmp`. Memory is never given back, as a program runs once.
- `devon export app.c --target c` writes a web app: a small HTTP/1.1 server on POSIX sockets. Build it with `cc -std=gnu17 -o app app.c`, then `./app 8080`.
- A C binding names a function as `header:name`: `devon bind abs stdlib.h:llabs --target c`. The file includes the header, so a header of your own works too. The compiler checks the types when it builds. It takes and gives `Int`, `Bool`, `Text` and `Result`. If the function sets `errno`, it is an `Err` for `Result<T, Text>`, else an error; the text is `strerror(errno)`.

Zig is the twelfth target.

- The file is built with `zig build-exe -lc` (Zig 0.17.1; Zig still changes between versions), then run. Decimal units are `i128`.
- A node is a function that gives `Fault!Value`, and `try` passes a fault on. A function value is a Zig function, its node and the frame of its outer function, as in C. The web server and the output use libc, as the Zig I/O library still changes.
- `devon export app.zig --target zig` writes a web app. Build it with `zig build-exe -lc app.zig`, then `./app 8080`.
- A Zig binding names a function of std by its name (`devon bind sign math.signbit --target zig`), or a function in a `.zig` file of your own as `path:name`. Zig imports only files under the folder of the main file, so such a file is its own module (`-M`). The compiler checks the types when it builds. An error is an `Err` for `Result<T, Text>`, else an error; the text is the error name.

Code: `crates/devon-cli/src/target.rs` (templates), `kit.rs` (test kit), `targets/`.

### CLI

Text in and out, for people and for AI agents. Hashes are printed as a short unique prefix, 8 characters or more. Any unique prefix works as input. A name wins over a prefix.

| Command | What it does |
|---|---|
| `add-node <json>` | Check a node, save it, print its hash |
| `add <file>` | Read functions written as text, save them with names |
| `print <name>` or `print --all` | Write a named function as text, or every type name and function in an order `add` reads |
| `name <name> <hash> [--params a,b]` | Set or move a name |
| `update <name> <hash>` | Move a name and every name that uses it, if the examples pass |
| `find <type>` | List the named functions of a type, like `"Fn(Int) -> Int"` or `"Fn(Order) -> Decimal"` |
| `diff <old> <new>` | Print only the nodes that differ, and where they are |
| `history <name>` | Print every hash a name had, oldest first |
| `example --gives <result> <function> [args]` | Save an example and say if it passes |
| `examples <name or hash> [--target T]` | Run the examples, also of older hashes of the name |
| `test [--target T]` | Run the examples of every name; kept results do not run again |
| `review <name or hash> [approved\|rejected] [--note text]` | Set a review status, print what a review needs |
| `link <name or hash> implements\|documented-by\|decided-in <target>` | Link a node to a requirement, a text or a decision |
| `links [name or hash]` | Print links, and which are stale |
| `context <name or hash> [--budget N]` | Print what an AI agent needs about one node, in N tokens |
| `show <name or hash>` | Print one node |
| `deps <hash> --depth N` | Print a node and what it depends on, N steps deep |
| `dependents <hash> [--names]` | Print the nodes that use this node; with `--names`, only the nearest named functions above it |
| `check <hash>` | Type-check a node and everything under it |
| `run [--target T] <name or hash> [args]` | Run and print the result, in the interpreter or in a target |
| `export <file> [--target T]` | Write the routes and their handlers as one web app (Python by default) |
| `targets` | List the targets and the folder of user targets |
| `new-target <name> [--from T]` | Copy a target to the targets folder, to change it |
| `kit <target>` | Run the test kit: the target must give what the interpreter gives |
| `replace <old> <new>` | Show which named functions would change (preview only) |
| `reindex` | Build the graph index again from the node store |
| `bind <external> <function> [--target T]` | Bind an external node to a real function |
| `route <method> <path> <handler> [--query a,b] [--body]` | Send web requests to a handler |
| `serve [--port N]` | Serve the routes over HTTP |

A node in JSON. `inputs` are hashes or names. `show` prints the same form, with the `hash`.

```json
{"kind": "Int", "value": 5}
{"kind": "Add", "inputs": ["<hash>", "<hash>"]}
{"kind": "Param", "depth": 0, "index": 1, "type": "Int"}
{"kind": "Signature", "params": ["Int", "Int"], "result": "Bool"}
{"kind": "Fn", "inputs": ["<signature>", "<body>"]}
```

Business nodes hold their value as text, in the form of the table above:

```json
{"kind": "Decimal", "value": "12.50"}
{"kind": "Money", "currency": "USD", "inputs": ["<decimal>"]}
{"kind": "Round", "places": 2, "mode": "half_even", "inputs": ["<hash>"]}
{"kind": "Div", "places": 0, "mode": "down", "inputs": ["<hash>", "<hash>"]}
{"kind": "None", "type": "Int"}
{"kind": "Ok", "error": "Text", "inputs": ["<hash>"]}
{"kind": "Err", "ok": "Int", "inputs": ["<hash>"]}
```

A type is a name like `"Int"` or `"Money"`, a function type `{"params": [...], "result": ...}`, `{"option": ...}`, `{"list": ...}`, `{"tuple": [...]}`, `{"enum": [...]}`, `{"key": ..., "value": ...}`, or `{"ok": ..., "error": ...}`. `run` reads each argument by the type in the signature: `devon run with_tax "10.99 EUR" 1.2`. The store is in `.devon/db`; `--store <path>` changes it.

`deps` and `dependents` print one short line for each node: hash, kind, data, names. `deps` moves each step two spaces to the right. A node that is used twice is opened once.

```
<hash> Call
  <hash> Fn = max(a, b)
  <hash> Int 5
```

### Text syntax

`devon add <file>` reads functions, `devon print <name>` writes one back. A file with an error saves no names, types or examples; the error gives the line, the code and the function: `line 3: Mul: input 1 must be Int, but it is Text, at "a * t" in bad`. One function is one line:

```
fn max(a: Int, b: Int) -> Int = if a < b then b else a
fn sum_to(n: Int) -> Int = Loop(n, 0, fn(total: Int, i: Int) -> Int = total + i)
fn price(amount: Decimal, rate: Decimal) -> Money = Round[2, half_even](Money[USD](amount) * rate)
```

- `+ - * < == && || !` are `Add`, `Sub`, `Mul`, `Less`, `Equal`, `And`, `Or`, `Not`. `*` binds most, then `+ -`, the comparisons, `&&`, `||`.
- `a > b` is `b < a`, `a >= b` is `!(a < b)`, `a <= b` is `!(b < a)` and `a != b` is `!(a == b)`: the same nodes and the same hash, no new kinds. So `print` cannot tell `a > b` from `b < a`; it puts a constant on the right (`days > 30`) and writes the others with `<` and `>=`.
- `name(args)` calls a named function or a parameter. A function calls itself by its own name: `fn fact(n: Int) -> Int = if n < 1 then 1 else n * fact(n - 1)`. `fn(x: T) -> R = ...` is a function inside a body; it calls itself with `Call(Self[0, Fn(T) -> R], x)`.
- Every other node is `Kind[data](inputs)`: `Decimal[12.5]`, `None[Int]`, `Map[Map<Text, Int>]`, `Field[1](pair)`, `Case[1, Enum<Int, Text>](t)`, `Switch(state, fn(n: Int) -> R = ..., fn(t: Text) -> R = ...)`.
- `true` and `false` are `Bool` constants.
- Text is in quotes, with `\"`, `\\` and `\n`.
- A tuple type may name its fields: `fn net(order: (price: Decimal, count: Int)) -> Decimal = order.price * ToDecimal(order.count)`. `order.price` is `Field[0](order)`; it works on any value whose field names the code tells: a parameter, a field (`user.home.city`), a call of a named function, of a parameter or of the function itself (`total(o).amount`), brackets and `if`. Field names are labels, like parameter names: they are kept with the name, not in the hash, so the code of every target is the same. `print` gives them back. Names go in all fields of a tuple or in none; node data (`Parse[...]`) has no names.
- `type Order = (price: Decimal, count: Int)` names a tuple type with field names. The name is a `type` record next to the code; the hash has only the structure. Then `fn net(order: Order) -> Decimal = order.price` works, and `print` writes `Order` back for a tuple with the same types and field names. `devon print Order` gives the line back.
- `type State = Enum<open: Int, closed: Text>` names the cases of a variant. `closed(why)` is `Case[1, State](why)`, if only one type name has a case `closed`. Case names are labels too: the hash and the code of every target stay the same, and `print` writes the names back.
- `example price(10.555, 1.2) = 12.67 USD` saves an example of a named function. The arguments are in the form of a tuple, so text is in quotes: `example label(("a", 1)) = a`. `add` runs the example and fails if it does not pass; `print` writes the examples of a function after it.
- One capital letter is a type parameter: `fn has(items: List<A>, x: A) -> Bool = Fold(items, false, fn(found: Bool, item: A) -> Bool = found || item == x)`.
- The parameter names of a function and of the functions inside it are kept with its name. So `print` gives back the text that `add` read, and that text gives the same hashes again.

Code: `crates/devon-cli/src/syntax.rs`.

### Demo

`demo.sh` builds `add`, `max`, `factorial` and `sum_to` with the tool, names them and runs them.
`demo-change.sh` then gives `factorial` a new body: the name moves to a new hash, and the old hash still runs.
`demo-money.sh` writes one price rule (money, tax, rounding to cents) once and runs it in the interpreter, Python, Go and TypeScript. Every run prints the same cents, also for a half cent, which goes to the even cent:

```
total 0.125 1 0: interpreter 0.12 EUR, python 0.12 EUR, go 0.12 EUR, typescript 0.12 EUR
```

```
cargo build && ./demo.sh && ./demo-change.sh
target/debug/devon run factorial 10
target/debug/devon deps factorial --depth 9
```

## Tasks: PoC

The PoC answers one question: can we store, edit and run a small program as a content-addressed graph, with drevo as its graph index? It does not need to be fast or complete.

Core

- [x] 00001 - Cargo workspace: `devon-core`, `devon-store`, `devon-eval`, `devon-cli`; CI runs test, clippy, fmt
- [x] 00002 - Node type: kind, inputs, data
- [x] 00003 - Canonical bytes of a node, with a format version
- [x] 00004 - BLAKE3 hash of a node; same content gives the same hash

Storage

- [x] 00005 - Storage traits: node store, graph index, name store
- [x] 00006 - In-memory stores

Types

- [x] 00007 - Types: `Int`, `Bool`, `Fn`
- [x] 00008 - `Signature` node
- [x] 00009 - Typing rules: `Int`, `Add`, `Mul`, `Less`, `If`
- [x] 00010 - `Fn` and `Param` (depth, index); check the body against the signature
- [x] 00011 - Typing rules: `Call`, `Loop`
- [x] 00012 - Check a node on save; reject bad nodes; cache check results by hash

Interpreter

- [x] 00013 - Run `Int`, `Add`, `Mul`, `Less`, `If`
- [x] 00014 - Run `Fn`, `Param`, `Call`
- [x] 00015 - Run `Loop`
- [x] 00016 - Cache results inside one run
- [x] 00017 - Errors show the hash and kind of the failed node

drevo

- [x] 00018 - Node store on drevo
- [x] 00019 - Graph index on drevo
- [x] 00020 - Name store on drevo
- [x] 00021 - `reindex`

CLI

- [x] 00022 - `add-node`, `show`
- [x] 00023 - `name` with `--params`
- [x] 00024 - `deps`, `dependents`
- [x] 00025 - `check`, `run`
- [x] 00026 - `replace` (preview only)
- [x] 00027 - Short hash prefixes in input and output

Done

- [x] 00028 - Demo programs: `add(2, 3)`, `max(a, b)`, `factorial(n)`, `sum_to(n)`
- [x] 00029 - Demo: change `factorial`; the name moves, the old hash still runs
- [x] 00030 - Acceptance tests for every point in "PoC is done when"

### PoC is done when

Each point has a test in `crates/devon-cli/tests/acceptance.rs`. It runs the real tool on a drevo store.

- The same node saved twice gives the same hash and is stored once.
- A node that breaks its typing rule is rejected with a clear error.
- An `Fn` whose body does not match its signature is rejected. So is a `Call` with wrong arguments.
- A `Param` that points outside every `Fn` around it is rejected.
- Renaming a function or a parameter changes no hash.
- A new body gives a new `Fn` hash and the same signature hash. The old `Fn` hash still runs.
- `deps --depth 1` prints only the node and its direct inputs.
- `dependents` lists every node that uses a hash.
- After `reindex`, `deps` and `dependents` give the same answers.
- An ambiguous hash prefix gives a clear error.
- All demo programs give correct results.
- Unit tests run on the in-memory stores, without drevo.
- Data survives a restart.

### Not in the PoC

Text syntax, visual editor, strings, lists, records, I/O, recursion, speed work, name history, rhizodat, any disk store other than drevo.

## Tasks: after the PoC

Do not start before the PoC is done.

- [x] 00031 - Business types: `Decimal`, `Money` (amount, currency, rounding), `Date` and `DateTime` (time zone always given), `Duration`, `Option<T>`, `Result<T, E>`, `Text` (UTF-8)
- [x] 00032 - External nodes: one node per library thing we use (for example `HttpRequest`); no body; hash = signature + package name + version + lock file hash
- [x] 00033 - Bindings: data that connects an external node to a real function in a target language; one generic binding runtime per language
- [x] 00034 - Web flow with one framework: request -> typed input -> pure handler node -> response; route table in the graph
- [x] 00035 - Compiled mode: generate Rust from the graph; cache compiled nodes by hash; same results as the interpreter
- [x] 00036 - Second target language and second framework
- [x] 00037 - Records on rhizodat: names with history, examples, review status
- [x] 00038 - Knowledge links (`IMPLEMENTS`, `DOCUMENTED_BY`, `DECIDED_IN`) to a node hash; a link becomes stale when the node changes
- [x] 00039 - AI context: one node with its signature, neighbours, examples and linked requirements, inside a token budget; also through drevo-mcp
- [x] 00040 - Python target: decimal, money and time values, with the same results as the interpreter
- [x] 00041 - Targets as data: a target is a folder with a runtime file and one code template for each kind of node; anyone can add or change a target without changing Devon; one shared test kit every target must pass
- [x] 00042 - Go target, made with 00041
- [x] 00043 - TypeScript target, made with 00041
- [x] 00044 - Unison target, made with 00041
- [x] 00045 - Go bindings: the generated file imports the package of a bound function and calls it; its result is checked on every call
- [x] 00046 - TypeScript bindings: a bound function is `module:name` of Node; its result is checked on every call, as in Python
- [x] 00047 - Unison bindings: a bound function is a Unison builtin or `file.u:name`; ucm checks its type when it builds
- [x] 00048 - Unison web app: the same routes and errors as the other web apps, with only the builtins of ucm
- [x] 00049 - Rust passes the kit: the 1163 programs of the test kit also run as generated Rust, with the same lines as the interpreter
- [x] 00050 - Sub: subtraction of `Int`, `Decimal`, `Money`, `Duration`, and `DateTime` - `Duration`; in every target and in the kit
- [x] 00051 - Div: division of `Int` and `Decimal`; division by zero is an error; in every target and in the kit
- [x] 00052 - Not, And, Or: logic on `Bool`; in every target and in the kit
- [x] 00053 - Date arithmetic: `Date` + or - days (`Int`); `Date` - `Date` gives days; `DateTime` - `DateTime` gives a `Duration`; in every target and in the kit
- [x] 00054 - Date parts: `DateOf` (the day of a moment, in its own offset); `Year`, `Month`, `Day`, `Weekday` of a `Date` as `Int`; `AddMonths` keeps the day or takes the last day of the month; in every target and in the kit
- [x] 00055 - Text functions: `Length`, `Slice`, `Contains`, counted in Unicode code points, not bytes; in every target and in the kit
- [x] 00056 - Text forms: `Show` gives the text form of a value; `Parse` reads it back as `Option<T>`; in every target and in the kit
- [x] 00057 - Lists: type `List<T>`, text form `[1, 2]`; `List` makes one from its inputs, `Size`, `Get` (gives `Option<T>`), `Append`; in every target and in the kit
- [x] 00058 - Fold: run `Fn(R, T) -> R` over a list, like `Loop`; in every target and in the kit
- [x] 00059 - Text and lists: `Split` text by a separator, `Join` a list of text; in every target and in the kit
- [x] 00060 - Tuples: type `(T1, ..., Tn)` with fields by place, not by name; `Tuple` makes one, `Field` reads one; field names are labels outside the hash; in every target and in the kit
- [x] 00061 - Conversions: `Int` to `Decimal`, `Decimal` to `Int` (only whole numbers, else an error), `Amount` and `Currency` of `Money`; in every target and in the kit
- [x] 00062 - C++ target, made with 00041: passes the kit; a web app with the same routes and errors; bindings
- [x] 00063 - Java target, made with 00041: passes the kit; a web app with the same routes and errors; bindings
- [x] 00064 - C# target, made with 00041: passes the kit; a web app with the same routes and errors; bindings
- [x] 00065 - Scala target, made with 00041: passes the kit; a web app with the same routes and errors; bindings
- [x] 00066 - Haskell target, made with 00041: passes the kit; a web app with the same routes and errors; bindings
- [x] 00067 - Text forms of `Option`, `Result`, `List` and tuples: `Show` and `Parse` work on them; a list or a tuple can be an argument of a program; in every target and in the kit
- [x] 00068 - Sort: `Sort` a `List<T>` of a type that `Less` works on, in `Less` order, keeping the order of equal items; in every target and in the kit
- [x] 00069 - Maps: type `Map<K, V>` with keys in `Less` order, text form `{a: 1, b: 2}`; `Map` makes an empty one, `Put`, `Lookup` (gives `Option<V>`), `Keys`; in every target and in the kit
- [x] 00070 - Text syntax: `devon add <file>` reads functions written as short text and saves them as nodes with names; `devon print <name>` writes a function back as the same text; text -> nodes -> text gives the same text and the same hashes
- [x] 00071 - C target, made with 00041: passes the kit; a web app with the same routes and errors; bindings
- [x] 00072 - Zig target, made with 00041: passes the kit; a web app with the same routes and errors; bindings
- [x] 00073 - Recursion: a `Self` node is the function it is in (by depth), so a function can call itself; the hash is still the hash of the structure; in the text syntax, in every target and in the kit
- [x] 00074 - Variants: type `Enum` of cases by place, each case with one value; `Case` makes one, `Switch` runs only the branch of its case; case names are labels outside the hash; in the text syntax, in every target and in the kit
- [x] 00075 - `devon test`: run the examples of every named function; a result is kept by the hash of the function and the example, so only changed code runs again
- [x] 00076 - Examples in targets: `devon examples <name> --target T` and `devon test --target T` run the examples as code of that target
- [x] 00077 - Update: `devon update <name> <hash>` moves the name to the new hash, makes new hashes for every named function that uses the old one, moves their names, and runs their examples; no name moves if a type or an example breaks
- [x] 00078 - Diff: `devon diff <old> <new>` prints only the nodes that differ between two hashes, one line each, so a review reads the change and not the whole function
- [x] 00079 - Find by type: `devon find "Fn(Int) -> Int"` lists the named functions with that signature; the search uses the signature hash
- [x] 00080 - Type parameters: a function can take `T` in its signature and work for any type; type parameters are positions, so names do not change the hash; in the text syntax, in every target and in the kit
- [x] 00081 - Tests remove their temp folders: each test store is a `tempfile::TempDir`, removed when the test ends, so `cargo test` leaves nothing behind
- [x] 00082 - Clones: `devon clones` lists nodes without a name that many nodes read; each one is a good new function
- [x] 00083 - Patterns: `devon patterns` walks the graph and finds known shapes: strategy (a `Call` of a function parameter), match (`Switch`), state machine (`Loop` over a `Switch`), fold (`Loop` over a list), pipeline (a chain of `Call`)
- [x] 00084 - Match: `devon match <pattern>` finds nodes of the shape of a pattern; a hole in the pattern matches any node of its type
- [x] 00085 - draw.io: `devon draw <name> --depth N` writes a `.drawio` file of one function; `If` and `Switch` are diamonds, `Call` is a box with the name; nodes under a name fold into one box below depth N; cell ids are short hashes, so a new export keeps them
- [x] 00086 - draw.io systems: `devon draw --systems` finds groups of named functions that read each other (READS edges in drevo) and draws one box for each group; `devon draw --system <name>` draws the functions of one group
- [x] 00087 - draw.io diff: `devon draw <old> <new>` colors the nodes that differ, as in `devon diff`
- [x] 00088 - Optimize (O1): `devon optimize <name>` rewrites the graph: computes constants, drops dead code; a rule never hides an error (`x * 0` stays if `x` can fail); the new graph must pass the examples and the kit; the result is kept as a record "optimized H is H2", and optimizing H2 gives H2
- [x] 00089 - Typed Rust (O2): `--target rust` uses Rust types in place of one `Value` type where the type is known; the kit must pass, and `sum_to 3000000` must be faster than 0.28 s
- [x] 00090 - Idiomatic code (O3): a fold of `Int`s becomes `iter().try_fold()` in the Rust code; the kit must pass. Targets from templates keep one template for each kind of node
- [x] 00091 - Quick start: the top of README says what to install and gives five commands from `git clone` to a first result, so a new reader runs Devon in one minute
- [x] 00092 - Money demo: `demo-money.sh` writes one price rule (money, tax, rounding to cents) once and runs it in the interpreter, Python, Go and TypeScript; every run prints the same cents; a test runs the script
- [x] 00093 - Why, for people: the top of README says what Devon gives: one business rule in many languages, no language lock-in, safe changes, review of code written by AI
- [x] 00094 - Field names: a tuple type may name its fields (`(total: Money, count: Int)`) and code may read `order.total`; names are metadata next to the code, like parameter names, so the hash stays the same; `print` gives the names back; in the text syntax and in every target
- [x] 00095 - Slop check: check the Rust code for mistakes AI agents often make (lost errors, errors as text, unused code, hidden panics, blocking in async, copied code); fix them or say why they stay; rules and findings are in the drevo graph, entity "Slop audit"
- [x] 00096 - A store error while looking for a binding is an error, not "unbound": `bound` and the binding callbacks of the interpreter, the Rust code and the targets give a `Result`
- [x] 00097 - Type names: `type Order = (price: Decimal, count: Int)` in the text syntax names a type, with its field names; the name is a record next to the code, the hash uses only the structure; functions may use `Order`; `print` writes the name back
- [x] 00098 - Fields of any value: `.price` works after a call, a field or brackets (`total(o).amount`), when the type of the value is a tuple with names, not only after a parameter
- [x] 00099 - More patterns: `devon patterns` also finds decorator (a function that takes a function and gives a function), command (functions kept in a list, tuple or map) and template method (a named function that calls a function parameter between fixed steps)
- [x] 00100 - Import check: `devon import-check <name> -- <old command>` runs every example of a name on the old code (a command that takes the arguments and prints the result) and on the graph; it passes only if every line is the same, as the rule "Import of old code" says
- [x] 00101 - A flag after the arguments: `devon run net "(2.50, 3, 0.19)" --target python` gives a clear error ("put --target before the name") instead of reading `--target` as an argument
- [x] 00102 - Case names: `type Status = Enum<open: Int, closed: Text>` names the cases of a variant; `closed("late")` makes `Case[1, Status]`; `print` writes the names back; names are outside the hash
- [x] 00103 - Examples in text: a line `example price(10.555, 1.2) = 12.67 USD` in a `.dv` file saves an example; `add` fails if it does not pass; `print` writes the examples after the function
- [x] 00104 - Type names in `find`: `devon find "Fn(Order) -> Decimal"` reads type names, as the text syntax does
- [x] 00105 - Fields of a self call: `.price` works after a call of the function itself (`fn walk(n: Int) -> Order = ... walk(n - 1).price ...`), as after a call of another named function
- [x] 00106 - Named dependents: `devon dependents <hash> --names` lists only the nearest named functions that use the hash, not every small node in between
- [x] 00107 - Print all: `devon print --all` writes every type name and named function as text, in an order `add` can read; `add` of that text in a new store gives the same hashes
- [x] 00108 - drevo v0.0.115: use the newest drevo; a store made with v0.0.109 opens and gives the same text
- [x] 00109 - Add all or nothing: if one line of a file has an error, `devon add` saves no name; now `fn dv(a: Int, b: Int) -> Int = a / b` prints an error but keeps `dv` as `a`
- [x] 00110 - Clear errors in `add`: an error gives the line, the function name and the code, also for a type error (now `Mul #210035f2: input 1 must be Int`); an unknown operator like `/` is named
- [x] 00111 - More comparisons: `a > b`, `a <= b`, `a >= b` and `a != b` in the text syntax, made from `Less`, `Equal` and `Not`, with no new kinds; `print` writes them back
- [x] 00112 - `true` and `false`: a constant of type `Bool`, in place of `1 < 0`; in the text syntax, in every target and in the kit
- [ ] 00113 - Comments: lines that start with `#` before a function are kept with its name, outside the hash; `print` writes them back
- [ ] 00114 - Local names: `let x = a * 2 in x + x` names a node inside a body; the name is a label outside the hash; `print` writes it back
- [ ] 00115 - Make a tuple by its type name: `Order(2.5, 3)` is a `Tuple` checked against `type Order`; `print` writes it back when the reader gives the same node
- [ ] 00116 - Any order in a file: a function may call one that is written later in the same file; a circle of two functions is a clear error
- [ ] 00117 - Add moves the callers: `devon add <file> --update` moves every named function that uses an old hash, as `devon update` does; without the flag, `add` says which names still use the old code
- [ ] 00118 - Export a library: `devon export lib.py --names price,net` writes named functions as one file that other code can import, with no web app; first Python, TypeScript and Go, then the other targets
- [ ] 00119 - JSON in web routes: a body and a response may be a tuple with field names, a list or a variant, as JSON; the same in every target with a web app
- [ ] 00120 - Remove a name: `devon unname <name>` ends a name; its nodes and history stay; it fails if a route or a binding needs the name
- [ ] 00121 - drevo as a git dependency again: remove `get-drevo.sh` when stable cargo can read SHA-256 repositories (rust-lang/cargo#16939); check when Rust 1.103 is out, 2027-03-18

Rules for this stage:

- **Pure core, thin shell.** Business logic lives in the graph. Everything with side effects (web, database, files, time, random) lives in adapters outside it. The shell calls the core, never the other way.
- **Break into nodes only what you write and change yourself.** Never use one node for a whole framework.
- **Bindings are only for external nodes.** Your own logic cannot hide behind a binding. A binding is checked on save: its signature, then its examples.
- **Examples are the review unit.** An example is input -> expected output, linked to a signature. People own signatures and examples; AI can own bodies. A review looks at: which hashes changed, did a signature change, do all examples pass.
- **Import of old code** is done by an AI agent, not a parser. It is accepted only if the examples pass on the old code and on the new graph.
- **Storage.** Immutable data (nodes, signatures, bindings) stays in the node store. Everything that changes over time is a [rhizodat](https://github.com/ice1x/rhizodat) record with full history. A record points to a node by its hash. Graph queries still go to drevo.
- **Not promised:** "any language into any language". Promised: the same business logic gives the same results in every supported target, including rounding and time zones.

Riskiest parts: the same `Decimal`, `Money` and `DateTime` behaviour in two languages (00031, 00036), and the same graph behind two frameworks by changing only bindings (00036).

## drevo and rhizodat

Their code is written elsewhere. If Devon needs a feature from them or finds a bug, open an issue there and work around it here.

## Open questions

- Effects later: an effect system like Unison abilities, or keep all effects in the shell?
- Who can change a signature: only people, or AI with approval?
- rhizodat Rust crates are not published yet and too heavy for one embedded drevo (ice1x/rhizodat#146). Move the records there when it has a light API?
- Does the node store stay in drevo after the PoC?

## License

MIT or Apache-2.0, at your option. See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
