# Contributing to Off Record

Thank you for helping. A few rules keep the project reviewable and legal.

1. **Keep pull requests small.** One fix, optimisation or feature per pull request.
2. **No game files, ever.** Do not commit executables, DLLs, PDBs, dumps, keys, the title's files or
   anything extracted from them, or links to copies of the game. You need your own legally obtained copy;
   so does everyone else.
3. **No NVIDIA or other vendor redistributables in the repository.** DLSS and Streamline DLLs ship only in
   the release zip (see `RELEASE-FILES.md`).
4. **Say what changes the shader cache.** A change under `crates/larp-shader/`, `crates/larp-gpu/` or
   `shaders/` changes the cache key, so players translate every shader again. Note it in the pull request.
5. **Do not run `cargo fmt` over whole crates.** Formatting `larp-gpu` or `larp-shader` changes the shader
   cache key for every player. Format only the lines you changed.
6. **Test and say how.** Run at least:
   ```pwsh
   cargo check -p larp --all-targets
   cargo test -p <the crate you changed> --lib
   cargo build --release --locked -p larp
   ```
   State whether you tested in game (GPU, driver, Windows build) or only with unit tests.
7. **Keep credits.** Code taken from another GPL project keeps its credit line (project, author, commit) in
   the code and in `CREDITS.md`; licence notices stay as their licences require (`NOTICES.md`).

All contributions are licensed under **GPL-3.0-or-later**.
