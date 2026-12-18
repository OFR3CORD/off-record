## Summary
<!-- What this fixes or improves, and the issue it closes, e.g. Fixes #123 -->

## Root cause / motivation
<!-- For a fix: the code path, D3D12 rule or driver behaviour behind the bug. -->

## Shader cache impact
- [ ] **None**: no change under `crates/larp-shader/`, `crates/larp-gpu/` or `shaders/`
- [ ] **Changes the cache key**: players translate every shader again

## Testing
- [ ] `cargo check -p larp --all-targets`
- [ ] `cargo test` of the crates changed
- [ ] Tested in game (GPU, driver, Windows build): 

## Checklist
- [ ] No game files, vendor DLLs, dumps or keys added
- [ ] Credits kept for anything taken from another project (`CREDITS.md`, `NOTICES.md`)
