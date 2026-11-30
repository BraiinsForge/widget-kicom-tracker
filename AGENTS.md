# Deck widget workflow

- The repository is the one widget: a Rust cdylib with `manifest.json` at the root.
- The SDK is a Git dependency on bmc-main's `bmcpkgs/stable-26.11` branch. The flake input must
  point at the same revision as `Cargo.lock`; `scripts/package.py` refuses to package otherwise.
- Build with `nix build` or `./scripts/build.sh`; check with `nix flake check` or
  `./scripts/check.sh`, whose tests take the runner from `BMC_WASM_TEST_RUNNER` (see the README).
- Tests are `#[wasm_test]` (`use bmc_wasm_sdk::wasm_test;`), never a plain `#[test]`, which the wasm
  test runner does not see.
- `scripts/package.py` is the one packaging path for both. It follows upstream's
  `docs/uploading-wasm-widgets.md` and uses the launcher template verbatim.
- `scripts/publish-index.sh` turns the packaged NAR into a package server: index, narinfo and
  `nix-cache-info` beside it. The store path is content-addressed, so the narinfo carries no signature.
- Always include the release version in the widget's display name. Increase the version for every
  delivered update while keeping its UID stable.
- The `nix build` captures render the packaged widget through software GL. They do not verify GPU
  output or installation on a physical Deck.
