# test-hostile-wasm

Dedicated **test fixture** (not a reference plugin) used by `myrias-plugin-host`
sandbox tests to verify that filesystem escape, network access, and infinite
loops are denied/stopped by Wasmtime (spec 05).
