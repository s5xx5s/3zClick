# Contributing

Thanks for helping. Issues and pull requests are welcome in Arabic or English.

## Build and test

Windows and the stable Rust toolchain are required.

```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The tests use fake registry, process and hive layers, so they change nothing on your PC. To try the
real program without changing anything, run `3zClick.exe --dry-run`.

## Text and languages

- User-facing text never goes in Rust, HTML or JavaScript sources. Add a key to **both**
  `locales/ar.json` and `locales/en.json` and use it (`ctx.t("key")` in Rust, `t('key')` in the UI).
- Tests fail when a key is missing from one catalog, when placeholders differ between languages,
  or when words appear in the sources.
- A new tweak needs `tweak.<id>.title` and `tweak.<id>.desc`, plus `param.<id>.<param>` and
  `opt.<id>.<param>.<value>` for its options.

## Tweaks

- Record undo data before each change (`set_value`, `UndoRecord`), so one setting can always be reverted.
- Apply to every account through `ctx.users_of(...)`, not just the current one.
- Add a test with the fake context (`ctx::testutil::fake`) that applies the tweak and replays its undo.

## Commits

Short imperative messages with a type prefix, such as `feat:`, `fix:`, `docs:` or `chore:`.
