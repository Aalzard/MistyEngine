# Bug finder

Automated hunts for crashes and broken data, in `crates/misty_engine/src/bug_finder/`. They run
with the normal test suite (`cargo test -p misty_engine --lib bug_finder`, about a second), so CI
checks them on every change. Every hunt is seeded: a failure repeats exactly.

## What it hunts

| Test | Input | What counts as a bug |
| --- | --- | --- |
| `network_messages_never_panic` | Network messages and values a peer sends, mutated | Any panic (one bad packet would crash the host) |
| `scene_and_prefab_files_never_panic` | Sample scenes and prefabs with values, types and entries changed | Any panic while loading, saving again or instantiating |
| `save_files_never_panic` | Save files: old, hand-edited, cut short | Any panic in migrate / load |
| `baked_and_media_files_never_panic` | Lightmaps, reflection probes, occlusion data, AVI video, pak files | Any panic |
| `authored_text_never_panics` | Shaders, rich text, localization CSV, input binding paths, mixer keys | Any panic |
| `every_lua_api_function_survives_bad_arguments` | Every function of every Lua global table, called with nil, NaN, infinities, wrong types, huge strings | A Rust panic, even one a script's `pcall` swallowed |
| `every_lua_object_method_and_property_survives_bad_values` | Every method and settable property on GameObject, Transform and each engine component | Same |
| `random_editing_keeps_scenes_consistent_and_saveable` | Random editing sessions on real scenes (re-parent, duplicate, delete, add/remove components, zero and huge scales), then 20 frames of Play | A broken hierarchy, a NaN/infinite Transform, a panic, or save → load → save giving different text |

Parser hunts mutate known-good files (bit flips, cuts, huge lengths, edge bytes, multi-byte
characters); the JSON hunts change the parsed tree, so the loader gets past the syntax check and
into the code that uses the values.

## Deeper hunts

The default run is short. For a long hunt (minutes), raise the input count and try other seeds:

```
MISTY_FUZZ_ITERS=200000 cargo test --release -p misty_engine --lib bug_finder -- --nocapture
MISTY_FUZZ_SEED=42 MISTY_FUZZ_ITERS=200000 cargo test --release -p misty_engine --lib bug_finder
```

A panicking input is written to `target/bug-finder/<target>-<n>.bin` and the failure names
the panic's file and line. Turn it into a regression test next to the code it broke.

## Found so far

- Parenting an object under a parent scaled to zero (or nearly zero) on some axis with
  "keep world position" (dragging in the Hierarchy, `SetParent(p, true)`), or moving it under
  such a parent, wrote NaN or infinite values into its Transform. Fixed in `Scene::set_parent`
  and `Scene::set_world_position`.
- 100,000 inputs per parser and ~12,000 Lua API call sites found no crash: the earlier
  hardening of the network, pak, save and file readers holds.

## Adding a target

Add a line to the matching test in `bug_finder/tests.rs`: `hunt.bytes`, `hunt.text` or
`hunt.json` with a few valid seeds and a closure that feeds the input to the parser. New Lua
API functions and methods are picked up on their own (the method list is read from the
`add_method` / `add_function` / field setter names in `src/scripting`).
