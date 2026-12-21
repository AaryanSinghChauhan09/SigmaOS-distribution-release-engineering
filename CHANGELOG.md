# Changelog

## Unreleased

### Added

- Add persistent store and CLI over the component model (2026-12-06, `7d3865a`)

### Fixed

- mutex poison recovery via into_inner (2026-12-08, `8380931`)
- duration_since(UNIX_EPOCH).unwrap() -> unwrap_or_default (pre-epoch clock safety) (2026-12-08, `35e47ca`)

### Changed

- distribution-release-engineering: real os-release + point-release tooling (2026-12-07, `b77f553`)
- Update wiki: Standardize format with AAA pattern, principles, architecture (2026-11-22, `910f6d2`)
