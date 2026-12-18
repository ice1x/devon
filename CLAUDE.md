# Devon

A language where a program is a content-addressed graph of pure nodes.
`README.md` is the only source of truth for the design and the tasks. Keep it short and up to date; do not add other spec files.

## Hard rules

- **Never change drevo or rhizodat from this repository's sessions.** No edits, commits, branches or PRs there. If Devon needs something from them, or finds a bug, open an issue (`ice1x/drevo`, `ice1x/rhizodat`) and work around it here.
- The core (node format, hashing, type checking, interpreter) does not depend on drevo. Only the storage crate does.
- **English only, level B1 or lower, as short as possible.** This covers all docs, code, comments, names, commit messages and issues. Short sentences, common words.
- Tasks live in `README.md` as `- [ ] 00001 - description`. Tick a task when it is done. New tasks get the next number; numbers are never reused.
- Project knowledge goes to the local drevo knowledge graph, project `devon`.
- **One task, one branch, one at a time.** Take one task from `README.md`, make one branch for it, finish it. Start the next task only after that branch is merged and deleted. Never keep two open branches, so there are no merge conflicts.
- **Merge your own pull request.** Right after you open a PR, turn on auto-merge (squash). GitHub merges it when CI is green and deletes the branch. Then `git pull` on `main` and delete the local branch. `main` is protected: no direct pushes, the `check` job must pass.
- Before every commit: `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`.

## Code style: less code, same clarity

Every line costs context in later sessions. The goal is the shortest code that is still obvious.

- **TDD.** Failing test first, then the minimum code to pass it. Unit tests run on the in-memory stores, without drevo.
- **KISS before patterns.** Use a pattern only where it makes the code shorter or removes a real dependency. Where patterns fit naturally here:
  - storage roles are traits with two implementations (repository / strategy);
  - node kinds are one `enum` with `match`, not a trait per kind: shorter, and the compiler checks every kind is handled;
  - CLI commands are one `clap` enum.
- **No abstraction before the second use.** The three storage traits are the only planned exception.
- **DRY, but not at the price of indirection.** Remove a repeat when the shared code has one clear name. Three similar lines are better than a helper nobody can name.
- **SOLID where it is free.** Small modules with one reason to change; depend on the storage traits, not on drevo.
- **One place per idea.** Do not spread one feature over many files. A typing rule, its evaluation and its tests should be easy to find together.
- **No dead code, no speculative options, no comments that repeat the code.** Comment only a non-obvious "why".
- **A new dependency must remove more code than it adds.**
- **Performance by default, not by tuning.** Hashes are `[u8; 32]` and `Copy`; pass by reference; no clones or allocations in the evaluation loop without a reason; memoize by hash. Do not add complexity for speed without a measurement.

## Practices taken from Unison

- **Hash the structure, never the names.** Function names, parameter names and comments are metadata next to the code, not inside it.
- **Variables are positions.** A parameter is referenced by depth and index (de Bruijn style), so equal code has equal hashes whatever the names were.
- **Built-ins are referenced by kind, user code by hash.**
- **The codebase always type-checks.** Code is checked once, when it is saved. Stored code is never re-checked; cache check results by hash.
- **Append-only.** Nothing is edited or deleted; an update is a new hash plus a moved name.
- **Cache by hash everywhere**: evaluation results, check results, later test/example results and compiled code. If the hash did not change, do not redo the work.
- **Short hashes for people and agents.** Print a short unique prefix; accept any unique prefix as input.
- **The hash format has a version**, so the format can change later without silent collisions.
